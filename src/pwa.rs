use crate::{
    OWNER, access, bridge::Service, handoff, internal, launch, push, rpc::*, rules, sessions,
};
use axum::{
    Json,
    body::Body,
    extract::{Path, State},
    http::{HeaderMap, StatusCode, Uri, header},
    response::{IntoResponse, Response},
};
use futures::StreamExt;
use serde_json::{Value, json};
use tonic::Status;
use uuid::Uuid;

fn invalid() -> Status {
    Status::invalid_argument("Invalid PWA request")
}
fn denied() -> Status {
    Status::unauthenticated("Session or build changed. Reload the promoted app.")
}

pub fn device_features(version: &Value) -> bool {
    let p = &version["pwa"];
    version["shellId"] != "mcp-v1" && p["enabled"] != false && p["notifications"] != false
}

pub fn settings(version: &Value) -> std::borrow::Cow<'_, Value> {
    use std::borrow::Cow;
    if version["shellId"] == "mcp-v1" {
        return Cow::Owned(json!({"enabled":false}));
    }
    if !version["pwa"].is_null() {
        return Cow::Borrowed(&version["pwa"]);
    }
    let title = version["title"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("Artifacts");
    Cow::Owned(json!({"enabled":true,"name":title,"display":"standalone"}))
}

#[test]
fn installation_and_notifications_default_on_and_keep_saved_settings() {
    let snapshot = json!({"title":"Ink & Paper","shellId":"svelte-v0"});
    let settings = settings(&snapshot);
    assert_eq!(settings["name"], "Ink & Paper");
    assert_eq!(settings["enabled"], true);
    assert!(snapshot["pwa"].is_null());
    assert!(device_features(&snapshot));
    assert!(!device_features(&json!({"pwa":{"enabled":false}})));
    assert!(!device_features(&json!({"shellId":"mcp-v1"})));
    assert!(!device_features(
        &json!({"pwa":{"enabled":true,"notifications":false}})
    ));
    assert!(device_features(&json!({"pwa":{"enabled":true}})));
    assert!(device_features(
        &json!({"pwa":{"enabled":true,"notifications":true}})
    ));
    for saved in [
        json!({"enabled":false}),
        json!({"enabled":true,"name":"Custom","display":"fullscreen"}),
    ] {
        assert_eq!(*self::settings(&json!({"pwa":saved})), saved);
    }
    assert_eq!(
        self::settings(&json!({"shellId":"mcp-v1"}))["enabled"],
        false
    );
}

#[tokio::test]
async fn default_manifest_and_worker_use_the_promoted_app() {
    let snapshot = json!({"title":"Ink & Paper","shellId":"solid-v0"});
    let look = crate::appearance::Appearance::new(&snapshot);
    let build = Uuid::new_v4();
    let response = |path| asset(path, &settings(&snapshot), &look, build).unwrap();
    let bytes = axum::body::to_bytes(response("/manifest.webmanifest").into_body(), 4096)
        .await
        .unwrap();
    let manifest: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(manifest["name"], "Ink & Paper");
    assert_eq!(manifest["display"], "standalone");
    for (index, size) in [192, 512].into_iter().enumerate() {
        assert_eq!(
            manifest["icons"][index]["src"],
            format!("/_pwa/{size}.png?v={build}")
        );
    }
    assert_eq!(response("/_pwa/worker.js").status(), StatusCode::OK);
    let malformed = json!({"pwa":{"enabled":true,"name":"App","notifications":null}});
    assert!(validate(&malformed).is_err());
}

pub fn validate(version: &Value) -> Result<(), Status> {
    let Some(p) = version.get("pwa") else {
        return Ok(());
    };
    if p.get("notifications")
        .is_some_and(|value| !value.is_boolean())
    {
        return Err(Status::invalid_argument(
            "Expected a boolean for PWA notifications",
        ));
    }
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

const HOST: [(&str, &str); 4] = [
    ("host.js", include_str!("../shells/bridge/host.mjs")),
    ("sdk.js", include_str!("../shells/bridge/index.mjs")),
    ("save.js", include_str!("../shells/bridge/save.mjs")),
    ("follow.js", include_str!("../shells/bridge/follow.mjs")),
];

/// Where the host page's scripts live. The address changes with their content, so browsers can keep them.
pub static SCRIPTS: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
    use sha2::{Digest, Sha256};
    let mut hash = Sha256::new();
    for (name, source) in HOST {
        hash.update(name);
        hash.update(source);
    }
    format!("/_pwa/{:x}/", hash.finalize())
});

pub fn script(path: &str) -> Option<Response> {
    let name = path.strip_prefix(SCRIPTS.as_str())?;
    let (_, source) = HOST.iter().find(|(n, _)| *n == name)?;
    Some(
        (
            [
                (header::CONTENT_TYPE, "text/javascript"),
                (header::CACHE_CONTROL, crate::runtime::PRIVATE_ASSET),
                (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
            ],
            *source,
        )
            .into_response(),
    )
}

pub fn asset(
    path: &str,
    p: &Value,
    look: &crate::appearance::Appearance,
    build: Uuid,
) -> Option<Response> {
    let host = path
        .strip_prefix("/_pwa/")
        .and_then(|name| HOST.iter().find(|(n, _)| *n == name));
    let (mime, body): (&str, Body) = match path {
        _ if let Some((_, source)) = host => ("text/javascript", (*source).into()),
        "/_pwa/build" => ("text/plain", build.to_string().into()),
        _ if p["enabled"] != true
            && (path.starts_with("/_pwa/") || path == "/manifest.webmanifest") =>
        {
            return Some(StatusCode::NOT_FOUND.into_response());
        }
        "/manifest.webmanifest" => {
            let icons = [192, 512].map(|size| {
                json!({
                    "src": format!("/_pwa/{size}.png?v={build}"),
                    "sizes": format!("{size}x{size}"), "type":"image/png"
                })
            });
            let manifest = json!({"id":"/","start_url":"/","scope":"/","name":p["name"],"short_name":p.get("shortName").unwrap_or(&p["name"]),"display":p["display"].as_str().unwrap_or("standalone"),"theme_color":look.theme,"background_color":look.background,"icons":icons});
            ("application/manifest+json", manifest.to_string().into())
        }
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

pub(crate) async fn launch(
    db: &sqlx::PgPool,
    installation: Uuid,
    build: Uuid,
    origin_id: Uuid,
    actor: &str,
) -> Result<Uuid, Status> {
    // Every call from an open page comes through here, so write only when the launch needs more time.
    let current: Option<Uuid> = sqlx::query_scalar(
        "SELECT l.id FROM launches l JOIN installations i ON i.id=l.installation_id
         JOIN promotions p ON p.artifact_id=i.artifact_id
         WHERE l.installation_id=$3 AND l.build_id=$1 AND l.origin_id=$2 AND l.actor=$4
           AND l.expires_at>now()+interval '7 hours' AND p.active=$1
           AND i.actor=$4 AND i.paired AND i.expires_at>now()",
    )
    .bind(build)
    .bind(origin_id)
    .bind(installation)
    .bind(actor)
    .fetch_optional(db)
    .await
    .map_err(internal)?;
    if let Some(id) = current {
        return Ok(id);
    }
    sqlx::query_scalar("INSERT INTO launches(owner_id,build_id,origin_id,installation_id,actor)
        SELECT $1,$2,$3,i.id,i.actor FROM installations i JOIN promotions p ON p.artifact_id=i.artifact_id
        WHERE p.active=$2 AND i.id=$4 AND i.actor=$5 AND i.paired AND i.expires_at>now()
        ON CONFLICT(installation_id,build_id) DO UPDATE SET expires_at=excluded.expires_at
        WHERE launches.actor=excluded.actor AND launches.origin_id=excluded.origin_id RETURNING id")
        .bind(OWNER).bind(build).bind(origin_id).bind(installation).bind(actor)
        .fetch_optional(db).await.map_err(internal)?.ok_or_else(denied)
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
    if ![format!("http://{host}"), format!("https://{host}")]
        .iter()
        .any(|s| s == origin)
    {
        return Err(denied());
    }
    if action == "delivery" {
        let id = serde_json::from_value::<Uuid>(p["delivery"].clone()).map_err(|_| denied())?;
        let endpoint = p["endpoint"].as_str().ok_or_else(denied)?;
        let content = push::claim(db, &headers, origin, id, endpoint)
            .await
            .map_err(internal)?
            .ok_or_else(denied)?;
        return Ok(([(header::CACHE_CONTROL, "no-store")], Json(content)).into_response());
    }
    let (build, device) = get("x-artifact-build")?
        .split_once('.')
        .ok_or_else(denied)?;
    let build = Uuid::parse_str(build).map_err(|_| denied())?;
    let device = Uuid::parse_str(device).map_err(|_| denied())?;
    let (artifact,origin_id,snapshot,version):(Uuid,Uuid,Value,i32)=sqlx::query_as("SELECT d.id,o.id,d.body->'versions'->(b.version-1),b.version
      FROM documents d
      JOIN origins o ON o.id=d.origin_id JOIN promotions pr ON pr.artifact_id=d.id JOIN builds b ON b.id=pr.active
      WHERE d.owner_id=$1 AND d.kind='artifact' AND o.origin=$2
       AND b.id=$3 AND b.artifact_id=d.id AND b.status='succeeded'")
      .bind(OWNER).bind(origin).bind(build)
       .fetch_optional(db).await.map_err(internal)?.ok_or_else(denied)?;
    let (installation, actor) = handoff::installation(db, &headers, origin, artifact)
        .await
        .map_err(|_| denied())?
        .ok_or_else(denied)?;
    if device != installation || !handoff::permits(db, &actor, artifact, &snapshot, false).await {
        return Err(denied());
    }
    access::as_actor(actor.clone(), async {
        let public = actor == "public";
        let enabled = !public && device_features(&snapshot);
        if !enabled && !matches!(
                action,
                "session" | "call" | "stream" | "follow" | "page" | "send"
            ) {
            return Err(denied());
        }
        let bindings = if public {
            access::public_bindings(&snapshot)?
        } else {
            launch::bindings(&snapshot)?
        };
        if action == "session" {
            let response =
                Json(json!({"servers":bindings.iter().map(|b|&b.alias).collect::<Vec<_>>()}))
                    .into_response();
            return Ok(response);
        }
        if matches!(action, "call" | "stream") {
            let launch_id = launch(db, installation, build, origin_id, &actor)
                .await?
                .to_string();
            if !bindings.iter().any(|b| p["alias"] == b.alias) {
                return Err(denied());
            }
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
            let mut messages = service.watch_mcp(target, method, params).await?;
            let current = actor.clone();
            let db = db.clone();
            let source=origin.to_owned();
            let request=headers.clone();
            let stream = async_stream::stream! {
              while let Some(item)=access::as_actor(current.clone(),messages.next()).await {
                if !matches!(handoff::installation(&db,&request,&source,artifact).await,Ok(Some((id,ref actor))) if id==device && actor==&current)
                   || !handoff::permits(&db,&current,artifact,&snapshot,false).await { break }
                let v = match item {
                    Ok((method, json)) => json!({"method":method,"paramsJson":json}),
                    Err(e) => json!({"error":e.message()}),
                };
                yield Ok::<_, std::convert::Infallible>(format!("{v}\n"));
              }
            };
            return Ok((
                [
                    (header::CONTENT_TYPE, "application/x-ndjson"),
                    (header::CACHE_CONTROL, "no-store"),
                ],
                Body::from_stream(stream),
            )
                .into_response());
        }
        if public && matches!(action, "follow" | "page" | "send") {
            return Err(denied());
        }
        if action == "follow" {
            let mut lines = Box::pin(sessions::page(&service.0, installation, artifact, &p).await?);
            let (db, source, request) = (db.clone(), origin.to_owned(), headers.clone());
            let stream = async_stream::stream! {
                while let Some(item) = lines.next().await {
                    if !matches!(handoff::installation(&db,&request,&source,artifact).await,Ok(Some((id,ref now))) if id==device && *now==actor)
                        || !handoff::permits(&db,&actor,artifact,&snapshot,false).await { break }
                    let ended = item.is_err();
                    let v = item.unwrap_or_else(|e| json!({"error":e.message()}));
                    yield Ok::<_, std::convert::Infallible>(format!("{v}\n"));
                    if ended { break }
                }
            };
            return Ok((
                [
                    (header::CONTENT_TYPE, "application/x-ndjson"),
                    (header::CACHE_CONTROL, "no-store"),
                ],
                Body::from_stream(stream),
            )
                .into_response());
        }
        let value = match action {
            "page" => sessions::moved(db, installation, &p).await?,
            "send" => sessions::send(db, artifact, version, &p).await?,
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
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_scripts_are_kept_under_their_own_version_only() {
        for (name, _) in HOST {
            let response = script(&format!("{}{name}", *SCRIPTS)).unwrap();
            assert_eq!(
                response.headers()[header::CACHE_CONTROL],
                crate::runtime::PRIVATE_ASSET
            );
            assert!(script(&format!("/_pwa/{name}")).is_none());
            assert!(script(&format!("/_pwa/{}/{name}", "0".repeat(64))).is_none());
        }
        assert!(script(&format!("{}../secret", *SCRIPTS)).is_none());
    }
}
