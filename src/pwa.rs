use crate::{OWNER, bridge::Service, internal, launch, push, rpc::*, rules};
use axum::{
    Json,
    body::Body,
    extract::{Path, State},
    http::{HeaderMap, StatusCode, Uri, header},
    response::{IntoResponse, Response},
};
use futures::StreamExt;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tonic::Status;
use uuid::Uuid;

fn invalid() -> Status {
    Status::invalid_argument("Invalid PWA request")
}
fn denied() -> Status {
    Status::unauthenticated("Session or build changed. Reload the promoted app.")
}
fn secret() -> String {
    format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple())
}
fn hash(s: &str) -> Vec<u8> {
    Sha256::digest(s.as_bytes()).to_vec()
}

pub fn validate(version: &Value) -> Result<(), Status> {
    let Some(p) = version.get("pwa") else {
        return Ok(());
    };
    if p["enabled"] != true {
        return Ok(());
    }
    if !p["name"].as_str().is_some_and(|v| !v.trim().is_empty())
        || p.get("icon").is_some_and(|i| {
            !i.as_str().is_some_and(|s| {
                s.starts_with("assets/")
                    && !s.contains("..")
                    && s.bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"/-._".contains(&c))
            })
        })
    {
        return Err(Status::invalid_argument(
            "Provide a PWA name and an optional icon under assets/",
        ));
    }
    Ok(())
}

pub fn prefix() -> &'static str {
    if std::env::var("PWA_HOST_PREFIX").as_deref() == Ok("install-") {
        "install-"
    } else {
        "install."
    }
}

pub fn asset(path: &str, p: &Value) -> Option<Response> {
    let (mime, body): (&str, Body) = match path {
        "/_pwa/host.js" => (
            "text/javascript",
            include_str!("../shells/bridge/host.mjs").into(),
        ),
        "/_pwa/sdk.js" => (
            "text/javascript",
            include_str!("../shells/bridge/index.mjs").into(),
        ),
        _ if p["enabled"] != true
            && (path.starts_with("/_pwa/") || path == "/manifest.webmanifest") =>
        {
            return Some(StatusCode::NOT_FOUND.into_response());
        }
        "/manifest.webmanifest" => {
            let mut icons = json!([{"src":"/_pwa/192.png","sizes":"192x192","type":"image/png"},{"src":"/_pwa/512.png","sizes":"512x512","type":"image/png"}]);
            if p["icon"].is_string() {
                icons
                    .as_array_mut()?
                    .insert(0, json!({"src":"/_pwa/icon","sizes":"any"}));
            }
            let manifest = json!({"id":"/","start_url":"/","scope":"/","name":p["name"],"short_name":p.get("shortName").unwrap_or(&p["name"]),"display":p["display"].as_str().unwrap_or("standalone"),"theme_color":p["themeColor"].as_str().unwrap_or("#162235"),"background_color":"#162235","icons":icons});
            ("application/manifest+json", manifest.to_string().into())
        }
        "/_pwa/192.png" => (
            "image/png",
            include_bytes!("app-small.png").as_slice().into(),
        ),
        "/_pwa/512.png" => (
            "image/png",
            include_bytes!("app-icon.png").as_slice().into(),
        ),
        "/_pwa/worker.js" => (
            "text/javascript",
            include_str!("../shells/bridge/worker.js").into(),
        ),
        _ if path.starts_with("/_pwa/") => return Some(StatusCode::NOT_FOUND.into_response()),
        _ => return None,
    };
    Some(
        (
            [
                (header::CONTENT_TYPE.as_str(), mime),
                ("service-worker-allowed", "/"),
                ("cache-control", "no-store"),
                ("content-security-policy", "frame-ancestors 'none'"),
                ("x-content-type-options", "nosniff"),
            ],
            body,
        )
            .into_response(),
    )
}

pub async fn handle(
    State(service): State<Service>,
    Path(action): Path<String>,
    uri: Uri,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    match dispatch(service, &action, uri, headers, body).await {
        Ok(r) => r,
        Err(e) => (
            match e.code() {
                tonic::Code::Unauthenticated => StatusCode::UNAUTHORIZED,
                tonic::Code::PermissionDenied => StatusCode::FORBIDDEN,
                _ => StatusCode::BAD_REQUEST,
            },
            Json(json!({"error":e.message()})),
        )
            .into_response(),
    }
}

async fn dispatch(
    service: Service,
    action: &str,
    uri: Uri,
    headers: HeaderMap,
    p: Value,
) -> Result<Response, Status> {
    let db = &service.0.db;
    let host = crate::runtime::authority(&headers, &uri).map_err(|_| denied())?;
    let get = |key: &str| {
        headers
            .get(key)
            .and_then(|v| v.to_str().ok())
            .ok_or_else(denied)
    };
    let origin = get("origin")?;
    let build = Uuid::parse_str(get("x-artifact-build")?).map_err(|_| denied())?;
    if ![format!("http://{host}"), format!("https://{host}")]
        .iter()
        .any(|s| s == origin)
    {
        return Err(denied());
    }
    let mut tx = db.begin().await.map_err(internal)?;
    let (artifact,origin_id,snapshot):(Uuid,Uuid,Value)=sqlx::query_as("SELECT d.id,o.id,d.body->'versions'->(b.version-1)
      FROM documents d
      JOIN origins o ON o.id=d.origin_id JOIN promotions pr ON pr.artifact_id=d.id JOIN builds b ON b.id=pr.active
      WHERE d.owner_id=$1 AND d.kind='artifact' AND replace(o.origin,'://','://'||$2)=$3
      AND b.id=$4 AND b.artifact_id=d.id AND b.status='succeeded'
      FOR SHARE OF pr,d,o")
      .bind(OWNER).bind(if host.starts_with(prefix()) {prefix()} else {""}).bind(origin).bind(build)
      .fetch_optional(&mut *tx).await.map_err(internal)?.ok_or_else(denied)?;
    let enabled = snapshot["pwa"]["enabled"] == true;
    if !enabled && (host.starts_with(prefix()) || !matches!(action, "session" | "call" | "stream"))
    {
        return Err(denied());
    }
    let secure = origin.starts_with("https://")
        || host
            .split(':')
            .next()
            .is_some_and(|h| h == "localhost" || h.ends_with(".localhost"));
    let cookie = if secure {
        "__Host-artifacts="
    } else {
        "artifacts-http="
    };
    let token = get("cookie").ok().and_then(|cookies| {
        cookies
            .split(';')
            .find_map(|s| s.trim().strip_prefix(cookie))
    });
    let installation: Option<Uuid> = sqlx::query_scalar("SELECT id FROM installations
        WHERE owner_id=$1 AND artifact_id=$2 AND origin=$3 AND paired AND expires_at>now() AND secret=$4 FOR UPDATE")
        .bind(OWNER).bind(artifact).bind(origin).bind(token.map(hash)).fetch_optional(&mut *tx).await.map_err(internal)?;
    let bindings = launch::bindings(&snapshot)?;
    if action == "session" {
        let mut response =
            Json(json!({"servers":bindings.iter().map(|b|&b.alias).collect::<Vec<_>>()}))
                .into_response();
        if installation.is_none() {
            let token = secret();
            sqlx::query(
                "INSERT INTO installations(owner_id,artifact_id,origin,secret,paired,expires_at)
                VALUES($1,$2,$3,$4,true,now()+interval '365 days')",
            )
            .bind(OWNER)
            .bind(artifact)
            .bind(origin)
            .bind(hash(&token))
            .execute(&mut *tx)
            .await
            .map_err(internal)?;
            let secure = if secure { "; Secure" } else { "" };
            response.headers_mut().insert(
                header::SET_COOKIE,
                format!(
                    "{cookie}{token}; Path=/; HttpOnly{secure}; SameSite=Strict; Max-Age=31536000"
                )
                .parse()
                .map_err(internal)?,
            );
        }
        tx.commit().await.map_err(internal)?;
        return Ok(response);
    }
    let installation = installation.ok_or_else(denied)?;
    if matches!(action, "call" | "stream") {
        let launch_id:String=sqlx::query_scalar("INSERT INTO launches(owner_id,build_id,origin_id,installation_id) VALUES($1,$2,$3,$4)
        ON CONFLICT(installation_id,build_id) DO UPDATE SET expires_at=excluded.expires_at RETURNING id::text")
            .bind(OWNER).bind(build).bind(origin_id).bind(installation).fetch_one(&mut *tx).await.map_err(internal)?;
        tx.commit().await.map_err(internal)?;
        let alias = p["alias"].as_str().ok_or_else(invalid)?.into();
        let method = p["method"].as_str().ok_or_else(invalid)?;
        let params = serde_json::from_str(p["paramsJson"].as_str().ok_or_else(invalid)?)
            .map_err(|_| invalid())?;
        let target = Some(Target {
            route: Some(target::Route::Binding(LaunchBinding { alias, launch_id })),
        });
        if action == "call" {
            let result = service.invoke(target, method, params).await?;
            return Ok(Json(json!({"resultJson":result.to_string()})).into_response());
        }
        let messages = service.watch_mcp(target, method, params).await?;
        let stream = messages.map(|item| {
            let v = match item {
                Ok((method, json)) => json!({"method":method,"paramsJson":json}),
                Err(e) => json!({"error":e.message()}),
            };
            Ok::<_, std::convert::Infallible>(format!("{v}\n"))
        });
        return Ok((
            [
                (header::CONTENT_TYPE, "application/x-ndjson"),
                (header::CACHE_CONTROL, "no-store"),
            ],
            Body::from_stream(stream),
        )
            .into_response());
    }
    tx.commit().await.map_err(internal)?;
    let value = match action {
        "key" => json!({"key":push::public_key()}),
        "register" => {
            push::register(db, installation, p).await?;
            json!({})
        }
        "disconnect" => {
            sqlx::query("DELETE FROM installations WHERE id=$1")
                .bind(installation)
                .execute(db)
                .await
                .map_err(internal)?;
            json!({})
        }
        _ => rules::manage(db, installation, action, p, &bindings).await?,
    };
    Ok(Json(value).into_response())
}
