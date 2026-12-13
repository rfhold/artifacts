use crate::{bridge::Service, consent, pwa};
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

const PRIVATE_ASSET: &str = "private, no-cache, must-revalidate";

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

const ACCOUNT_STYLE: &str = r#"
#account{position:fixed;bottom:calc(14px + env(safe-area-inset-bottom));right:12px;max-width:calc(100vw - 44px);background:#162235;color:white;display:flex;align-items:center;gap:10px;border-radius:14px;padding:6px 4px 6px 16px;box-shadow:0 4px 24px #0004;font-size:14px}
#account a{position:static;white-space:nowrap;font-weight:600;text-decoration:none;padding:10px 14px;background:white;color:#162235;border-radius:8px}
#account button{background:none;color:inherit;font-size:22px;cursor:pointer;border:0;width:40px;height:44px}
#account.compact{padding:0}#account.compact :is(span,button){display:none}#account.compact a{border:1px solid #aaa}
#account[hidden],body:has(#update:not([hidden])) #account{display:none}
"#;

fn account_status(message: &str, guest: bool) -> String {
    let (path, label) = if guest {
        ("sign-in", "Sign in")
    } else {
        ("review", "Review access")
    };
    let hidden = if message.is_empty() { "hidden" } else { "" };
    format!(
        r#"<aside id="account" {hidden} aria-label="Account"><span role="status">{message}</span><a href="/_pwa/{path}">{label}</a><button aria-label="Dismiss reminder" type="button">×</button></aside>"#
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
        return consent::finish(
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
    if matches!(uri.path(), "/_pwa/sign-in" | "/_pwa/review") {
        if !navigation {
            return Err(StatusCode::FORBIDDEN);
        }
        let expected = if uri.path() == "/_pwa/review" {
            Some(consent::review_actor(db, &headers, &origin, artifact).await?)
        } else {
            None
        };
        return consent::begin(db, &origin, build, false, &uri, expected.as_deref()).await;
    }
    let supplied = query("__frame");
    let mut frame = asset_key.map(str::to_string).or(supplied);
    let mut device = None;
    let (actor, editing) = if let Some(key) = &frame {
        let (actor, editing) = consent::frame_actor(db, &origin, build, key).await?;
        if asset_key.is_none() && editing == hosted {
            return Err(StatusCode::FORBIDDEN);
        }
        (actor, editing)
    } else {
        let actor = match consent::installation(db, &headers, &origin, artifact).await? {
            Some((id, actor)) => {
                device = Some(id);
                actor
            }
            None => "public".to_owned(),
        };
        (actor, !hosted)
    };
    let checking = matches!(uri.path(), "/_pwa/build" | "/_pwa/prefetch")
        && headers.contains_key("x-artifact-device");
    let signed_in = frame.is_none() && actor != "public";
    if !consent::permits(db, &actor, artifact, &version, editing).await
        || ((navigation || checking)
            && signed_in
            && !consent::missing_connections(&service.1, &actor, &version)
                .await?
                .is_empty())
    {
        if hosted
            && signed_in
            && (checking || navigation)
            && crate::access::as_actor(
                actor.clone(),
                crate::access::allowed(db, "artifact", artifact, "view"),
            )
            .await
            .is_ok()
        {
            if checking
                && device.is_some_and(|id| {
                    headers["x-artifact-device"].as_bytes() == id.to_string().as_bytes()
                })
            {
                return Err(StatusCode::PRECONDITION_REQUIRED);
            }
            if navigation && !name.starts_with("assets/") && !name.starts_with("_pwa/") {
                let account = account_status("Access needs review", false);
                return Ok(([(header::CACHE_CONTROL,"no-store"),(header::CONTENT_SECURITY_POLICY,"default-src 'none'; frame-ancestors 'none'; base-uri 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'")],
                    axum::response::Html(format!(r#"<!doctype html><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
                    <title>Review access</title><style>html{{color-scheme:dark;color:#e5edf4;background:#101820}}body{{font:16px system-ui;margin:10vh auto;max-width:32rem;padding:1rem}}{ACCOUNT_STYLE}#account a{{background:#6dddd0;color:#082b28}}</style>
                    <h1>Review access</h1><p>Check the requested permissions and connected accounts before opening this app.</p>{account}
                    <script>const a=document.querySelector('#account a');a.search=new URLSearchParams({{next:location.pathname+location.search+location.hash}});document.querySelector('button').onclick=()=>a.parentElement.classList.add('compact')</script>"#))).into_response());
            }
        }
        if navigation
            && frame.is_none()
            && !name.starts_with("assets/")
            && !name.starts_with("_pwa/")
        {
            return consent::begin(db, &origin, build, !hosted, &uri, None).await;
        }
        if editing && frame.is_some() && asset_key.is_none() {
            let config = crate::identity::origin();
            return Ok(([(header::CONTENT_SECURITY_POLICY,format!("default-src 'none'; frame-ancestors {config}"))],
                axum::response::Html(format!(r#"<!doctype html><meta name="color-scheme" content="dark"><title>Review access</title>
                <p><a target="_blank" rel="noopener noreferrer" href="{config}/consent?build={build}">Review access in Configuration</a>, then relaunch this preview.</p>"#))).into_response());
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
        let png = crate::icons::png(runtime, look.hash, size).await;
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
    let settings = &version["pwa"];
    let enabled = hosted && !public && settings["enabled"] == true;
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
                    "build":build,"frame":consent::frame_key(launch),"files":files
                })),
            )
                .into_response());
        }
        if let Some(response) = pwa::asset(uri.path(), settings, &look, build) {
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
                            consent::install(db, &actor, artifact, &origin, None).await?;
                        (id, Some(cookie))
                    }
                };
                let launch = pwa::launch(db, device, build, origin_id, &actor)
                    .await
                    .map_err(internal)?;
                let key = consent::frame_key(launch);
                let account = if public {
                    account_status("You’re not signed in", true)
                } else {
                    let paused:bool=sqlx::query_scalar("SELECT EXISTS(SELECT FROM notification_rules WHERE installation_id=$1 AND paused IS NOT NULL)")
                        .bind(device).fetch_one(db).await.map_err(internal)?;
                    account_status(if paused { "Notifications paused" } else { "" }, false)
                };
                let manifest = if enabled {
                    r#"<link rel="manifest" crossorigin="use-credentials" href="/manifest.webmanifest">"#
                } else {
                    ""
                };
                let head = look.head("/", build);
                let background = look.background;
                let html = format!(
                    r#"<!doctype html><html><head><meta charset="utf-8">{head}<meta name="viewport" content="width=device-width,initial-scale=1">{manifest}
                <style>body{{background:{background};font:16px system-ui}}iframe{{position:fixed;inset:0;width:100%;height:100%;border:0}}a{{position:fixed;right:.4rem;bottom:.4rem;background:#fff;color:#162235;padding:.4rem;border-radius:.4rem;font-size:13px}}
                {ACCOUNT_STYLE}
                #update{{position:fixed;bottom:max(16px,env(safe-area-inset-bottom));left:50%;transform:translateX(-50%);width:max-content;max-width:85vw;background:#162235;color:white;padding:12px 16px;border-radius:12px;box-shadow:0 4px 24px #0004}}
                #update button{{cursor:pointer;font:inherit;border:0;border-radius:6px;margin-left:8px;padding:6px 10px}}#later{{background:none;color:white}}</style>
                <script>window.__artifactsPwa=true;window.__installable={enabled};window.__artifactBuild='{build}';window.__artifactDevice='{device}';window.__artifactFrame='{key}'</script><script type="module" src="/_pwa/host.js"></script></head>
                <body><iframe title="Application" sandbox="allow-scripts allow-forms allow-popups allow-popups-to-escape-sandbox"></iframe>{account}
                <div id="update" role="status" hidden>Update ready<button id="refresh">Refresh</button><button id="later">Later</button></div></body></html>"#
                );
                let mut response=([(header::CACHE_CONTROL,"no-store"),(header::CONTENT_SECURITY_POLICY,"frame-ancestors 'none'; base-uri 'none'; worker-src 'self'; frame-src 'self'")],axum::response::Html(html)).into_response();
                if let Some(value) = cookie {
                    response.headers_mut().insert(header::SET_COOKIE, value);
                }
                return Ok(response);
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
    let body = if file == "index.html" {
        if frame.is_none() {
            let id:Uuid=sqlx::query_scalar("INSERT INTO launches(owner_id,build_id,origin_id,actor) VALUES($1,$2,$3,$4) RETURNING id")
                .bind(crate::OWNER).bind(build).bind(origin_id).bind(&actor).fetch_one(db).await.map_err(internal)?;
            frame = Some(consent::frame_key(id));
        }
        let key = frame.as_deref().ok_or(StatusCode::FORBIDDEN)?;
        // Vite emits relative asset URLs; anchor them at the bundle root on SPA routes.
        let bytes = object.bytes().await.map_err(internal)?;
        let html = std::str::from_utf8(&bytes).map_err(internal)?;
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
            <script>{}</script>"#,
            include_str!("../shells/bridge/title.js")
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
        Body::from_stream(object.into_stream())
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
        let etag = format!("\"{build}\"");
        if headers
            .get(header::IF_NONE_MATCH)
            .is_some_and(|v| v.as_bytes() == etag.as_bytes())
        {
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
