mod admin;
mod oidc;

use anyhow::{Result, ensure};
use axum::{
    Json, Router,
    extract::{Query, Request, State},
    http::{HeaderMap, HeaderValue, Method, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Redirect, Response},
    routing::{get, post},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use std::env;
use uuid::Uuid;

const SESSION: &str = "artifacts-session";
const LOGIN: &str = "artifacts-login";
const SESSION_SECONDS: i32 = 12 * 3600;

pub fn origin() -> String {
    let raw = env::var("ARTIFACTS_ORIGIN").unwrap_or_else(|_| "http://localhost:8080".into());
    let url = oidc::endpoint(&raw, true).expect("invalid ARTIFACTS_ORIGIN");
    assert!(
        url.path() == "/" && url.query().is_none(),
        "expected a bare ARTIFACTS_ORIGIN"
    );
    url.origin().ascii_serialization()
}

pub fn routes(db: PgPool) -> Router {
    let _ = origin();
    Router::new()
        .route("/auth/login", get(login))
        .route("/auth/callback", get(callback))
        .route("/auth/me", get(me).post(rename))
        .route("/auth/logout", post(logout))
        .route("/api/admin/users", get(admin::list))
        .route("/api/admin/users/{id}", post(admin::change))
        .layer(middleware::from_fn(guard))
        .with_state(db)
}

fn valid_host(host: &str) -> bool {
    origin()
        .split_once("://")
        .is_some_and(|(_, expected)| expected.eq_ignore_ascii_case(host))
}

async fn guard(request: Request, next: Next) -> Response {
    let authority = request.uri().authority();
    let headers = request.headers();
    let host = headers.get(header::HOST);
    if (authority.is_none() && host.is_none())
        || authority.is_some_and(|a| !valid_host(a.as_str()))
        || host.is_some_and(|h| !valid_host(h.to_str().unwrap_or_default()))
        || (request.method() == Method::POST && !same_origin(headers, &origin()))
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    let mut response = next.run(request).await;
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response.headers_mut().insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    response
}

fn same_origin(headers: &HeaderMap, expected: &str) -> bool {
    let mut origins = headers.get_all(header::ORIGIN).iter();
    origins.next().is_some_and(|h| h == expected) && origins.next().is_none()
}

fn random() -> Result<String> {
    let mut bytes = [0; 32];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| anyhow::anyhow!("randomness unavailable"))?;
    Ok(B64.encode(bytes))
}

fn digest(value: &str) -> Vec<u8> {
    Sha256::digest(value.as_bytes()).to_vec()
}

fn cookie_name(name: &str) -> String {
    if origin().starts_with("https:") {
        format!("__Host-{name}")
    } else {
        name.into()
    }
}

pub fn session_hash(headers: &HeaderMap) -> Option<Vec<u8>> {
    cookie_hash(headers, SESSION)
}

fn cookie_hash(headers: &HeaderMap, name: &str) -> Option<Vec<u8>> {
    let expected = cookie_name(name);
    let mut found = None;
    for header in headers.get_all(header::COOKIE) {
        for pair in header.to_str().ok()?.split(';') {
            if let Some((name, value)) = pair.trim().split_once('=')
                && name == expected
            {
                if found.is_some() || value.len() != 43 {
                    return None;
                }
                found = Some(digest(value));
            }
        }
    }
    found
}

fn cookie(response: &mut Response, name: &str, value: &str, seconds: i32) {
    let name = cookie_name(name);
    let secure = if name.starts_with("__Host-") {
        "; Secure"
    } else {
        ""
    };
    let value =
        format!("{name}={value}; Path=/; HttpOnly; SameSite=Lax; Max-Age={seconds}{secure}");
    response
        .headers_mut()
        .append(header::SET_COOKIE, value.parse().unwrap());
}

fn legacy_subject() -> Option<String> {
    env::var("ARTIFACTS_LEGACY_SUBJECT")
        .ok()
        .filter(|s| !s.is_empty())
}

#[derive(Serialize)]
struct Profile {
    id: String,
    name: String,
}

async fn profile(db: &PgPool, headers: &HeaderMap) -> Result<Option<Profile>> {
    if headers
        .get(header::HOST)
        .is_some_and(|v| !valid_host(v.to_str().unwrap_or_default()))
    {
        return Ok(None);
    }
    let Some(hash) = cookie_hash(headers, SESSION) else {
        return Ok(None);
    };
    let row: Option<(String, String)> = sqlx::query_as(
        "SELECT u.id, u.name FROM browser_sessions s JOIN users u ON u.id=s.user_id
         WHERE s.token_hash=$1 AND s.origin=$2 AND s.expires_at>now()
           AND NOT u.suspended AND u.issuer=$3 AND (u.id <> 'default' OR u.subject=$4)",
    )
    .bind(hash)
    .bind(origin())
    .bind(env::var("OIDC_ISSUER")?)
    .bind(legacy_subject())
    .fetch_optional(db)
    .await?;
    Ok(row.map(|(id, name)| Profile { id, name }))
}

pub async fn user(db: &PgPool, headers: &HeaderMap) -> Result<Option<String>> {
    Ok(profile(db, headers).await?.map(|p| p.id))
}

// A revocation waits for in-flight credential issuance, then removes its result.
pub async fn lock_session(
    db: &mut sqlx::PgConnection,
    user: &str,
    hash: Option<Vec<u8>>,
) -> sqlx::Result<bool> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT FROM browser_sessions WHERE user_id=$1 AND token_hash=$2
         AND origin=$3 AND expires_at>clock_timestamp() FOR SHARE)",
    )
    .bind(user)
    .bind(hash)
    .bind(origin())
    .fetch_one(db)
    .await
}

#[derive(Deserialize)]
struct Login {
    next: Option<String>,
}

fn local(path: &str) -> bool {
    path.len() <= 8192
        && path.starts_with('/')
        && !path.starts_with("//")
        && path.bytes().all(|c| c.is_ascii_graphic() && c != b'\\')
}

async fn login(State(db): State<PgPool>, Query(args): Query<Login>) -> Response {
    let path = args.next.as_deref().unwrap_or("/");
    if !local(path) {
        return StatusCode::BAD_REQUEST.into_response();
    }
    start(&db, path)
        .await
        .unwrap_or_else(|_| StatusCode::SERVICE_UNAVAILABLE.into_response())
}

async fn start(db: &PgPool, path: &str) -> Result<Response> {
    let provider = oidc::Provider::discover().await?;
    let (state, browser, nonce, verifier) = (random()?, random()?, random()?, random()?);
    let url = provider.authorize(&state, &nonce, &verifier)?;
    sqlx::query("DELETE FROM oidc_logins WHERE expires_at<=now()")
        .execute(db)
        .await?;
    sqlx::query("DELETE FROM browser_sessions WHERE expires_at<=now()")
        .execute(db)
        .await?;
    sqlx::query(
        "INSERT INTO oidc_logins (state_hash,browser_hash,issuer,client_id,origin,nonce,verifier,return_path)
         VALUES ($1,$2,$3,$4,$5,$6,$7,$8)"
    )
    .bind(digest(&state)).bind(digest(&browser)).bind(provider.issuer).bind(provider.client_id)
    .bind(origin()).bind(nonce).bind(verifier).bind(path).execute(db).await?;
    let mut response = Redirect::to(url.as_str()).into_response();
    cookie(&mut response, LOGIN, &browser, 600);
    Ok(response)
}

#[derive(Deserialize)]
struct Callback {
    code: String,
    state: String,
    iss: Option<String>,
}

async fn callback(
    State(db): State<PgPool>,
    headers: HeaderMap,
    Query(args): Query<Callback>,
) -> Response {
    finish(&db, &headers, args)
        .await
        .unwrap_or_else(|_| StatusCode::UNAUTHORIZED.into_response())
}

async fn finish(db: &PgPool, headers: &HeaderMap, args: Callback) -> Result<Response> {
    ensure!(!args.code.is_empty() && args.state.len() == 43);
    let browser = cookie_hash(headers, LOGIN).ok_or_else(|| anyhow::anyhow!("missing login"))?;
    let (nonce, verifier, path, started): (String,String,String,String) = sqlx::query_as(
        "DELETE FROM oidc_logins WHERE state_hash=$1 AND browser_hash=$2 AND origin=$3
         AND issuer=$4 AND client_id=$5 AND expires_at>now() RETURNING nonce, verifier, return_path, started_at::text"
    )
    .bind(digest(&args.state)).bind(browser).bind(origin())
    .bind(env::var("OIDC_ISSUER")?).bind(env::var("OIDC_CLIENT_ID")?).fetch_one(db).await?;
    let provider = oidc::Provider::discover().await?;
    ensure!(local(&path) && args.iss.is_none_or(|iss| iss == provider.issuer));
    let claims = provider.exchange(&args.code, &verifier, &nonce).await?;
    let name = claims.name.as_deref().and_then(label).unwrap_or("User");
    let token = random()?;
    let mut tx = db.begin().await?;
    let id = enroll(&mut tx, &provider.issuer, &claims.sub, name, &started).await?;
    crate::consent::logout(&mut tx, session_hash(headers)).await?;
    sqlx::query("DELETE FROM browser_sessions WHERE token_hash=$1")
        .bind(cookie_hash(headers, SESSION))
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "INSERT INTO browser_sessions (token_hash,user_id,origin,expires_at)
         VALUES ($1,$2,$3,now()+make_interval(secs=>$4))",
    )
    .bind(digest(&token))
    .bind(&id)
    .bind(origin())
    .bind(f64::from(SESSION_SECONDS))
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    let mut response = Redirect::to(&path).into_response();
    cookie(&mut response, LOGIN, "", 0);
    cookie(&mut response, SESSION, &token, SESSION_SECONDS);
    Ok(response)
}

async fn enroll(
    tx: &mut sqlx::PgConnection,
    issuer: &str,
    subject: &str,
    name: &str,
    started: &str,
) -> Result<String> {
    ensure!(issuer == env::var("OIDC_ISSUER")?);
    let legacy = legacy_subject().as_deref() == Some(subject);
    let proposed = if legacy {
        "default".into()
    } else {
        Uuid::new_v4().to_string()
    };
    let bootstrap = env::var("PLATFORM_ADMIN_SUBJECT")
        .is_ok_and(|configured| !configured.is_empty() && configured == subject);
    if bootstrap {
        admin::lock(tx).await?;
    }
    // Never silently reassign an existing identity when the operator changes the map.
    let id: String = sqlx::query_scalar(
        "INSERT INTO users (id,issuer,subject,name) VALUES ($1,$2,$3,$4)
         ON CONFLICT (issuer,subject) DO UPDATE SET subject=excluded.subject
         WHERE (users.id='default')=$5 AND NOT users.suspended
           AND (users.revoked_at IS NULL OR users.revoked_at<$6::text::timestamptz) RETURNING id",
    )
    .bind(proposed)
    .bind(issuer)
    .bind(subject)
    .bind(name)
    .bind(legacy)
    .bind(started)
    .fetch_one(&mut *tx)
    .await?;
    if bootstrap {
        admin::bootstrap(tx, &id, issuer).await?;
    }
    Ok(id)
}

async fn logout(State(db): State<PgPool>, headers: HeaderMap) -> Result<Response, StatusCode> {
    let mut tx = db
        .begin()
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    crate::consent::logout(&mut tx, session_hash(&headers))
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    sqlx::query("DELETE FROM browser_sessions WHERE token_hash=$1")
        .bind(cookie_hash(&headers, SESSION))
        .execute(&mut *tx)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    tx.commit()
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    sqlx::query("DELETE FROM oidc_logins WHERE browser_hash=$1")
        .bind(cookie_hash(&headers, LOGIN))
        .execute(&db)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let mut response = StatusCode::NO_CONTENT.into_response();
    cookie(&mut response, LOGIN, "", 0);
    cookie(&mut response, SESSION, "", 0);
    Ok(response)
}

async fn me(State(db): State<PgPool>, headers: HeaderMap) -> Result<Json<Profile>, StatusCode> {
    profile(&db, &headers)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .map(Json)
        .ok_or(StatusCode::UNAUTHORIZED)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Rename {
    name: String,
}

fn label(value: &str) -> Option<&str> {
    let value = value.trim();
    (!value.is_empty() && value.chars().count() <= 80 && !value.contains(char::is_control))
        .then_some(value)
}

async fn rename(
    db: State<PgPool>,
    headers: HeaderMap,
    Json(input): Json<Rename>,
) -> Result<Json<Profile>, StatusCode> {
    let Json(mut profile) = me(db.clone(), headers).await?;
    let name = label(&input.name).ok_or(StatusCode::BAD_REQUEST)?;
    sqlx::query("UPDATE users SET name=$1 WHERE id=$2")
        .bind(name)
        .bind(&profile.id)
        .execute(&db.0)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    profile.name = name.into();
    Ok(Json(profile))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_redirects_only() {
        assert!(local(
            "/oauth/authorize?redirect_uri=https%3A%2F%2Fapp.test%2F"
        ));
        for bad in [
            "//evil",
            "/\\evil",
            "https://evil",
            "/\t/evil",
            "/\r\nLocation: x",
            "relative",
        ] {
            assert!(!local(bad));
        }
    }

    #[test]
    fn require_exact_origin_for_writes() {
        let expected = "https://host.test";
        let mut headers = HeaderMap::new();
        assert!(!same_origin(&headers, expected));
        headers.insert(header::ORIGIN, "https://app.host.test".parse().unwrap());
        assert!(!same_origin(&headers, expected));
        headers.insert(header::ORIGIN, expected.parse().unwrap());
        assert!(same_origin(&headers, expected));
        headers.append(header::ORIGIN, expected.parse().unwrap());
        assert!(!same_origin(&headers, expected));
    }

    #[test]
    fn ambiguous_session_is_rejected() {
        let mut response = StatusCode::OK.into_response();
        let token = random().unwrap();
        cookie(&mut response, SESSION, &token, SESSION_SECONDS);
        let set = response.headers()[header::SET_COOKIE].to_str().unwrap();
        assert!(!set.contains("Domain="));
        assert!(set.contains("HttpOnly; SameSite=Lax"));
        assert_eq!(set.contains("; Secure"), origin().starts_with("https:"));
        let mut headers = HeaderMap::new();
        let pair: HeaderValue = set.split(';').next().unwrap().parse().unwrap();
        headers.append(header::COOKIE, pair.clone());
        assert_eq!(cookie_hash(&headers, SESSION), Some(digest(&token)));
        headers.append(header::COOKIE, pair);
        assert_eq!(cookie_hash(&headers, SESSION), None);
    }

    #[test]
    fn profile_cannot_change_identity() {
        assert!(serde_json::from_str::<Rename>(r#"{"id":"default","name":"x"}"#).is_err());
        assert_eq!(label(" Person "), Some("Person"));
        assert_eq!(label("  "), None);
        assert_eq!(label("x\ny"), None);
        assert_eq!(label(&"a".repeat(81)), None);
    }
}
