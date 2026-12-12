use crate::{bridge::Service, pwa};
use axum::{
    Router,
    body::Body,
    extract::State,
    http::{HeaderMap, StatusCode, Uri, header},
    response::{IntoResponse, Response},
    routing::get,
};
use object_store::path::Path;
use tokio::net::TcpListener;
use uuid::Uuid;

pub async fn serve(service: Service, listener: TcpListener) -> anyhow::Result<()> {
    let app = Router::new()
        .route("/_pwa/{action}", get(bundle).post(pwa::handle))
        .fallback(get(bundle))
        .with_state(service);
    axum::serve(listener, app).await?;
    Ok(())
}

fn internal(error: impl std::fmt::Display) -> StatusCode {
    eprintln!("runtime: {error}");
    StatusCode::INTERNAL_SERVER_ERROR
}

pub fn authority(headers: &HeaderMap, uri: &Uri) -> Result<String, StatusCode> {
    let mut hosts = headers.get_all(header::HOST).iter();
    let authority = uri.authority().map(|a| a.as_str());
    let host = match hosts.next() {
        Some(value) => value.to_str().map_err(|_| StatusCode::BAD_REQUEST)?,
        None => authority.ok_or(StatusCode::BAD_REQUEST)?,
    };
    if hosts.next().is_some() || authority.is_some_and(|a| !host.eq_ignore_ascii_case(a)) {
        return Err(StatusCode::BAD_REQUEST);
    }
    Ok(host.to_ascii_lowercase())
}

async fn bundle(
    State(service): State<Service>,
    uri: Uri,
    headers: HeaderMap,
) -> Result<Response, StatusCode> {
    let host = authority(&headers, &uri)?;
    let runtime = &service.0;
    let install = host.starts_with(pwa::prefix());
    let host = host.strip_prefix(pwa::prefix()).unwrap_or(&host);
    if install && uri.path().starts_with("/builds/") {
        return Err(StatusCode::NOT_FOUND);
    }
    if headers.contains_key("service-worker") && uri.path() != "/_pwa/worker.js" {
        return Err(StatusCode::FORBIDDEN);
    }
    let (preview, relative) = match uri.path().strip_prefix("/builds/") {
        Some(path) => {
            let (id, relative) = path.split_once('/').unwrap_or((path, ""));
            let id = Uuid::parse_str(id).map_err(|_| StatusCode::NOT_FOUND)?;
            (Some(id), relative)
        }
        None => (None, uri.path()),
    };
    let path = Path::from_url_path(relative).map_err(|_| StatusCode::BAD_REQUEST)?;
    let name = path.as_ref();
    if name.contains(['\\', '%']) {
        return Err(StatusCode::BAD_REQUEST);
    }

    let (prefix, build, settings): (String, Uuid, Option<serde_json::Value>) = sqlx::query_as(
        "SELECT b.output,b.id,d.body->'versions'->(b.version-1) FROM origins o
         JOIN documents d ON d.origin_id = o.id
         LEFT JOIN promotions p ON p.artifact_id = d.id
         JOIN builds b ON b.artifact_id = d.id AND b.id = COALESCE($3::uuid, p.active)
         WHERE d.owner_id = $1 AND d.kind = 'artifact'
           AND o.origin IN ('http://' || $2::text, 'https://' || $2::text)
           AND b.status = 'succeeded' AND b.output IS NOT NULL",
    )
    .bind(crate::OWNER)
    .bind(host)
    .bind(preview)
    .fetch_optional(&runtime.db)
    .await
    .map_err(internal)?
    .ok_or(StatusCode::NOT_FOUND)?;
    let hosted = preview.is_none();
    let mut enabled = false;
    if hosted {
        let version = settings.ok_or(StatusCode::NOT_FOUND)?;
        let settings = &version["pwa"];
        enabled = settings["enabled"] == true;
        if install && !enabled {
            return Err(StatusCode::NOT_FOUND);
        }
        if enabled && uri.path() == "/_pwa/icon" {
            let file = version["files"]
                .as_array()
                .and_then(|files| files.iter().find(|f| f["path"] == settings["icon"]))
                .ok_or(StatusCode::NOT_FOUND)?;
            let hash = file["data"]["sha256"]
                .as_str()
                .ok_or(StatusCode::NOT_FOUND)?;
            let mime = match settings["icon"].as_str().and_then(|s| s.rsplit('.').next()) {
                Some("png") => "image/png",
                Some("svg") => "image/svg+xml",
                Some("webp") => "image/webp",
                _ => return Err(StatusCode::NOT_FOUND),
            };
            let blob = runtime
                .blobs
                .get(&format!("{}/{hash}", crate::OWNER).into())
                .await
                .map_err(internal)?;
            return Ok((
                [
                    (header::CONTENT_TYPE, mime),
                    (
                        header::CONTENT_SECURITY_POLICY,
                        "sandbox; default-src 'none'",
                    ),
                    (header::CACHE_CONTROL, "no-cache"),
                ],
                Body::from_stream(blob.into_stream()),
            )
                .into_response());
        }
        if let Some(response) = pwa::asset(uri.path(), settings) {
            return Ok(response);
        }
        if !name.starts_with("assets/") {
            let pin = url::form_urlencoded::parse(uri.query().unwrap_or_default().as_bytes())
                .find(|(k, _)| k == "__build");
            if let Some((_, pin)) = pin {
                if pin != build.to_string() {
                    return Err(StatusCode::CONFLICT);
                }
            } else {
                let manifest = if enabled {
                    r#"<link rel="manifest" href="/manifest.webmanifest">"#
                } else {
                    ""
                };
                let html = format!(
                    r#"<!doctype html><html><head><title>Artifacts</title><meta name="viewport" content="width=device-width,initial-scale=1">{manifest}
                <style>body{{background:#162235;color:white;font:16px system-ui}}iframe{{position:fixed;inset:0;width:100%;height:100%;border:0}}</style>
                <script>window.__artifactsPwa=true;window.__installable={enabled};window.__artifactBuild='{build}'</script><script type="module" src="/_pwa/host.js"></script></head>
                <body><iframe title="Application" sandbox="allow-scripts allow-forms allow-popups allow-popups-to-escape-sandbox"></iframe></body></html>"#
                );
                return Ok(([(header::CACHE_CONTROL,"no-store"),(header::CONTENT_SECURITY_POLICY,"frame-ancestors 'none'; base-uri 'none'; worker-src 'self'; frame-src 'self'")],axum::response::Html(html)).into_response());
            }
        }
    }

    let mut file = if name.is_empty() { "index.html" } else { name };
    let asset = name.starts_with("assets/");
    let object = loop {
        let key = Path::parse(format!("{prefix}/{file}")).map_err(internal)?;
        match runtime.blobs.get(&key).await {
            Ok(object) => break object,
            Err(object_store::Error::NotFound { .. }) => {
                let navigation = headers
                    .get(header::ACCEPT)
                    .and_then(|value| value.to_str().ok())
                    .is_some_and(|accept| accept.contains("text/html"));
                if file == "index.html" || asset || (path.extension().is_some() && !navigation) {
                    return Err(StatusCode::NOT_FOUND);
                }
                file = "index.html";
            }
            Err(error) => return Err(internal(error)),
        }
    };

    let mime = mime_guess::from_path(file).first_or_octet_stream();
    let cache = if !hosted && mime.essence_str() != "text/html" {
        "public, max-age=31536000, immutable"
    } else {
        "no-cache"
    };
    let body = if file == "index.html" {
        // Vite emits relative asset URLs; anchor them at the bundle root on SPA routes.
        let bytes = object.bytes().await.map_err(internal)?;
        let html = std::str::from_utf8(&bytes).map_err(internal)?;
        let root = preview.map_or_else(|| "/".to_owned(), |id| format!("/builds/{id}/"));
        let html = if hosted {
            html.replacen("<head>",&format!("<head><script>window.__artifactsPwa={enabled};window.__artifactBuild='{build}'</script>"),1)
        } else {
            html.replace("./assets/", &format!("/builds/{build}/assets/"))
        };
        Body::from(html.replacen("<head>", &format!("<head><base href=\"{root}\">"), 1))
    } else {
        Body::from_stream(object.into_stream())
    };
    let mut response = (
        [
            (header::CONTENT_TYPE, mime.essence_str()),
            (header::CACHE_CONTROL, cache),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        ],
        body,
    )
        .into_response();
    // A historical build must never inherit the promoted host's browser session.
    response.headers_mut().insert(
        header::ACCESS_CONTROL_ALLOW_ORIGIN,
        axum::http::HeaderValue::from_static("*"),
    );
    response.headers_mut().insert(
        header::CONTENT_SECURITY_POLICY,
        axum::http::HeaderValue::from_static(if hosted {
            "sandbox allow-scripts allow-forms allow-popups allow-popups-to-escape-sandbox; frame-ancestors 'self'; worker-src 'none'"
        } else {
            "sandbox allow-scripts allow-forms allow-popups allow-popups-to-escape-sandbox; worker-src 'none'"
        }),
    );
    Ok(response)
}
