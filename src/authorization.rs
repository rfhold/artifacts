//! Public MCP clients authenticate with PKCE. Browser sessions authorize grants,
//! but never authenticate calls to the resource server.
mod clients;
#[cfg(test)]
mod flow;
mod tokens;

use axum::{
    Extension, Form, Json, Router,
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

use crate::{bridge::Service, identity};
pub use tokens::{bearer, endpoint_bearer};

const SCOPES: [&str; 7] = [
    "artifacts:read",
    "artifacts:write",
    "stores:read",
    "stores:write",
    "connections:read",
    "connections:write",
    "access:manage",
];
const ENDPOINT_SCOPES: [&str; 2] = ["endpoint:read", "endpoint:call"];
const PROTECTED: &str = "/.well-known/oauth-protected-resource/mcp";

fn all_scopes() -> impl Iterator<Item = &'static str> {
    SCOPES.into_iter().chain(ENDPOINT_SCOPES)
}

fn resource() -> String {
    format!("{}/mcp", identity::origin())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Audience {
    Platform,
    Endpoint(Uuid),
}

impl Audience {
    fn parse(value: &str) -> Result<Self> {
        let base = resource();
        if value == base {
            return Ok(Self::Platform);
        }
        Self::endpoint(value, &base)
    }

    fn endpoint(value: &str, base: &str) -> Result<Self> {
        let id = value
            .strip_prefix(base)
            .and_then(|s| s.strip_prefix('/'))
            .and_then(|s| Uuid::parse_str(s).ok().filter(|id| id.to_string() == s))
            .ok_or(Error("invalid_target"))?;
        Ok(Self::Endpoint(id))
    }

    fn url(self, base: &str) -> String {
        match self {
            Self::Platform => base.to_owned(),
            Self::Endpoint(id) => format!("{base}/{id}"),
        }
    }

    fn scopes(self) -> &'static [&'static str] {
        match self {
            Self::Platform => &SCOPES,
            Self::Endpoint(_) => &ENDPOINT_SCOPES,
        }
    }

    fn permits(self, scopes: &[String]) -> bool {
        !scopes.is_empty() && scopes.iter().all(|s| self.scopes().contains(&s.as_str()))
    }

    async fn begin_grant(
        self,
        db: &PgPool,
        runtime: Option<Extension<Service>>,
        user: &str,
    ) -> Result<sqlx::Transaction<'static, sqlx::Postgres>> {
        let Self::Endpoint(id) = self else {
            return Ok(db.begin().await?);
        };
        let Extension(runtime) = runtime.ok_or(Error("access_denied"))?;
        let build = runtime
            .external_build(user, id)
            .await
            .map_err(|_| Error("access_denied"))?;
        // Resolve blobs before taking locks. Pin the validated promotion until commit.
        let mut tx = db.begin().await?;
        sqlx::query(
            "SELECT d.id FROM documents d JOIN promotions p ON p.artifact_id=d.id
             JOIN builds b ON b.id=p.active AND b.artifact_id=d.id
             WHERE d.owner_id=$1 AND d.kind='artifact' AND d.id=$2 AND p.active=$3
             AND b.status='succeeded' AND b.endpoint_abi=1 AND b.actor=d.principal
             AND can_access(d.principal,d.acl,$4,'view') FOR SHARE OF d,p,b",
        )
        .bind(crate::OWNER)
        .bind(id)
        .bind(build)
        .bind(user)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(Error("access_denied"))?;
        Ok(tx)
    }
}

pub fn routes(db: PgPool) -> Router {
    Router::new()
        .route(PROTECTED, get(protected))
        .route(&format!("{PROTECTED}/{{id}}"), get(endpoint_protected))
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
    protection(Audience::Platform)
}

async fn endpoint_protected(OriginalUri(uri): OriginalUri) -> Result<Json<Value>> {
    Ok(protection(Audience::endpoint(uri.path(), PROTECTED)?))
}

fn protection(audience: Audience) -> Json<Value> {
    Json(
        json!({"resource":audience.url(&resource()),"authorization_servers":[identity::origin()],
        "bearer_methods_supported":["header"],"scopes_supported":audience.scopes()}),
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
        "scopes_supported":all_scopes().collect::<Vec<_>>()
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
        if !all_scopes().any(|s| s == scope) {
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
    fn validate(&self) -> Result<(Audience, Vec<String>)> {
        if self.response_type != "code" {
            return Err(Error("unsupported_response_type"));
        }
        let audience = Audience::parse(&self.resource)?;
        if self.code_challenge_method != "S256"
            || !URL_SAFE_NO_PAD
                .decode(&self.code_challenge)
                .is_ok_and(|v| v.len() == 32)
        {
            return Err(Error("invalid_request"));
        }
        let default = match audience {
            Audience::Platform => "artifacts:read",
            Audience::Endpoint(_) => "endpoint:read",
        };
        let requested = scopes(self.scope.as_deref().unwrap_or(default))?;
        if !audience.permits(&requested) {
            return Err(Error("invalid_scope"));
        }
        Ok((audience, requested))
    }
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('"', "&quot;")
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
            "endpoint:read"=>"Discover the app’s MCP capabilities and read data it exposes to you",
            "endpoint:call"=>"Run the app’s MCP tools as you. These tools may change data or trigger actions",
            _=>"Other permission",
        };
        format!("<li>{action}<small>{}</small></li>",escape(s))
    }).collect()
}

async fn authorize(
    State(db): State<PgPool>,
    runtime: Option<Extension<Service>>,
    headers: HeaderMap,
    OriginalUri(uri): OriginalUri,
    Query(request): Query<Authorization>,
) -> Result<Response> {
    let (audience, requested) = request.validate()?;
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
    let mut tx = audience.begin_grant(&db, runtime, &user).await?;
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
    let notice = match audience {
        Audience::Platform => {
            "These permissions apply to all resources your account can access. Write access allows changes."
        }
        Audience::Endpoint(_) => {
            "These permissions apply only to this app’s endpoint, including future promoted versions. Your app permissions and grants still apply."
        }
    };
    Ok(Html(format!(
        r#"{PAGE}
        <h1>Allow this client to act as you?</h1>
        <p>Account: <bdi>{}</bdi></p>
        <p>Client ID: <code><bdi>{}</bdi></code></p>
        <p>Callback: <code><bdi>{}</bdi></code></p>
        <p>Check the client ID and callback. Anyone can register a client.</p>
        <p>This client requests these permissions on <code>{target}</code> for up to {duration}:</p>
        <ul>{}</ul>
        <p>{notice}</p>
        <p>You can <a href="/oauth/grants">revoke access</a> at any time.</p>
        <form method="post" action="/oauth/authorize">
        <input type="hidden" name="nonce" value="{nonce}">
        <input type="hidden" name="resource" value="{target}">
        <button name="decision" value="deny">Deny</button>
        <button name="decision" value="allow">Allow</button></form>"#,
        escape(&user),
        escape(&request.client_id),
        escape(&request.redirect_uri),
        permissions(&requested),
        target = escape(&request.resource)
    ))
    .into_response())
}

#[derive(Deserialize)]
struct Decision {
    nonce: String,
    decision: String,
    #[serde(default = "resource")]
    resource: String,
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
    runtime: Option<Extension<Service>>,
    headers: HeaderMap,
    Form(form): Form<Decision>,
) -> Result<Redirect> {
    let user = browser_post(&db, &headers).await?;
    let audience = Audience::parse(&form.resource)?;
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
    let mut tx = if form.decision == "allow" {
        audience.begin_grant(&db, runtime, &user).await?
    } else {
        db.begin().await?
    };
    if !identity::lock_session(&mut tx, &user, identity::session_hash(&headers)).await? {
        return Err(Error("access_denied"));
    }
    let (redirect, state) = query
        .bind(hash(&form.nonce))
        .bind(user)
        .bind(form.resource)
        .fetch_optional(&mut *tx)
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
    tx.commit().await?;
    Ok(Redirect::to(target.as_str()))
}

async fn grants(State(db): State<PgPool>, headers: HeaderMap) -> Result<Response> {
    let Some(user) = identity::user(&db, &headers)
        .await
        .map_err(|_| Error("server_error"))?
    else {
        return Ok(Redirect::to("/auth/login?next=/oauth/grants").into_response());
    };
    let rows = sqlx::query_as::<_, (Uuid, String, String, String, Vec<String>)>(
        "SELECT id,client_id,redirect_uri,resource,scopes FROM mcp_grants
         WHERE user_id=$1 AND consent_hash IS NULL AND expires_at>now()
         ORDER BY expires_at DESC",
    )
    .bind(&user)
    .fetch_all(&db)
    .await?;
    let mut page = format!("{PAGE}<h1>MCP access</h1><p>Account: {}</p>", escape(&user));
    let mut grants = rows
        .into_iter()
        .filter(|row| Audience::parse(&row.3).is_ok())
        .peekable();
    if grants.peek().is_none() {
        page.push_str("<p>No clients have access.</p>");
    }
    for (id, client, redirect, target, scopes) in grants {
        page.push_str(&format!(
            r#"<form method="post" action="/oauth/grants">
            <p>Client ID: <bdi>{}</bdi></p><p>Callback: <bdi>{}</bdi></p>
            <p>Resource: <code>{target}</code></p>
            <input type="hidden" name="resource" value="{target}">
            <ul>{}</ul><button name="id" value="{id}">Revoke access</button></form>"#,
            escape(&client),
            escape(&redirect),
            permissions(&scopes),
            target = escape(&target)
        ));
    }
    Ok(Html(page).into_response())
}

#[derive(Deserialize)]
struct Disconnect {
    id: String,
    #[serde(default = "resource")]
    resource: String,
}

async fn disconnect(
    State(db): State<PgPool>,
    headers: HeaderMap,
    Form(form): Form<Disconnect>,
) -> Result<Redirect> {
    let user = browser_post(&db, &headers).await?;
    Audience::parse(&form.resource)?;
    sqlx::query("DELETE FROM mcp_grants WHERE id=$1 AND user_id=$2 AND resource=$3")
        .bind(Uuid::parse_str(&form.id).map_err(|_| Error("invalid_request"))?)
        .bind(user)
        .bind(form.resource)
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
        assert_eq!(protection["scopes_supported"], json!(SCOPES));
        assert_eq!(
            server["scopes_supported"],
            json!(all_scopes().collect::<Vec<_>>())
        );
        assert_eq!(server["client_id_metadata_document_supported"], true);
        assert_eq!(
            server["registration_endpoint"],
            format!("{}/oauth/register", identity::origin())
        );
    }

    #[tokio::test]
    async fn endpoint_challenge_and_discovery_are_specific_to_one_canonical_id() {
        let db = PgPool::connect_lazy("postgres://localhost/unused").unwrap();
        let id = Uuid::new_v4();
        let mut headers = HeaderMap::new();
        headers.insert(
            header::COOKIE,
            format!("artifacts-session={}", secret()).parse().unwrap(),
        );
        let path = format!("{PROTECTED}/{id}");
        for auth in [None, Some("Basic abc"), Some("Bearer malformed")] {
            if let Some(auth) = auth {
                headers.insert(header::AUTHORIZATION, auth.parse().unwrap());
            }
            let rejection = endpoint_bearer(&db, &headers, id).await.unwrap_err();
            assert_eq!(rejection.status(), StatusCode::UNAUTHORIZED);
            assert_eq!(
                rejection.headers()[header::WWW_AUTHENTICATE],
                format!("Bearer resource_metadata=\"{}{path}\"", identity::origin())
            );
        }
        let Json(doc) = endpoint_protected(OriginalUri(path.parse().unwrap()))
            .await
            .unwrap();
        assert_eq!(doc["resource"], format!("{}/{id}", resource()));
        assert_eq!(doc["scopes_supported"], json!(ENDPOINT_SCOPES));
        assert_eq!(doc["authorization_servers"], json!([identity::origin()]));
        let encoded = path.replace('-', "%2D");
        assert!(
            endpoint_protected(OriginalUri(encoded.parse().unwrap()))
                .await
                .is_err()
        );
    }

    #[test]
    fn endpoint_audiences_reject_aliases_and_foreign_origins() {
        let id = Uuid::from_u128(0xabcdef);
        let base = resource();
        let target = format!("{base}/{id}");
        assert_eq!(Audience::parse(&target).unwrap(), Audience::Endpoint(id));
        for bad in [
            format!("{base}/"),
            format!("{base}/{}", id.simple()),
            format!("{base}/{}", id.to_string().to_uppercase()),
            format!("{base}//{id}"),
            format!("{target}/"),
            format!("{target}?extra"),
            format!("{target}#extra"),
            format!("{base}/../mcp/{id}"),
            target.replace('-', "%2D"),
            format!("https://foreign.invalid/mcp/{id}"),
        ] {
            assert!(Audience::parse(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn exact_audience_scopes_and_s256_only() {
        let mut req = Authorization {
            response_type: "code".into(),
            client_id: "c".into(),
            redirect_uri: "https://client/cb".into(),
            resource: resource(),
            state: None,
            scope: Some("stores:read stores:read".into()),
            code_challenge_method: "S256".into(),
            code_challenge: secret(),
        };
        assert_eq!(req.validate().unwrap().1, ["stores:read"]);
        req.scope = Some("stores:read admin".into());
        assert!(req.validate().is_err());
        req.scope = Some("endpoint:read".into());
        assert!(req.validate().is_err());
        req.scope = None;
        assert_eq!(req.validate().unwrap().1, ["artifacts:read"]);
        req.resource = format!("{}/{}", resource(), Uuid::new_v4());
        assert_eq!(req.validate().unwrap().1, ["endpoint:read"]);
        req.scope = Some("endpoint:read endpoint:call".into());
        assert_eq!(req.validate().unwrap().1, ENDPOINT_SCOPES);
        req.scope = Some("endpoint:read stores:read".into());
        assert!(req.validate().is_err());
        req.scope = None;
        req.code_challenge_method = "plain".into();
        assert!(req.validate().is_err());
        req.code_challenge_method = "S256".into();
        req.code_challenge = "bad".into();
        assert!(req.validate().is_err());
    }
}
