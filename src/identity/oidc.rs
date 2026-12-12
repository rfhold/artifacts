use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use reqwest::{Client, RequestBuilder, redirect::Policy};
use ring::signature::{RSA_PKCS1_2048_8192_SHA256, RsaPublicKeyComponents};
use serde::{Deserialize, de::DeserializeOwned};
use std::{
    env,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use url::{Host, Url};

pub struct Provider {
    pub issuer: String,
    pub client_id: String,
    secret: String,
    callback: String,
    client: Client,
    metadata: Metadata,
}

#[derive(Deserialize)]
struct Metadata {
    issuer: String,
    authorization_endpoint: String,
    token_endpoint: String,
    jwks_uri: String,
    code_challenge_methods_supported: Option<Vec<String>>,
}

#[derive(Deserialize)]
struct Tokens {
    id_token: String,
}

#[derive(Deserialize)]
struct Keys {
    keys: Vec<Key>,
}

#[derive(Deserialize)]
struct Key {
    kty: String,
    kid: Option<String>,
    alg: Option<String>,
    r#use: Option<String>,
    n: Option<String>,
    e: Option<String>,
}

#[derive(Deserialize)]
struct Header {
    alg: String,
    kid: String,
    crit: Option<Vec<String>>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Audience {
    Single(String),
    Multiple(Vec<String>),
}

#[derive(Deserialize)]
pub struct Claims {
    iss: String,
    pub sub: String,
    aud: Audience,
    azp: Option<String>,
    nonce: String,
    exp: u64,
    iat: u64,
    nbf: Option<u64>,
    pub name: Option<String>,
}

pub fn endpoint(raw: &str, allow_http: bool) -> Result<Url> {
    let url = Url::parse(raw)?;
    let local = match url.host() {
        Some(Host::Domain("localhost")) => true,
        Some(Host::Ipv4(ip)) => ip.is_loopback(),
        Some(Host::Ipv6(ip)) => ip.is_loopback(),
        _ => false,
    };
    ensure!(url.scheme() == "https" || (allow_http && local && url.scheme() == "http"));
    ensure!(url.username().is_empty() && url.password().is_none() && url.fragment().is_none());
    Ok(url)
}

async fn json<T: DeserializeOwned>(request: RequestBuilder) -> Result<T> {
    let mut response = request.send().await?;
    ensure!(response.status().is_success());
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        ensure!(body.len() + chunk.len() <= 512 * 1024);
        body.extend_from_slice(&chunk);
    }
    Ok(serde_json::from_slice(&body)?)
}

impl Provider {
    pub async fn discover() -> Result<Self> {
        let issuer = env::var("OIDC_ISSUER")?;
        let client_id = env::var("OIDC_CLIENT_ID")?;
        let secret = env::var("OIDC_CLIENT_SECRET")?;
        ensure!(!client_id.is_empty() && !secret.is_empty());
        let url = endpoint(&issuer, true)?;
        ensure!(url.query().is_none());
        let client = Client::builder()
            .timeout(Duration::from_secs(10))
            .redirect(Policy::none())
            .build()?;
        let discovery = format!(
            "{}/.well-known/openid-configuration",
            issuer.trim_end_matches('/')
        );
        let metadata: Metadata = json(client.get(discovery)).await?;
        ensure!(metadata.issuer == issuer);
        if let Some(methods) = &metadata.code_challenge_methods_supported {
            ensure!(methods.iter().any(|m| m == "S256"));
        }
        for raw in [
            &metadata.authorization_endpoint,
            &metadata.token_endpoint,
            &metadata.jwks_uri,
        ] {
            endpoint(raw, url.scheme() == "http")?;
        }
        Ok(Self {
            issuer,
            client_id,
            secret,
            client,
            metadata,
            callback: format!("{}/auth/callback", super::origin()),
        })
    }

    pub fn authorize(&self, state: &str, nonce: &str, verifier: &str) -> Result<Url> {
        let mut url = Url::parse(&self.metadata.authorization_endpoint)?;
        url.query_pairs_mut().extend_pairs([
            ("client_id", self.client_id.as_str()),
            ("redirect_uri", &self.callback),
            ("scope", "openid profile"),
            ("response_type", "code"),
            ("state", state),
            ("nonce", nonce),
            ("code_challenge_method", "S256"),
            ("code_challenge", &B64.encode(super::digest(verifier))),
        ]);
        Ok(url)
    }

    pub async fn exchange(&self, code: &str, verifier: &str, nonce: &str) -> Result<Claims> {
        let tokens: Tokens = json(self.client.post(&self.metadata.token_endpoint).form(&[
            ("grant_type", "authorization_code"),
            ("client_id", &self.client_id),
            ("client_secret", &self.secret),
            ("redirect_uri", &self.callback),
            ("code_verifier", verifier),
            ("code", code),
        ]))
        .await?;
        // Fetch current keys on each exchange, including rotations under the same kid.
        let keys = json(self.client.get(&self.metadata.jwks_uri)).await?;
        let claims = verify(&tokens.id_token, keys)?;
        let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
        claims.validate(&self.issuer, &self.client_id, nonce, now)?;
        Ok(claims)
    }
}

fn verify(jwt: &str, keys: Keys) -> Result<Claims> {
    let (signed, signature) = jwt.rsplit_once('.').context("missing signature")?;
    let (header, payload) = signed.split_once('.').context("missing payload")?;
    let header: Header = serde_json::from_slice(&B64.decode(header)?)?;
    ensure!(header.alg == "RS256" && !header.kid.is_empty() && header.crit.is_none());
    let signature = B64.decode(signature)?;
    for key in keys.keys {
        if key.kty != "RSA"
            || key.kid.as_ref() != Some(&header.kid)
            || key.alg.as_deref().is_some_and(|alg| alg != "RS256")
            || key.r#use.as_deref().is_some_and(|usage| usage != "sig")
        {
            continue;
        }
        let public = RsaPublicKeyComponents {
            n: B64.decode(key.n.context("missing modulus")?)?,
            e: B64.decode(key.e.context("missing exponent")?)?,
        };
        if public
            .verify(&RSA_PKCS1_2048_8192_SHA256, signed.as_bytes(), &signature)
            .is_ok()
        {
            return Ok(serde_json::from_slice(&B64.decode(payload)?)?);
        }
    }
    anyhow::bail!("invalid ID token signature")
}

impl Claims {
    fn validate(&self, issuer: &str, client: &str, nonce: &str, now: u64) -> Result<()> {
        ensure!(self.iss == issuer && self.nonce == nonce);
        ensure!(
            !self.sub.is_empty()
                && self.sub.len() <= 255
                && self.sub.is_ascii()
                && !self.sub.contains('\0')
        );
        let audiences = match &self.aud {
            Audience::Single(aud) => std::slice::from_ref(aud),
            Audience::Multiple(auds) => auds.as_slice(),
        };
        ensure!(audiences.iter().any(|a| a == client));
        match &self.azp {
            Some(azp) => ensure!(azp == client),
            None => ensure!(audiences.len() == 1),
        }
        ensure!(self.exp > now && self.iat < self.exp);
        ensure!(self.iat <= now + 30 && self.iat >= now.saturating_sub(630));
        ensure!(self.nbf.is_none_or(|nbf| nbf <= now + 30));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const MODULUS: &str = "ps9DD5p5AiTy5moGnwZk1Rk-gflMdiKjgimz-Y6obnMadt-TFbLuhb_RGOep2AbQPBoEIvesJ4WCq42gyPDRiid-cZNMqKuctYBFnBEkesS0JDAWb4fKWn5BRpT_Z1GMZot3z560CJVCLtahtp_wSZEEgW8Bs5Asr-e65CJVOCwNC1Lm4Ae-MyOEQ8Z5B5gg05tDPrs2yJXa1DqfiOsj3UiVeSapYQHg3ed6zn8i7tSM4tppK42k7jpvYpSoKpmwtxXqE7WsKTdFwL-9ldecGwC5_tu_E8khD4xCPNCPEhJomHYmIrJYjxeB50yUGD-ImAeGH_-uLY-3_UL1JbyC9Q";
    const TOKEN: &str = "eyJhbGciOiJSUzI1NiIsImtpZCI6ImF1dGgifQ.eyJpc3MiOiJodHRwczovL2lzc3Vlci8iLCJzdWIiOiJvbmUiLCJhdWQiOiJhcHAiLCJub25jZSI6Im5vbmNlIiwiZXhwIjoyMDAwLCJpYXQiOjEwMDB9.M6UhJlg7JjEYP52yCdmYAjBcpam_ZA7hM_TjyzB-ejb-fhf_Hm54uyvPyr9KKewAd6dj2vuG97Q83_GdGu-N1aeZsJJXsdx4bgCHg8chTDWmvq05b0hB1FEqNOOrK0MsnkxH655Mf5_HqBFuj429g9n5M5KhiTvwvgsDgCJDMJrL_RggFDAe_EvCIrKUUtROhPUVLAUvvmEU_MJNjDKQttfBbE9c1aGFAGhBqI9leIlRaAzm-_aob6PdCdx8mVYfV0Andraq7jiWOxqzuKB1y4Pg0IBcsMc6y1H99lAQxPXtWxZrVr2R3YZjI7Gs6L0Of_hPmFnO6QbepBqE9M9dVQ";

    fn keys(kid: &str) -> Keys {
        serde_json::from_value(json!({"keys":[
            {"kty":"RSA","kid":"auth","n":"AAAA","e":"AQAB"},
            {"kty":"RSA","kid":kid,"n":MODULUS,"e":"AQAB"}
        ]}))
        .unwrap()
    }

    #[test]
    fn checks_signature_and_current_key() {
        assert_eq!(verify(TOKEN, keys("auth")).unwrap().sub, "one");
        assert!(verify(TOKEN, keys("other")).is_err());
        assert!(verify(&TOKEN.replace("M6Uh", "A6Uh"), keys("auth")).is_err());
    }

    #[test]
    fn binds_issuer_client_nonce_and_time() {
        let mut claims = verify(TOKEN, keys("auth")).unwrap();
        let issuer = "https://issuer/";
        assert!(claims.validate(issuer, "app", "nonce", 1010).is_ok());
        assert!(
            claims
                .validate("https://issuer", "app", "nonce", 1010)
                .is_err()
        );
        assert!(claims.validate(issuer, "other", "nonce", 1010).is_err());
        assert!(claims.validate(issuer, "app", "other", 1010).is_err());
        for now in [900, 1700, 2000] {
            assert!(claims.validate(issuer, "app", "nonce", now).is_err());
        }
        claims.aud = Audience::Multiple(vec!["app".into(), "other".into()]);
        assert!(claims.validate(issuer, "app", "nonce", 1010).is_err());
        claims.azp = Some("other".into());
        assert!(claims.validate(issuer, "app", "nonce", 1010).is_err());
        claims.azp = Some("app".into());
        assert!(claims.validate(issuer, "app", "nonce", 1010).is_ok());
    }

    #[test]
    fn plaintext_only_for_local_provider() {
        assert!(endpoint("http://127.0.0.1:9090/", true).is_ok());
        assert!(endpoint("http://localhost:9090/", false).is_err());
        assert!(endpoint("http://localhost.example/", true).is_err());
        assert!(endpoint("https://foo@example.org/", true).is_err());
    }
}
