//! Public MCP clients authenticate with PKCE. Browser sessions authorize grants,
//! but never authenticate calls to the resource server.
mod clients;
mod tokens;

use axum::{
    Form, Json, Router,
    extract::{DefaultBodyLimit, OriginalUri, Query, State},
    http::{HeaderMap, StatusCode, header},
    response::{Html, IntoResponse, Redirect, Response},
    routing::{get, post},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use ring::rand::{SecureRandom, SystemRandom};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use url::Url;
use uuid::Uuid;

use crate::identity;
pub use tokens::bearer;

const SCOPES: [&str; 7] = [
    "artifacts:read",
    "artifacts:write",
    "stores:read",
    "stores:write",
    "connections:read",
    "connections:write",
    "access:manage",
];
const PROTECTED: &str = "/.well-known/oauth-protected-resource/mcp";

fn resource() -> String {
    format!("{}/mcp", identity::origin())
}

pub fn routes(db: PgPool) -> Router {
    Router::new()
        .route(PROTECTED, get(protected))
        .route("/.well-known/oauth-protected-resource", get(protected))
        .route("/.well-known/oauth-authorization-server", get(metadata))
        .route("/oauth/register", post(clients::register))
        .route("/oauth/authorize", get(authorize).post(consent))
        .route("/oauth/token", post(tokens::token))
        .route("/oauth/revoke", post(tokens::revoke))
        .route("/oauth/grants", get(grants).post(disconnect))
        .layer(DefaultBodyLimit::max(32768))
        .layer(axum::middleware::map_response(
            |mut r: Response| async move {
                r.headers_mut()
                    .insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
                r.headers_mut()
                    .insert(header::REFERRER_POLICY, "same-origin".parse().unwrap());
                r.headers_mut().insert(
                    header::CONTENT_SECURITY_POLICY,
                    "default-src 'none'; style-src 'unsafe-inline'; frame-ancestors 'none'; base-uri 'none'"
                        .parse()
                        .unwrap(),
                );
                r
            },
        ))
        .with_state(db)
}

async fn protected() -> Json<Value> {
    Json(
        json!({"resource":resource(),"authorization_servers":[identity::origin()],
        "bearer_methods_supported":["header"],"scopes_supported":SCOPES}),
    )
}

async fn metadata() -> Json<Value> {
    let issuer = identity::origin();
    Json(json!({
        "issuer":issuer,
        "authorization_endpoint":format!("{issuer}/oauth/authorize"),
        "token_endpoint":format!("{issuer}/oauth/token"),
        "registration_endpoint":format!("{issuer}/oauth/register"),
        "revocation_endpoint":format!("{issuer}/oauth/revoke"),
        "client_id_metadata_document_supported":true,
        "authorization_response_iss_parameter_supported":true,
        "response_types_supported":["code"],
        "grant_types_supported":["authorization_code","refresh_token"],
        "token_endpoint_auth_methods_supported":["none"],
        "revocation_endpoint_auth_methods_supported":["none"],
        "code_challenge_methods_supported":["S256"],
        "scopes_supported":SCOPES
    }))
}

type Result<T> = std::result::Result<T, Error>;
#[derive(Debug)]
struct Error(&'static str);

impl IntoResponse for Error {
    fn into_response(self) -> Response {
        let status = if self.0 == "server_error" {
            StatusCode::INTERNAL_SERVER_ERROR
        } else {
            StatusCode::BAD_REQUEST
        };
        (status, Json(json!({"error":self.0}))).into_response()
    }
}

impl From<sqlx::Error> for Error {
    fn from(_: sqlx::Error) -> Self {
        Self("server_error")
    }
}

fn secret() -> String {
    let mut bytes = [0u8; 32];
    SystemRandom::new().fill(&mut bytes).expect("system random");
    URL_SAFE_NO_PAD.encode(bytes)
}

fn hash(value: &str) -> Vec<u8> {
    Sha256::digest(value.as_bytes()).to_vec()
}

fn scopes(value: &str) -> Result<Vec<String>> {
    let mut result = vec![];
    for scope in value.split(' ') {
        if !SCOPES.contains(&scope) {
            return Err(Error("invalid_scope"));
        }
        if !result.iter().any(|s| s == scope) {
            result.push(scope.to_owned());
        }
    }
    Ok(result)
}

#[derive(Deserialize)]
struct Authorization {
    response_type: String,
    client_id: String,
    redirect_uri: String,
    resource: String,
    state: Option<String>,
    scope: Option<String>,
    code_challenge_method: String,
    code_challenge: String,
}

impl Authorization {
    fn validate(&self, audience: &str) -> Result<Vec<String>> {
        if self.response_type != "code" {
            return Err(Error("unsupported_response_type"));
        }
        if self.resource != audience {
            return Err(Error("invalid_target"));
        }
        if self.code_challenge_method != "S256"
            || !URL_SAFE_NO_PAD
                .decode(&self.code_challenge)
                .is_ok_and(|v| v.len() == 32)
        {
            return Err(Error("invalid_request"));
        }
        scopes(self.scope.as_deref().unwrap_or("artifacts:read"))
    }
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

const PAGE: &str = concat!(
    r#"<!doctype html><html lang="en"><meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1"><title>MCP access</title>
<style>"#,
    include_str!("grant.css"),
    r#"
body{margin:auto;max-width:42rem;padding:1.25rem}
h1{font-size:1.55rem}ul{padding:0;list-style:none}li{margin:.4rem 0;padding:.65rem;border-radius:.6rem;background:#17232e;border:1px solid #344653}
small{display:block;color:#a9bfce}form{margin-bottom:1rem}form>*:not(button){flex-basis:100%;min-width:0}
</style>"#
);

fn permissions(scopes: &[String]) -> String {
    scopes.iter().map(|s| {
        let action = match s.as_str() {
            "artifacts:read"=>"View accessible apps, source, builds and notification warnings",
            "artifacts:write"=>"Create, edit, publish and delete apps and manage origins",
            "stores:read"=>"Read accessible stores, records and objects",
            "stores:write"=>"Create, change and delete stores, records and objects",
            "connections:read"=>"View MCP server settings",
            "connections:write"=>"Create, change, test and delete MCP connections",
            "access:manage"=>"View and change sharing, public access and store permissions for resources you administer",
            _=>"Other permission",
        };
        format!("<li>{action}<small>{}</small></li>",escape(s))
    }).collect()
}

async fn authorize(
    State(db): State<PgPool>,
    headers: HeaderMap,
    OriginalUri(uri): OriginalUri,
    Query(request): Query<Authorization>,
) -> Result<Response> {
    let requested = request.validate(&resource())?;
    let Some(user) = identity::user(&db, &headers)
        .await
        .map_err(|_| Error("server_error"))?
    else {
        let next = format!("/oauth/authorize?{}", uri.query().unwrap_or_default());
        let query = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("next", &next)
            .finish();
        return Ok(Redirect::to(&format!("/auth/login?{query}")).into_response());
    };
    let client = clients::resolve(&db, &request.client_id, &request.redirect_uri).await?;
    let allowed = client.allowed_scopes()?;
    if requested.iter().any(|s| !allowed.contains(s)) {
        return Err(Error("invalid_scope"));
    }
    let nonce = secret();
    sqlx::query("DELETE FROM mcp_grants WHERE expires_at <= now()")
        .execute(&db)
        .await?;
    let mut tx = db.begin().await?;
    if !identity::lock_session(&mut tx, &user, identity::session_hash(&headers)).await? {
        return Err(Error("access_denied"));
    }
    sqlx::query("INSERT INTO mcp_grants
        (id,user_id,client_id,redirect_uri,resource,scopes,challenge,client_state,consent_hash,allow_refresh,expires_at)
        VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,now()+interval '10 minutes')")
        .bind(Uuid::new_v4()).bind(&user).bind(&request.client_id).bind(&request.redirect_uri)
        .bind(&request.resource).bind(&requested).bind(request.code_challenge).bind(request.state)
        .bind(hash(&nonce)).bind(client.allow_refresh()).execute(&mut *tx).await?;
    tx.commit().await?;
    let duration = if client.allow_refresh() {
        "30 days"
    } else {
        "one hour"
    };
    Ok(Html(format!(r#"{PAGE}
        <h1>Allow this client to act as you?</h1>
        <p>Account: <bdi>{}</bdi></p>
        <p>Client ID: <code><bdi>{}</bdi></code></p>
        <p>Callback: <code><bdi>{}</bdi></code></p>
        <p>Check the client ID and callback. Anyone can register a client.</p>
        <p>This client requests these permissions on <code>{}</code> for up to {duration}:</p>
        <ul>{}</ul>
        <p>These permissions apply to all resources your account can access. Write access allows changes.</p>
        <p>You can <a href="/oauth/grants">revoke access</a> at any time.</p>
        <form method="post" action="/oauth/authorize">
        <input type="hidden" name="nonce" value="{nonce}">
        <button name="decision" value="deny">Deny</button>
        <button name="decision" value="allow">Allow</button></form>"#,
        escape(&user),escape(&request.client_id),escape(&request.redirect_uri),escape(&request.resource),
        permissions(&requested))).into_response())
}

#[derive(Deserialize)]
struct Decision {
    nonce: String,
    decision: String,
}

async fn browser_post(db: &PgPool, headers: &HeaderMap) -> Result<String> {
    let mut origins = headers.get_all(header::ORIGIN).iter();
    if !origins
        .next()
        .is_some_and(|h| h == identity::origin().as_str())
        || origins.next().is_some()
    {
        return Err(Error("access_denied"));
    }
    identity::user(db, headers)
        .await
        .map_err(|_| Error("server_error"))?
        .ok_or(Error("access_denied"))
}

async fn consent(
    State(db): State<PgPool>,
    headers: HeaderMap,
    Form(form): Form<Decision>,
) -> Result<Redirect> {
    let user = browser_post(&db, &headers).await?;
    let code = secret();
    let (query,key,value)=match form.decision.as_str() {
        "allow"=>(
            sqlx::query_as::<_,(String,Option<String>)>(
                "UPDATE mcp_grants SET consent_hash=NULL,code_hash=$1,expires_at=now()+interval '1 minute'
                 WHERE consent_hash=$2 AND user_id=$3 AND resource=$4 AND expires_at>now()
                 RETURNING redirect_uri,client_state"
            ).bind(hash(&code)), "code",code.as_str()
        ),
        "deny"=>(
            sqlx::query_as("DELETE FROM mcp_grants WHERE consent_hash=$1 AND user_id=$2
                 AND resource=$3 AND expires_at>now() RETURNING redirect_uri,client_state"),
            "error","access_denied"
        ),
        _=>return Err(Error("invalid_request")),
    };
    let (redirect, state) = query
        .bind(hash(&form.nonce))
        .bind(user)
        .bind(resource())
        .fetch_optional(&db)
        .await?
        .ok_or(Error("access_denied"))?;
    let mut target = Url::parse(&redirect).map_err(|_| Error("invalid_redirect_uri"))?;
    target
        .query_pairs_mut()
        .append_pair(key, value)
        .append_pair("iss", &identity::origin());
    if let Some(s) = state {
        target.query_pairs_mut().append_pair("state", &s);
    }
    Ok(Redirect::to(target.as_str()))
}

async fn grants(State(db): State<PgPool>, headers: HeaderMap) -> Result<Response> {
    let Some(user) = identity::user(&db, &headers)
        .await
        .map_err(|_| Error("server_error"))?
    else {
        return Ok(Redirect::to("/auth/login?next=/oauth/grants").into_response());
    };
    let rows = sqlx::query_as::<_, (Uuid, String, String, Vec<String>)>(
        "SELECT id,client_id,redirect_uri,scopes FROM mcp_grants
         WHERE user_id=$1 AND resource=$2 AND consent_hash IS NULL AND expires_at>now()
         ORDER BY expires_at DESC",
    )
    .bind(&user)
    .bind(resource())
    .fetch_all(&db)
    .await?;
    let mut page = format!("{PAGE}<h1>MCP access</h1><p>Account: {}</p>", escape(&user));
    if rows.is_empty() {
        page.push_str("<p>No clients have access.</p>");
    }
    for (id, client, redirect, scopes) in rows {
        page.push_str(&format!(
            r#"<form method="post" action="/oauth/grants">
            <p>Client ID: <bdi>{}</bdi></p><p>Callback: <bdi>{}</bdi></p>
            <ul>{}</ul><button name="id" value="{id}">Revoke access</button></form>"#,
            escape(&client),
            escape(&redirect),
            permissions(&scopes)
        ));
    }
    Ok(Html(page).into_response())
}

#[derive(Deserialize)]
struct Disconnect {
    id: String,
}

async fn disconnect(
    State(db): State<PgPool>,
    headers: HeaderMap,
    Form(form): Form<Disconnect>,
) -> Result<Redirect> {
    let user = browser_post(&db, &headers).await?;
    sqlx::query("DELETE FROM mcp_grants WHERE id=$1 AND user_id=$2 AND resource=$3")
        .bind(Uuid::parse_str(&form.id).map_err(|_| Error("invalid_request"))?)
        .bind(user)
        .bind(resource())
        .execute(&db)
        .await?;
    Ok(Redirect::to("/oauth/grants"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn bearer_challenge_and_discovery_agree() {
        let db = PgPool::connect_lazy("postgres://localhost/unused").unwrap();
        let mut headers = HeaderMap::new();
        headers.insert(header::COOKIE, "session=anything".parse().unwrap());
        let rejection = bearer(&db, &headers).await.unwrap_err();
        assert_eq!(rejection.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(
            rejection.headers()[header::WWW_AUTHENTICATE],
            format!(
                "Bearer resource_metadata=\"{}{PROTECTED}\"",
                identity::origin()
            )
        );
        headers.append(
            header::AUTHORIZATION,
            format!("Bearer {}", secret()).parse().unwrap(),
        );
        headers.append(
            header::AUTHORIZATION,
            format!("Bearer {}", secret()).parse().unwrap(),
        );
        assert_eq!(
            bearer(&db, &headers).await.unwrap_err().status(),
            StatusCode::UNAUTHORIZED
        );
        let Json(protection) = protected().await;
        let Json(server) = metadata().await;
        assert_eq!(protection["authorization_servers"][0], server["issuer"]);
        assert_eq!(protection["resource"], resource());
        assert_eq!(protection["scopes_supported"], server["scopes_supported"]);
        assert_eq!(server["client_id_metadata_document_supported"], true);
        assert_eq!(
            server["registration_endpoint"],
            format!("{}/oauth/register", identity::origin())
        );
    }

    #[test]
    fn exact_audience_scopes_and_s256_only() {
        let mut req = Authorization {
            response_type: "code".into(),
            client_id: "c".into(),
            redirect_uri: "https://client/cb".into(),
            resource: "https://host/mcp".into(),
            state: None,
            scope: Some("stores:read stores:read".into()),
            code_challenge_method: "S256".into(),
            code_challenge: secret(),
        };
        assert_eq!(req.validate("https://host/mcp").unwrap(), ["stores:read"]);
        assert!(req.validate("https://other/mcp").is_err());
        req.scope = Some("stores:read admin".into());
        assert!(req.validate("https://host/mcp").is_err());
        req.scope = None;
        req.code_challenge_method = "plain".into();
        assert!(req.validate("https://host/mcp").is_err());
        req.code_challenge_method = "S256".into();
        req.code_challenge = "bad".into();
        assert!(req.validate("https://host/mcp").is_err());
    }
}
