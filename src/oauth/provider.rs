use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tonic::Status;
use url::Url;

use super::{Remote, now};

#[derive(Clone, Serialize, Deserialize)]
pub struct Registration {
    #[serde(default)]
    pub scopes: Vec<String>,
    #[serde(default)]
    pub require_issuer: bool,
    pub issuer: String,
    pub resource: String,
    pub callback: String,
    pub client_id: String,
    authorization: String,
    token: String,
}

#[derive(Serialize, Deserialize)]
pub struct Grant {
    pub access: String,
    pub refresh: Option<String>,
    pub expires: Option<i64>,
    pub scopes: Vec<String>,
}

impl Grant {
    pub fn expired(&self) -> bool {
        self.expires.is_some_and(|t| t <= now())
    }
}

pub fn url(s: &str) -> Result<Url, Status> {
    Url::parse(s)
        .ok()
        .filter(|u| {
            matches!(u.scheme(), "http" | "https")
                && u.has_host()
                && u.username().is_empty()
                && u.password().is_none()
                && u.fragment().is_none()
        })
        .ok_or_else(|| {
            Status::invalid_argument("Expected an HTTP(S) URL without credentials or fragment")
        })
}

fn required<'a>(v: &'a Value, k: &str) -> Result<&'a str, Status> {
    v[k].as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| Status::failed_precondition(format!("OAuth response missing {k}")))
}

async fn response(request: reqwest::RequestBuilder, error: &'static str) -> Result<Value, Status> {
    let fail = || Status::failed_precondition(error);
    let mut res = request.send().await.map_err(|_| fail())?;
    let status = res.status();
    let mut bytes = vec![];
    while let Some(chunk) = res.chunk().await.map_err(|_| fail())? {
        if bytes.len() + chunk.len() > 1024 * 1024 {
            return Err(fail());
        }
        bytes.extend_from_slice(&chunk);
    }
    let body: Value = serde_json::from_slice(&bytes).map_err(|_| fail())?;
    if status.is_client_error() && body["error"] == "invalid_grant" {
        return Err(Status::unauthenticated("Grant rejected. Authorize again."));
    }
    if !status.is_success() {
        return Err(fail());
    }
    Ok(body)
}

fn challenge_fields(header: &str) -> impl Iterator<Item = &str> {
    let mut quoted = false;
    let mut escaped = false;
    header
        .split(move |ch| {
            if escaped {
                escaped = false;
            } else if quoted && ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                quoted = !quoted;
            }
            ch == ',' && !quoted
        })
        .map(str::trim)
}

async fn discover(
    http: &Client,
    endpoint: &Url,
    requested: &[String],
) -> Result<(String, Value, Vec<String>), Status> {
    let base = endpoint.origin().ascii_serialization();
    let path = endpoint.path().trim_end_matches('/');
    let mut resources = vec![];
    let mut scopes = requested.to_vec();
    if let Ok(probe) = http
        .post(endpoint.clone())
        .header("Accept", "application/json, text/event-stream")
        .json(&json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{
            "protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"Artifacts","version":env!("CARGO_PKG_VERSION")}
        }}))
        .send()
        .await
        && probe.status() == reqwest::StatusCode::UNAUTHORIZED
    {
        for header in probe.headers().get_all("www-authenticate").iter().filter_map(|h|h.to_str().ok()) {
            let mut bearer=false;
            for field in challenge_fields(header) {
                let mut param=field;
                if let Some((scheme,rest))=field.split_once(' ') && !scheme.contains('=') && !rest.trim_start().starts_with('='){
                    bearer=scheme.eq_ignore_ascii_case("bearer");
                    param=rest;
                }
                if bearer && let Some((key,value))=param.split_once('=') {
                    let value=value.trim().trim_matches('"');
                    if key.trim().eq_ignore_ascii_case("resource_metadata") {
                        resources.push(url(value)?.to_string());
                    } else if scopes.is_empty() && key.trim().eq_ignore_ascii_case("scope") {
                        scopes.extend(value.split_ascii_whitespace().map(String::from));
                    }
                }
            }
        }
    }
    if !path.is_empty() {
        resources.push(format!("{base}/.well-known/oauth-protected-resource{path}"))
    }
    resources.push(format!("{base}/.well-known/oauth-protected-resource"));
    let mut issuer = base.clone();
    let mut resource = endpoint.to_string();
    for uri in resources {
        if let Ok(metadata) = response(http.get(uri), "Resource discovery failed").await {
            let target = url(required(&metadata, "resource")?)?;
            if target.origin() != endpoint.origin()
                || !(target.path() == endpoint.path()
                    || endpoint
                        .path()
                        .starts_with(&format!("{}/", target.path().trim_end_matches('/'))))
            {
                return Err(Status::failed_precondition(
                    "Protected resource does not match the MCP endpoint",
                ));
            }
            resource = required(&metadata, "resource")?.to_owned();
            if scopes.is_empty()
                && let Some(supported) = metadata.get("scopes_supported")
            {
                scopes = serde_json::from_value(supported.clone()).map_err(|_| {
                    Status::failed_precondition("Invalid protected resource scopes")
                })?;
            }
            issuer = metadata["authorization_servers"][0]
                .as_str()
                .ok_or_else(|| Status::failed_precondition("No authorization server advertised"))?
                .to_string();
            break;
        }
    }
    let parsed = url(&issuer)?;
    if parsed.query().is_some() {
        return Err(Status::failed_precondition("Invalid issuer"));
    }
    let host = parsed.origin().ascii_serialization();
    let suffix = parsed.path().trim_end_matches('/');
    for uri in [
        format!("{host}/.well-known/oauth-authorization-server{suffix}"),
        format!("{host}/.well-known/openid-configuration{suffix}"),
        format!("{host}{suffix}/.well-known/openid-configuration"),
    ] {
        if let Ok(meta) = response(http.get(uri), "Issuer discovery failed").await {
            if required(&meta, "issuer")? != issuer {
                return Err(Status::failed_precondition("OAuth issuer mismatch"));
            }
            if !meta["code_challenge_methods_supported"]
                .as_array()
                .is_some_and(|a| a.iter().any(|m| m == "S256"))
            {
                return Err(Status::failed_precondition(
                    "Authorization server must support PKCE S256",
                ));
            }
            return Ok((resource, meta, scopes));
        }
    }
    Err(Status::failed_precondition(
        "Could not discover OAuth authorization server",
    ))
}

fn public_client(callback: &str) -> Value {
    json!({
        "client_name": "Artifacts",
        "redirect_uris": [callback],
        "grant_types": ["authorization_code", "refresh_token"],
        "response_types": ["code"],
        "token_endpoint_auth_method": "none"
    })
}

fn metadata_id(callback: &str) -> Option<String> {
    let parsed = url(callback).ok()?;
    (parsed.scheme() == "https" && parsed.path() == "/oauth/callback").then(|| {
        format!(
            "{}/oauth/client-metadata.json",
            parsed.origin().ascii_serialization()
        )
    })
}

/// Returns null when the configured callback cannot host an HTTPS client ID.
pub fn client_metadata(callback: &str) -> Value {
    let Some(id) = metadata_id(callback) else {
        return Value::Null;
    };
    let mut document = public_client(callback);
    document["client_id"] = id.into();
    document
}

impl Registration {
    pub fn accepts_issuer(&self, issuer: Option<&str>) -> bool {
        issuer.map_or(!self.require_issuer, |value| value == self.issuer)
    }

    pub async fn register(
        http: &Client,
        remote: &Remote,
        callback: &str,
        existing: Option<&Self>,
    ) -> Result<Self, Status> {
        let (resource, meta, scopes) =
            discover(http, &url(&remote.endpoint)?, &remote.requested_scopes).await?;
        let issuer = required(&meta, "issuer")?;
        let require_issuer = meta["authorization_response_iss_parameter_supported"] == true;
        let authorization = url(required(&meta, "authorization_endpoint")?)?.to_string();
        let token = url(required(&meta, "token_endpoint")?)?.to_string();
        let registration = |client_id| Self {
            scopes: scopes.clone(),
            require_issuer,
            issuer: issuer.into(),
            resource: resource.clone(),
            callback: callback.into(),
            client_id,
            authorization: authorization.clone(),
            token: token.clone(),
        };
        let document = metadata_id(callback);
        if remote.force_dcr {
            if meta["registration_endpoint"].is_null() {
                return Err(Status::failed_precondition(
                    "Force DCR requires an advertised registration endpoint",
                ));
            }
        } else if meta["client_id_metadata_document_supported"] == true {
            if let Some(client_id) = document {
                return Ok(registration(client_id));
            }
            if meta["registration_endpoint"].is_null() {
                return Err(Status::failed_precondition(
                    "CIMD requires an HTTPS callback",
                ));
            }
        }
        let address = url(required(&meta, "registration_endpoint")?)?;
        if let Some(client) = existing
            && document.as_deref() != Some(&client.client_id)
            && client.callback == callback
            && client.scopes == scopes
            && client.issuer == issuer
            && client.resource == resource
            && client.authorization == authorization
            && client.token == token
            && client.require_issuer == require_issuer
        {
            return Ok(client.clone());
        }
        let mut request = public_client(callback);
        request["application_type"] = match url(callback)?.scheme() {
            "https" => "web",
            _ => "native",
        }
        .into();
        if !scopes.is_empty() {
            request["scope"] = scopes.join(" ").into()
        }
        let registered = response(
            http.post(address).json(&request),
            "Dynamic client registration failed",
        )
        .await?;
        if registered["token_endpoint_auth_method"]
            .as_str()
            .is_some_and(|s| s != "none")
        {
            return Err(Status::failed_precondition("DCR requires a public client"));
        }
        Ok(registration(required(&registered, "client_id")?.into()))
    }

    pub fn authorize(&self, state: &str, verifier: &str) -> Result<String, Status> {
        let mut target = url(&self.authorization)?;
        target
            .query_pairs_mut()
            .append_pair("response_type", "code")
            .append_pair("client_id", &self.client_id)
            .append_pair("redirect_uri", &self.callback)
            .append_pair("state", state)
            .append_pair("resource", &self.resource)
            .append_pair("code_challenge_method", "S256")
            .append_pair(
                "code_challenge",
                &URL_SAFE_NO_PAD.encode(Sha256::digest(verifier)),
            );
        if !self.scopes.is_empty() {
            target
                .query_pairs_mut()
                .append_pair("scope", &self.scopes.join(" "));
        }
        Ok(target.to_string())
    }

    pub async fn exchange(
        &self,
        http: &Client,
        code: Option<(&str, &str)>,
        refresh: Option<&str>,
        scopes: &[String],
    ) -> Result<Grant, Status> {
        let mut fields = vec![
            ("client_id", self.client_id.as_str()),
            ("resource", &self.resource),
        ];
        if let Some((code, verifier)) = code {
            fields.extend([
                ("grant_type", "authorization_code"),
                ("code", code),
                ("code_verifier", verifier),
                ("redirect_uri", self.callback.as_str()),
            ]);
        } else {
            fields.extend([
                ("grant_type", "refresh_token"),
                (
                    "refresh_token",
                    refresh
                        .ok_or_else(|| Status::unauthenticated("Authorize this server again"))?,
                ),
            ]);
        }
        let result = response(
            http.post(&self.token).form(&fields),
            "Token exchange failed. Authorize again.",
        )
        .await?;
        if !required(&result, "token_type")?.eq_ignore_ascii_case("bearer") {
            return Err(Status::failed_precondition("Expected Bearer access token"));
        }
        Ok(Grant {
            access: required(&result, "access_token")?.into(),
            expires: result["expires_in"]
                .as_i64()
                .map(|secs| now().saturating_add(secs)),
            refresh: result["refresh_token"]
                .as_str()
                .or(refresh)
                .map(String::from),
            scopes: result["scope"]
                .as_str()
                .map(|s| s.split_whitespace().map(String::from).collect())
                .unwrap_or_else(|| scopes.to_vec()),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        Form, Json, Router,
        routing::{get, post},
    };

    #[tokio::test]
    async fn prefers_hosted_client_id_with_or_without_dcr() {
        const CALLBACK: &str = "https://artifacts.example:8443/oauth/callback";
        const ID: &str = "https://artifacts.example:8443/oauth/client-metadata.json";
        let document = client_metadata(CALLBACK);
        assert_eq!(document["client_id"], ID);
        assert_eq!(document["redirect_uris"], json!([CALLBACK]));
        assert_eq!(document["token_endpoint_auth_method"], "none");
        assert!(client_metadata("http://localhost/oauth/callback").is_null());
        assert!(client_metadata("https://user@example.com/oauth/callback").is_null());

        for dcr in [false, true] {
            let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let base = format!("http://{}", socket.local_addr().unwrap());
            let mut metadata = json!({
                "issuer":base,
                "client_id_metadata_document_supported":true,
                "authorization_endpoint":format!("{base}/authorize"),
                "token_endpoint":format!("{base}/token"),
                "code_challenge_methods_supported":["S256"]
            });
            if dcr {
                metadata["registration_endpoint"] = format!("{base}/register").into();
            }
            let app = Router::new()
                .route(
                    "/.well-known/oauth-authorization-server",
                    get(async move || Json(metadata)),
                )
                .route(
                    "/register",
                    post(async |Json(request): Json<Value>| {
                        assert_eq!(request["redirect_uris"], json!([CALLBACK]));
                        assert_eq!(request["application_type"], "web");
                        assert_eq!(request["token_endpoint_auth_method"], "none");
                        assert_eq!(request["scope"], "read");
                        Json(json!({"client_id":"dcr-client"}))
                    }),
                )
                .route(
                    "/token",
                    post(
                        async |Form(fields): Form<std::collections::HashMap<String, String>>| {
                            assert_eq!(fields["client_id"], ID);
                            assert_eq!(fields["grant_type"], "refresh_token");
                            Json(json!({"access_token":"new", "token_type":"Bearer"}))
                        },
                    ),
                );
            let server = tokio::spawn(async move { axum::serve(socket, app).await.unwrap() });
            let mut remote = Remote {
                endpoint: format!("{base}/mcp"),
                auth: "dcr".into(),
                requested_scopes: vec!["read".into()],
                display_name: "fixture".into(),
                force_dcr: false,
            };
            let http = Client::new();
            let reg = Registration::register(&http, &remote, CALLBACK, None)
                .await
                .unwrap();
            let auth = url(&reg.authorize("state", "verifier").unwrap()).unwrap();
            let params = auth
                .query_pairs()
                .collect::<std::collections::HashMap<_, _>>();
            assert_eq!(params["client_id"], ID);
            assert_eq!(params["redirect_uri"], CALLBACK);
            let grant = reg
                .exchange(&http, None, Some("refresh"), &reg.scopes)
                .await
                .unwrap();
            assert_eq!(grant.refresh.as_deref(), Some("refresh"));
            assert_eq!(grant.scopes, ["read"]);
            if !dcr {
                assert!(
                    Registration::register(&http, &remote, "http://localhost/oauth/callback", None)
                        .await
                        .is_err()
                );
            }
            remote.force_dcr = true;
            let forced = Registration::register(&http, &remote, CALLBACK, Some(&reg)).await;
            if dcr {
                let forced = forced.unwrap();
                let auth = url(&forced.authorize("state", "verifier").unwrap()).unwrap();
                assert!(
                    auth.query_pairs()
                        .any(|(k, v)| k == "client_id" && v == "dcr-client")
                );
            } else {
                assert_eq!(
                    forced.err().unwrap().message(),
                    "Force DCR requires an advertised registration endpoint"
                );
            }
            server.abort();
        }
    }

    #[tokio::test]
    async fn discovers_post_only_provider_and_binds_authorization() {
        let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", socket.local_addr().unwrap());
        let endpoint = format!("{base}/mcp");
        let resource = json!({"resource":endpoint,"authorization_servers":[base],"scopes_supported":["read","write","exec"]});
        let metadata = json!({
            "issuer":base,
            "registration_endpoint":format!("{base}/register"),
            "authorization_endpoint":format!("{base}/authorize"),
            "token_endpoint":format!("{base}/token"),
            "authorization_response_iss_parameter_supported":true,
            "code_challenge_methods_supported":["S256"]
        });
        let challenge = format!("Bearer realm=\"api\", resource_metadata=\"{base}/custom\"");
        let scoped = format!("{challenge}, scope=\"read,write admin\"");
        let scoped_resource = json!({"resource":format!("{base}/scoped"),"authorization_servers":[base],"scopes_supported":["other"]});
        let blank_resource =
            json!({"resource":format!("{base}/blank"),"authorization_servers":[base]});
        let app = Router::new()
            .route(
                "/scoped",
                post(async move || {
                    (
                        axum::http::StatusCode::UNAUTHORIZED,
                        [("www-authenticate", scoped.replace("/custom", "/scope-info"))],
                    )
                }),
            )
            .route("/scope-info", get(async move || Json(scoped_resource)))
            .route(
                "/.well-known/oauth-protected-resource/blank",
                get(async move || Json(blank_resource)),
            )
            .route(
                "/mcp",
                post(async move || {
                    (
                        axum::http::StatusCode::UNAUTHORIZED,
                        [("www-authenticate", challenge)],
                    )
                }),
            )
            .route("/custom", get(async move || Json(resource)))
            .route(
                "/.well-known/oauth-authorization-server",
                get(async move || Json(metadata)),
            )
            .route(
                "/register",
                post(async |Json(body): Json<Value>| {
                    assert_eq!(body["token_endpoint_auth_method"], "none");
                    assert_eq!(body["application_type"], "native");
                    assert_eq!(body["scope"], "read write exec");
                    Json(json!({"client_id":"fixture"}))
                }),
            )
            .route(
                "/token",
                post(async || {
                    (
                        axum::http::StatusCode::BAD_REQUEST,
                        Json(json!({"error":"invalid_grant"})),
                    )
                }),
            );
        let server = tokio::spawn(async move { axum::serve(socket, app).await.unwrap() });
        let remote = Remote {
            endpoint: endpoint.clone(),
            auth: "dcr".into(),
            requested_scopes: vec![],
            force_dcr: false,
            display_name: "fixture".into(),
        };
        let http = Client::new();
        let scoped = url(&format!("{base}/scoped")).unwrap();
        assert_eq!(
            discover(&http, &scoped, &[]).await.unwrap().2,
            ["read,write", "admin"]
        );
        assert_eq!(
            discover(&http, &scoped, &["custom".into()])
                .await
                .unwrap()
                .2,
            ["custom"]
        );
        assert!(
            discover(&http, &url(&format!("{base}/blank")).unwrap(), &[])
                .await
                .unwrap()
                .2
                .is_empty()
        );
        let reg =
            Registration::register(&http, &remote, "http://localhost:8080/oauth/callback", None)
                .await
                .unwrap();
        assert!(!reg.accepts_issuer(None));
        assert!(!reg.accepts_issuer(Some(&format!("{base}/"))));
        assert!(reg.accepts_issuer(Some(&base)));
        let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        let auth = url(&reg.authorize("state", verifier).unwrap()).unwrap();
        let params = auth
            .query_pairs()
            .collect::<std::collections::HashMap<_, _>>();
        assert_eq!(params["resource"], endpoint);
        assert_eq!(params["client_id"], "fixture");
        assert_eq!(params["scope"], "read write exec");
        assert_eq!(
            params["code_challenge"],
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
        assert!(!auth.as_str().contains(verifier));
        let error = reg
            .exchange(&http, None, Some("revoked"), &[])
            .await
            .err()
            .unwrap();
        assert_eq!(error.code(), tonic::Code::Unauthenticated);
        server.abort();
    }
}
