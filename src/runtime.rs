use crate::{bridge::Service, handoff, pwa};
use axum::{
    Router,
    body::{Body, Bytes},
    extract::State,
    http::{HeaderMap, StatusCode, Uri, header},
    response::{IntoResponse, Response},
    routing::get,
};
use object_store::path::Path;
use std::{
    collections::HashMap,
    sync::{LazyLock, Mutex, PoisonError},
};
use tokio::net::TcpListener;
use tower_http::{
    CompressionLevel,
    compression::{CompressionLayer, DefaultPredicate, Predicate, predicate::NotForContentType},
};
use uuid::Uuid;

/// For addresses whose content never changes. Everything else is never stored.
pub const PRIVATE_ASSET: &str = "private, max-age=31536000, immutable";

/// Small pages of finished builds, and routes known to have no file. Builds never change.
static PAGES: LazyLock<Mutex<HashMap<Path, Option<Bytes>>>> = LazyLock::new(Mutex::default);

fn remembered(key: &Path) -> Option<Option<Bytes>> {
    PAGES
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(key)
        .cloned()
}

fn remember(key: Path, page: Option<Bytes>) {
    let mut pages = PAGES.lock().unwrap_or_else(PoisonError::into_inner);
    if pages.len() >= 256 {
        pages.clear();
    }
    pages.insert(key, page);
}

/// Text only. Streams must reach the page line by line, and fonts are compressed already.
pub fn compression() -> CompressionLayer<impl Predicate + Send + Sync + 'static> {
    CompressionLayer::new()
        .quality(CompressionLevel::Fastest)
        .compress_when(
            DefaultPredicate::new()
                .and(NotForContentType::const_new("application/x-ndjson"))
                .and(NotForContentType::const_new("font/")),
        )
}

/// Let the page around the app hand over its files. Code split over several files loads as usual.
fn handed_over(html: &str) -> Option<String> {
    const SCRIPT: &str = r#"<script type="module" crossorigin src=""#;
    const STYLE: &str = r#"<link rel="stylesheet" crossorigin href=""#;
    if html.matches(r#"type="module""#).count() != 1 || html.contains("modulepreload") {
        return None;
    }
    let (before, rest) = html.split_once(SCRIPT)?;
    let (script, after) = rest.split_once(r#""></script>"#)?;
    let mut page = String::new();
    let mut styles = vec![];
    let mut head = before.to_owned() + "\0" + after;
    while let Some((start, rest)) = head.split_once(STYLE) {
        let (style, end) = rest.split_once(r#"">"#)?;
        styles.push(style.to_owned());
        page.push_str(start);
        head = end.to_owned();
    }
    page.push_str(&head);
    if !std::iter::once(script)
        .chain(styles.iter().map(String::as_str))
        .all(|file| {
            file.starts_with("./assets/")
                && file
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"/-._".contains(&c))
        })
    {
        return None;
    }
    let files = serde_json::json!({"script":script,"styles":styles});
    let load = include_str!("../shells/bridge/load.js");
    Some(page.replace(
        '\0',
        &format!("<script data-files='{files}'>{load}</script>"),
    ))
}

pub async fn serve(service: Service, listener: TcpListener) -> anyhow::Result<()> {
    let app = Router::new()
        .route("/_pwa/{action}", get(bundle).post(pwa::handle))
        .fallback(get(bundle))
        .layer(axum::middleware::map_response(
            |mut response: Response| async move {
                if !response
                    .headers()
                    .get(header::CACHE_CONTROL)
                    .is_some_and(|v| v == PRIVATE_ASSET)
                {
                    response
                        .headers_mut()
                        .insert(header::CACHE_CONTROL, "private, no-store".parse().unwrap());
                }
                response
                    .headers_mut()
                    .entry(header::REFERRER_POLICY)
                    .or_insert("origin".parse().unwrap());
                response
            },
        ))
        .layer(compression())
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

const ACCOUNT_STYLE: &str = include_str!("launch.css");

fn account_notice(message: &str, href: &str, label: &str) -> String {
    let target = if href.starts_with("/_pwa/") {
        ""
    } else {
        r#" target="_blank" rel="noopener""#
    };
    format!(
        r#"<aside id="account" aria-label="Account"><span role="status">{message}</span><a href="{href}"{target}>{label}</a><button aria-label="Dismiss reminder" type="button">×</button></aside>"#
    )
}

async fn bundle(
    State(service): State<Service>,
    uri: Uri,
    headers: HeaderMap,
) -> Result<Response, StatusCode> {
    let host = authority(&headers, &uri)?;
    let runtime = &service.0;
    let query = |key: &str| {
        url::form_urlencoded::parse(uri.query().unwrap_or_default().as_bytes())
            .find(|(k, _)| k == key)
            .map(|(_, value)| value.into_owned())
    };
    if uri.path() == "/_pwa/finish" {
        return handoff::finish(
            &runtime.db,
            &headers,
            &host,
            &query("code").ok_or(StatusCode::BAD_REQUEST)?,
        )
        .await;
    }
    if headers.contains_key("service-worker") && uri.path() != "/_pwa/worker.js" {
        return Err(StatusCode::FORBIDDEN);
    }
    if let Some(script) = pwa::script(uri.path()) {
        return Ok(script);
    }
    let (preview, relative) = match uri.path().strip_prefix("/builds/") {
        Some(path) => {
            let (id, relative) = path.split_once('/').unwrap_or((path, ""));
            let id = Uuid::parse_str(id).map_err(|_| StatusCode::NOT_FOUND)?;
            (Some(id), relative)
        }
        None => (None, uri.path()),
    };
    let (asset_key, relative) = if let Some(rest) = relative.strip_prefix("_frame/") {
        let (key, file) = rest.split_once('/').ok_or(StatusCode::BAD_REQUEST)?;
        if !file.starts_with("assets/") {
            return Err(StatusCode::NOT_FOUND);
        }
        (Some(key), file)
    } else {
        (None, relative)
    };
    let path = Path::from_url_path(relative).map_err(|_| StatusCode::BAD_REQUEST)?;
    let name = path.as_ref();
    if name.contains(['\\', '%']) {
        return Err(StatusCode::BAD_REQUEST);
    }

    let (prefix, build, settings, artifact, number,origin,origin_id): (
        String,
        Uuid,
        Option<serde_json::Value>,
        Uuid,
        i32,
        String,
        Uuid,
    ) = sqlx::query_as(
        "SELECT b.output,b.id,d.body->'versions'->(b.version-1),d.id,b.version,o.origin,o.id FROM origins o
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
    let version = settings.ok_or(StatusCode::NOT_FOUND)?;
    let db = &runtime.db;
    let navigation = headers
        .get(header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|s| s.contains("text/html"))
        && headers
            .get("sec-fetch-dest")
            .is_none_or(|v| v == "document");
    if uri.path() == "/_pwa/sign-in" {
        if !navigation {
            return Err(StatusCode::FORBIDDEN);
        }
        return handoff::begin(db, &origin, build, false, &uri).await;
    }
    let supplied = query("__frame");
    let mut frame = asset_key.map(str::to_string).or(supplied);
    let mut device = None;
    let (actor, editing) = if let Some(key) = &frame {
        let (actor, editing) = handoff::frame_actor(db, &origin, build, key).await?;
        if asset_key.is_none() && editing == hosted {
            return Err(StatusCode::FORBIDDEN);
        }
        (actor, editing)
    } else {
        let actor = match handoff::installation(db, &headers, &origin, artifact).await? {
            Some((id, actor)) => {
                device = Some(id);
                actor
            }
            None => "public".to_owned(),
        };
        (actor, !hosted)
    };
    if !handoff::permits(db, &actor, artifact, &version, editing).await {
        if navigation
            && frame.is_none()
            && !name.starts_with("assets/")
            && !name.starts_with("_pwa/")
        {
            return handoff::begin(db, &origin, build, !hosted, &uri).await;
        }
        return Err(StatusCode::FORBIDDEN);
    }
    let public = actor == "public";
    if matches!(uri.path(), "/_pwa/build" | "/_pwa/prefetch")
        && headers
            .get("x-artifact-device")
            .is_some_and(|v| device.is_none_or(|id| v.as_bytes() != id.to_string().as_bytes()))
    {
        return Err(StatusCode::UNAUTHORIZED);
    }
    let look = crate::appearance::Appearance::new(&version);
    let size = match name {
        "_pwa/32.png" => Some(32),
        "_pwa/180.png" => Some(180),
        "_pwa/192.png" | "_pwa/icon" => Some(192),
        "_pwa/512.png" => Some(512),
        _ => None,
    };
    if let Some(size) = size {
        let png = crate::icons::png(runtime, artifact, look.hash, size).await;
        return Ok((
            [
                (header::CONTENT_TYPE, "image/png"),
                (header::CACHE_CONTROL, "no-cache"),
                (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
            ],
            png,
        )
            .into_response());
    }
    let settings = pwa::settings(&version);
    let install = hosted && settings["enabled"] == true;
    let enabled = install && !public && pwa::device_features(&version);
    if hosted {
        if uri.path() == "/_pwa/prefetch" {
            let device = device.ok_or(StatusCode::UNAUTHORIZED)?;
            if !headers.contains_key("x-artifact-device") {
                return Err(StatusCode::FORBIDDEN);
            }
            let launch = pwa::launch(db, device, build, origin_id, &actor)
                .await
                .map_err(internal)?;
            let files = runtime
                .blobs
                .get(&format!("{prefix}/manifest.json").into())
                .await
                .map_err(internal)?
                .bytes()
                .await
                .map_err(internal)?;
            let files: Vec<String> = serde_json::from_slice(&files).map_err(internal)?;
            return Ok((
                [(header::CACHE_CONTROL, "no-store")],
                axum::Json(serde_json::json!({
                    "build":build,"frame":handoff::frame_key(launch),"files":files
                })),
            )
                .into_response());
        }
        if let Some(response) = pwa::asset(uri.path(), &settings, &look, build) {
            return Ok(response);
        }
        if !name.starts_with("assets/") {
            let pin = url::form_urlencoded::parse(uri.query().unwrap_or_default().as_bytes())
                .find(|(k, _)| k == "__build");
            if let Some((_, pin)) = pin {
                if pin != build.to_string() || frame.is_none() {
                    return Err(StatusCode::CONFLICT);
                }
            } else {
                if frame.is_some() {
                    return Err(StatusCode::FORBIDDEN);
                }
                let (device, cookie) = match device {
                    Some(id) => (id, None),
                    None => {
                        let (id, cookie) =
                            handoff::install(db, &actor, artifact, &origin, None).await?;
                        (id, Some(cookie))
                    }
                };
                let launch = pwa::launch(db, device, build, origin_id, &actor)
                    .await
                    .map_err(internal)?;
                let key = handoff::frame_key(launch);
                let account = if public {
                    account_notice("You’re not signed in", "/_pwa/sign-in", "Sign in")
                } else {
                    let lost = handoff::disconnected(&service.1, &actor, &version).await;
                    lost.first().map_or_else(String::new, |(id, title)| {
                        let title = title.replace('&', "&amp;").replace('<', "&lt;");
                        let href = format!("{}/connections/{id}", crate::identity::origin());
                        account_notice(&format!("{title} is disconnected"), &href, "Connect")
                    })
                };
                let manifest = if install {
                    r#"<link rel="manifest" crossorigin="use-credentials" href="/manifest.webmanifest">"#
                } else {
                    ""
                };
                let servers: Vec<String> = if public {
                    crate::access::public_bindings(&version)
                } else {
                    crate::launch::bindings(&version)
                }
                .map_err(internal)?
                .into_iter()
                .map(|b| b.alias)
                .collect();
                let servers = serde_json::json!(servers)
                    .to_string()
                    .replace('<', "\\u003c");
                let scripts = &*pwa::SCRIPTS;
                let start = include_str!("../shells/bridge/start.js");
                let head = look.head("/", build);
                let background = look.background;
                let html = format!(
                    r#"<!doctype html><html><head><meta charset="utf-8">{head}<meta name="viewport" content="width=device-width,initial-scale=1">{manifest}
                <style>body{{background:{background};font:16px system-ui}}iframe{{position:fixed;inset:0;width:100%;height:100%;border:0}}
                {ACCOUNT_STYLE}</style>
                <script>window.__artifactsPwa=true;window.__installable={install};window.__deviceFeatures={enabled};window.__artifactBuild='{build}';window.__artifactDevice='{device}';window.__artifactFrame='{key}';window.__artifactServers={servers}</script>
                <link rel="modulepreload" href="{scripts}sdk.js"><link rel="modulepreload" href="{scripts}save.js"><link rel="modulepreload" href="{scripts}follow.js"><script type="module" src="{scripts}host.js"></script></head>
                <body><iframe title="Application" sandbox="allow-scripts allow-forms allow-popups allow-popups-to-escape-sandbox"></iframe><script>{start}</script>{account}</body></html>"#
                );
                let mut response=([(header::CACHE_CONTROL,"no-store"),(header::CONTENT_SECURITY_POLICY,"frame-ancestors 'none'; base-uri 'none'; worker-src 'self'; frame-src 'self'")],axum::response::Html(html)).into_response();
                if let Some(value) = cookie {
                    response.headers_mut().insert(header::SET_COOKIE, value);
                }
                return Ok(response);
            }
        }
    }

    let etag = format!("\"{build}\"");
    let unchanged = asset_key.is_some()
        && headers
            .get(header::IF_NONE_MATCH)
            .is_some_and(|v| v.as_bytes() == etag.as_bytes());
    let mut file = if name.is_empty() { "index.html" } else { name };
    let asset = name.starts_with("assets/");
    let mut page = Bytes::new();
    let object = loop {
        if unchanged {
            break None;
        }
        let key = Path::parse(format!("{prefix}/{file}")).map_err(internal)?;
        let found = match remembered(&key) {
            Some(Some(bytes)) => {
                page = bytes;
                break None;
            }
            Some(None) => None,
            None => match runtime.blobs.get(&key).await {
                Ok(object) if file == "index.html" => {
                    page = object.bytes().await.map_err(internal)?;
                    remember(key, Some(page.clone()));
                    break None;
                }
                Ok(object) => Some(object),
                Err(object_store::Error::NotFound { .. }) => {
                    remember(key, None);
                    None
                }
                Err(error) => return Err(internal(error)),
            },
        };
        match found {
            Some(object) => break Some(object),
            None => {
                let navigation = headers
                    .get(header::ACCEPT)
                    .and_then(|value| value.to_str().ok())
                    .is_some_and(|accept| accept.contains("text/html"));
                if file == "index.html" || asset || (path.extension().is_some() && !navigation) {
                    return Err(StatusCode::NOT_FOUND);
                }
                file = "index.html";
            }
        }
    };

    let mime = mime_guess::from_path(file).first_or_octet_stream();
    let body = if file == "index.html" {
        if frame.is_none() {
            let id:Uuid=sqlx::query_scalar("INSERT INTO launches(owner_id,build_id,origin_id,actor,browser_session)
                SELECT $1,$2,$3,$4,foreground_session FROM installations
                WHERE id=$5 AND actor=$4 AND paired AND foreground_session IS NOT NULL RETURNING id")
                .bind(crate::OWNER).bind(build).bind(origin_id).bind(&actor).bind(device)
                .fetch_optional(db).await.map_err(internal)?.ok_or(StatusCode::FORBIDDEN)?;
            frame = Some(handoff::frame_key(id));
        }
        let key = frame.as_deref().ok_or(StatusCode::FORBIDDEN)?;
        // Vite emits relative asset URLs; anchor them at the bundle root on SPA routes.
        let html = std::str::from_utf8(&page).map_err(internal)?;
        // Only the promoted page answers a request for files.
        let handed = hosted.then(|| handed_over(html)).flatten();
        let html = handed.as_deref().unwrap_or(html);
        let root = preview.map_or_else(|| "/".to_owned(), |id| format!("/builds/{id}/"));
        let html = html.replace(
            "./assets/",
            &format!("/builds/{build}/_frame/{key}/assets/"),
        );
        let head = look.head(&root, build);
        let background = look.background;
        let context = serde_json::json!({
            "artifactId":artifact.to_string(),"version":number,"title":version["title"],
            "imports":version["imports"]
        })
        .to_string()
        .replace('<', "\\u003c");
        let metadata = format!(
            r#"{head}<style>:where(html){{background:{background}}}</style>
            <script type="application/json" id="artifact-context">{context}</script>
            <script>window.__artifactsPwa={enabled};window.__artifactBuild='{build}'</script>
            <script>{}</script><script>{}</script>"#,
            include_str!("../shells/bridge/title.js"),
            include_str!("../shells/bridge/activity.js")
        );
        let html = html
            .replace("<title>Svelte v0</title>", "")
            .replace("<title>Solid v0</title>", "");
        Body::from(html.replacen(
            "<head>",
            &format!("<head><meta charset=\"utf-8\"><base href=\"{root}\">{metadata}"),
            1,
        ))
    } else {
        object.map_or_else(Body::empty, |object| {
            Body::from_stream(object.into_stream())
        })
    };
    let mut response = (
        [
            (header::CONTENT_TYPE, mime.essence_str()),
            (header::CACHE_CONTROL, "private, no-store"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        ],
        body,
    )
        .into_response();
    // A historical build must never inherit the promoted host's browser session.
    if asset_key.is_some() {
        if unchanged {
            response = StatusCode::NOT_MODIFIED.into_response();
        }
        response
            .headers_mut()
            .insert(header::ETAG, etag.parse().map_err(internal)?);
        response.headers_mut().insert(
            header::CACHE_CONTROL,
            axum::http::HeaderValue::from_static(PRIVATE_ASSET),
        );
        response.headers_mut().insert(
            header::ACCESS_CONTROL_ALLOW_ORIGIN,
            axum::http::HeaderValue::from_static("*"),
        );
    }
    response.headers_mut().insert(
        header::CONTENT_SECURITY_POLICY,
        format!("sandbox allow-scripts allow-forms allow-popups allow-popups-to-escape-sandbox; frame-ancestors {}; worker-src 'none'",
            if hosted {"'self'".to_owned()} else {crate::identity::origin()}).parse().map_err(internal)?,
    );
    Ok(response)
}

#[cfg(test)]
mod tests {
    use super::handed_over;

    const SCRIPT: &str = r#"<script type="module" crossorigin src="./assets/a-1.js"></script>"#;
    const STYLE: &str = r#"<link rel="stylesheet" crossorigin href="./assets/b_2.css">"#;

    #[test]
    fn a_page_asks_its_parent_for_one_script_and_its_styles() {
        let page = handed_over(&format!("<head>{SCRIPT}{STYLE}</head><body></body>")).unwrap();
        assert!(page.contains(
            r#"data-files='{"script":"./assets/a-1.js","styles":["./assets/b_2.css"]}'"#
        ));
        assert!(!page.contains(SCRIPT) && !page.contains(STYLE) && !page.contains('\0'));
        assert!(page.ends_with("</head><body></body>"));
    }

    #[test]
    fn other_pages_load_as_they_were_built() {
        for page in [
            "<head></head>".to_owned(),
            format!("{SCRIPT}{SCRIPT}"),
            format!(r#"{SCRIPT}<link rel="modulepreload" href="./assets/c.js">"#),
            SCRIPT.replace("./assets/a-1.js", "https://other.test/a.js"),
            SCRIPT.replace("a-1.js", "a'1.js"),
        ] {
            assert!(handed_over(&page).is_none(), "{page}");
        }
    }
}
