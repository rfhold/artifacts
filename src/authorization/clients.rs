use std::{net::IpAddr, time::Duration};

use axum::{Json, extract::State, http::StatusCode, response::IntoResponse};
use reqwest::{Client, redirect::Policy};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::PgPool;
use tokio::{net::lookup_host, time::timeout};
use url::{Host, Url};

use super::{Error, Result, scopes, secret};

#[derive(Deserialize, Serialize)]
pub(super) struct Metadata {
    client_id: Option<String>,
    client_name: Option<String>,
    application_type: Option<String>,
    redirect_uris: Vec<String>,
    token_endpoint_auth_method: Option<String>,
    grant_types: Option<Vec<String>>,
    response_types: Option<Vec<String>>,
    scope: Option<String>,
}

const INVALID: Error = Error("invalid_client_metadata");

fn parse(raw: &str) -> Result<Url> {
    let url = Url::parse(raw).map_err(|_| INVALID)?;
    if raw.len() > 2048
        || raw.contains(['\\', '*'])
        || raw.chars().any(|c| c.is_control() || c.is_whitespace())
        || !url.has_host()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
    {
        return Err(INVALID);
    }
    Ok(url)
}

fn callback(raw: &str) -> Result<()> {
    let url = parse(raw)?;
    if url.as_str() != raw && url.as_str() != format!("{raw}/") {
        return Err(Error("invalid_redirect_uri"));
    }
    let local = match url.host() {
        Some(Host::Domain("localhost")) => true,
        Some(Host::Ipv4(ip)) => ip.is_loopback(),
        Some(Host::Ipv6(ip)) => ip.is_loopback(),
        _ => false,
    };
    if !(url.scheme() == "https" || (local && url.scheme() == "http"))
        || url
            .query_pairs()
            .any(|(k, _)| matches!(k.as_ref(), "code" | "state" | "iss" | "error"))
    {
        return Err(Error("invalid_redirect_uri"));
    }
    Ok(())
}

impl Metadata {
    fn accepts_redirect(&self, requested: &str) -> bool {
        if self.redirect_uris.iter().any(|uri| uri == requested) {
            return true;
        }
        // RFC 8252 §7.3: a native app binds a loopback IP on an ephemeral port.
        if self.application_type.as_deref() != Some("native") {
            return false;
        }
        let Ok(url) = parse(requested) else {
            return false;
        };
        let local = match url.host() {
            Some(Host::Ipv4(ip)) => ip.is_loopback(),
            Some(Host::Ipv6(ip)) => ip.is_loopback(),
            _ => false,
        };
        if url.scheme() != "http" || !local {
            return false;
        }
        let origin = &url[..url::Position::AfterHost];
        let Some(rest) = requested
            .strip_prefix(origin)
            .and_then(|s| s.strip_prefix(':'))
        else {
            return false;
        };
        let (port, suffix) = rest.split_at(rest.find(['/', '?']).unwrap_or(rest.len()));
        if !port
            .parse::<u16>()
            .is_ok_and(|p| p != 0 && p.to_string() == port)
        {
            return false;
        }
        let registered = format!("{origin}{suffix}");
        self.redirect_uris.contains(&registered)
    }

    fn validate(&self, expected: Option<&str>) -> Result<()> {
        if self.client_id.as_deref() != expected
            || self.client_name.as_ref().is_some_and(|s| {
                s.trim().is_empty() || s.len() > 256 || s.chars().any(char::is_control)
            })
            || (expected.is_some() && self.client_name.is_none())
            || self
                .token_endpoint_auth_method
                .as_deref()
                .is_some_and(|v| v != "none")
            || self.response_types.as_ref().is_some_and(|v| v != &["code"])
            || self.grant_types.as_ref().is_some_and(|v| {
                !v.iter().any(|g| g == "authorization_code")
                    || v.iter()
                        .any(|g| !matches!(g.as_str(), "authorization_code" | "refresh_token"))
            })
            || !(1..=16).contains(&self.redirect_uris.len())
        {
            return Err(INVALID);
        }
        for uri in &self.redirect_uris {
            callback(uri)?;
        }
        self.allowed_scopes()?;
        Ok(())
    }

    pub(super) fn allowed_scopes(&self) -> Result<Vec<String>> {
        match &self.scope {
            Some(s) => scopes(s),
            None => Ok(super::SCOPES.iter().map(|s| s.to_string()).collect()),
        }
    }

    pub(super) fn allow_refresh(&self) -> bool {
        self.grant_types
            .as_ref()
            .is_none_or(|v| v.iter().any(|g| g == "refresh_token"))
    }
}

pub(super) async fn register(
    State(db): State<PgPool>,
    Json(mut metadata): Json<Metadata>,
) -> Result<impl IntoResponse> {
    metadata.validate(None)?;
    let id = format!("dcr_{}", secret());
    metadata.client_id = Some(id.clone());
    metadata.token_endpoint_auth_method = Some("none".into());
    metadata.response_types = Some(vec!["code".into()]);
    metadata
        .grant_types
        .get_or_insert_with(|| vec!["authorization_code".into(), "refresh_token".into()]);
    let mut data = json!(metadata);
    data.as_object_mut().unwrap().retain(|_, v| !v.is_null());
    sqlx::query("INSERT INTO mcp_clients (client_id, metadata) VALUES ($1,$2)")
        .bind(id)
        .bind(&data)
        .execute(&db)
        .await?;
    Ok((StatusCode::CREATED, Json(data)))
}

// Restrict DNS answers to ordinary global unicast, excluding special-use and
// translation ranges. Pin the checked set for this request only.
fn public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => !matches!(
            v.octets(),
            [0 | 10 | 127 | 224..=255, ..]
                | [100, 64..=127, ..]
                | [169, 254, ..]
                | [172, 16..=31, ..]
                | [192, 0, 0 | 2, _]
                | [192, 88, 99, _]
                | [192, 168, ..]
                | [198, 18 | 19, ..]
                | [198, 51, 100, _]
                | [203, 0, 113, _]
        ),
        IpAddr::V6(v) => {
            matches!(v.segments(), [0x2000..=0x3fff, ..])
                && !matches!(
                    v.segments(),
                    [0x2001, 0..=0x1ff | 0xdb8, ..] | [0x2002, ..] | [0x3fff, ..]
                )
        }
    }
}

async fn external(id: &str) -> Result<Metadata> {
    let url = parse(id)?;
    let Some(host) = url.domain() else {
        return Err(INVALID);
    };
    if url.scheme() != "https"
        || url.port().is_some()
        || url.path() == "/"
        || !host.contains('.')
        || host.ends_with('.')
        || url.as_str() != id
    {
        return Err(INVALID);
    }
    let addresses: Vec<_> = lookup_host((host, 443))
        .await
        .map_err(|_| INVALID)?
        .collect();
    if addresses.is_empty() || addresses.iter().any(|a| !public(a.ip())) {
        return Err(INVALID);
    }
    let mut res = Client::builder()
        .https_only(true)
        .no_proxy()
        .redirect(Policy::none())
        .resolve_to_addrs(host, &addresses)
        .build()
        .map_err(|_| INVALID)?
        .get(url)
        .header("accept", "application/json")
        .send()
        .await
        .map_err(|_| INVALID)?;
    if res.status() != StatusCode::OK
        || !res
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|s| {
                s.split(';')
                    .next()
                    .unwrap_or("")
                    .trim()
                    .eq_ignore_ascii_case("application/json")
            })
    {
        return Err(INVALID);
    }
    let mut body = Vec::new();
    while let Some(chunk) = res.chunk().await.map_err(|_| INVALID)? {
        if body.len() + chunk.len() > 32768 {
            return Err(INVALID);
        }
        body.extend_from_slice(&chunk);
    }
    let metadata: Metadata = serde_json::from_slice(&body).map_err(|_| INVALID)?;
    metadata.validate(Some(id))?;
    Ok(metadata)
}

pub(super) async fn resolve(db: &PgPool, id: &str, redirect: &str) -> Result<Metadata> {
    let metadata = if id.starts_with("dcr_") {
        sqlx::query_scalar::<_, sqlx::types::Json<Metadata>>(
            "SELECT metadata FROM mcp_clients WHERE client_id=$1",
        )
        .bind(id)
        .fetch_optional(db)
        .await?
        .ok_or(Error("invalid_client"))?
        .0
    } else {
        timeout(Duration::from_secs(5), external(id))
            .await
            .map_err(|_| INVALID)??
    };
    if !metadata.accepts_redirect(redirect) {
        return Err(Error("invalid_redirect_uri"));
    }
    Ok(metadata)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_loopback_redirect_changes_only_the_port() {
        let mut meta: Metadata = serde_json::from_value(json!({
            "client_id":"https://opencode.ai/oauth/opencode/client.json",
            "client_name":"opencode", "application_type":"native",
            "redirect_uris":["http://127.0.0.1/callback","http://[::1]/cb?q=1",
                "http://localhost/callback","http://127.0.0.1:9000/fixed","https://example.org/cb"]
        }))
        .unwrap();
        meta.validate(meta.client_id.as_deref()).unwrap();
        let actual = "http://127.0.0.1:36503/callback";
        assert!(meta.accepts_redirect(actual));
        assert!(meta.accepts_redirect("http://[::1]:50800/cb?q=1"));
        for uri in [
            "http://localhost:36503/callback",
            "http://127.0.0.2:36503/callback",
            "http://127.0.0.1:36503/other",
            "http://127.0.0.1:36503/callback?q=1",
            "http://127.0.0.1:36503/x/../callback",
            "http://127.0.0.1:36503/fixed",
            "http://127.0.0.1:0/callback",
            "https://example.org:36503/cb",
            "http://[::1]:50800/cb",
            "http://127.0.0.1:36503@evil.example/callback",
        ] {
            assert!(!meta.accepts_redirect(uri), "{uri}");
        }
        meta.application_type = None;
        assert!(!meta.accepts_redirect(actual));
        assert!(meta.accepts_redirect("http://127.0.0.1:9000/fixed"));
    }

    #[test]
    fn rejects_internal_and_translation_addresses() {
        for ip in [
            "127.0.0.1",
            "10.0.0.1",
            "100.64.1.2",
            "169.254.169.254",
            "172.31.1.1",
            "192.168.1.1",
            "0.0.0.0",
            "224.0.0.1",
            "::1",
            "::ffff:127.0.0.1",
            "64:ff9b::a00:1",
            "fc00::1",
            "fe80::1",
            "2002::1",
            "2001:db8::1",
        ] {
            assert!(!public(ip.parse().unwrap()), "{ip}");
        }
        assert!(public("1.1.1.1".parse().unwrap()));
        assert!(public("2606:4700:4700::1111".parse().unwrap()));
    }

    #[test]
    fn public_clients_require_safe_callbacks_and_exact_metadata_id() {
        for uri in [
            "http://example.org/cb",
            "javascript:alert(1)",
            "https://foo@host/cb",
            "https://host/cb#token",
            "https://*.host/cb",
            "https://host/?%63ode=x",
        ] {
            assert!(callback(uri).is_err(), "{uri}");
        }
        let id = "https://example.org/client.json";
        let mut meta:Metadata=serde_json::from_value(json!({"client_name":"Example","redirect_uris":["http://127.0.0.1:1234/cb","https://example.org/cb"]})).unwrap();
        assert!(meta.validate(None).is_ok());
        meta.client_id = Some(id.into());
        assert!(meta.validate(Some(id)).is_ok());
        assert!(meta.validate(Some("https://example.org/other")).is_err());
        assert!(meta.validate(None).is_err());
        meta.token_endpoint_auth_method = Some("client_secret_basic".into());
        assert!(meta.validate(Some(id)).is_err());
    }
}
