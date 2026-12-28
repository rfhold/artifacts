use super::*;
use axum::http::HeaderValue;

pub(crate) fn hash(token: &str) -> Vec<u8> {
    Sha256::digest(token.as_bytes()).to_vec()
}

fn name(origin: &str, kind: &str) -> String {
    let prefix = if origin.starts_with("https://") {
        "__Host-"
    } else {
        ""
    };
    format!("{prefix}artifacts-{kind}")
}

pub(super) fn cookie(headers: &HeaderMap, origin: &str, kind: &str) -> Option<Vec<u8>> {
    let key = name(origin, kind);
    let mut matches = headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|h| h.to_str().ok())
        .flat_map(|s| s.split(';'))
        .filter_map(|v| v.trim().split_once('='))
        .filter(|(k, _)| *k == key);
    let (_, value) = matches.next()?;
    matches.next().is_none().then(|| hash(value))
}

fn set(origin: &str, kind: &str, token: &str, seconds: i32) -> Result<HeaderValue> {
    let secure = if origin.starts_with("https://") {
        "; Secure"
    } else {
        ""
    };
    format!(
        "{}={token}; Path=/; HttpOnly; SameSite=Lax; Max-Age={seconds}{secure}",
        name(origin, kind)
    )
    .parse()
    .map_err(internal)
}

pub(super) fn redirect(url: &str) -> Response {
    (
        [
            (header::CACHE_CONTROL, "no-store"),
            (header::REFERRER_POLICY, "no-referrer"),
        ],
        Redirect::to(url),
    )
        .into_response()
}

fn destination(uri: &Uri) -> Result<&str> {
    let path = uri
        .path_and_query()
        .ok_or(StatusCode::BAD_REQUEST)?
        .as_str();
    if !path.starts_with('/') || path.starts_with("//") || path.contains('\\') || path.len() > 8192
    {
        return Err(StatusCode::BAD_REQUEST);
    }
    Ok(path)
}

fn review_destination(uri: &Uri) -> Result<String> {
    let next = url::form_urlencoded::parse(uri.query().unwrap_or_default().as_bytes())
        .find(|(k, _)| k == "next")
        .map(|(_, s)| s.into_owned())
        .unwrap_or_else(|| "/".into());
    if !next.starts_with('/')
        || next.starts_with("//")
        || next.len() > 8192
        || !next.bytes().all(|c| c.is_ascii_graphic() && c != b'\\')
    {
        return Err(StatusCode::BAD_REQUEST);
    }
    let parsed = url::Url::parse(&format!("https://example.org{next}"))
        .map_err(|_| StatusCode::BAD_REQUEST)?;
    if parsed.path().starts_with("/_pwa/")
        || parsed.path().starts_with("/builds/")
        || parsed
            .query_pairs()
            .any(|(key, _)| matches!(key.as_ref(), "__build" | "__frame"))
    {
        return Err(StatusCode::BAD_REQUEST);
    }
    Ok(next)
}

#[test]
fn review_returns_to_local_app_routes_only() {
    let check = |next: &str| {
        let query = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("next", next)
            .finish();
        review_destination(&format!("/_pwa/sign-in?{query}").parse().unwrap())
    };
    let route = "/person?list=2026#comment=abc";
    assert_eq!(check(route).unwrap(), route);
    for invalid in [
        "//other.test",
        "/\\other.test",
        "/_pwa/sign-in",
        "/x/../_pwa/finish",
        "/?__frame=x",
        "/x\r\n",
    ] {
        assert!(check(invalid).is_err());
    }
}

pub(crate) async fn begin(
    db: &PgPool,
    origin: &str,
    build: Uuid,
    preview: bool,
    uri: &Uri,
    expected_actor: Option<&str>,
) -> Result<Response> {
    let browser = Uuid::new_v4().to_string();
    let review = uri.path() == "/_pwa/review" || uri.path() == "/_pwa/sign-in";
    let path = if review {
        review_destination(uri)?
    } else {
        destination(uri)?.to_owned()
    };
    sqlx::query("DELETE FROM runtime_handoffs WHERE expires_at<=now()")
        .execute(db)
        .await
        .map_err(internal)?;
    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO runtime_handoffs(browser_hash,origin,build_id,preview,destination,expected_actor)
        VALUES($1,$2,$3,$4,$5,$6) RETURNING id",
    )
    .bind(hash(&browser))
    .bind(origin)
    .bind(build)
    .bind(preview)
    .bind(path)
    .bind(expected_actor)
    .fetch_one(db)
    .await
    .map_err(internal)?;
    let mut response = redirect(&format!(
        "{}/consent?handoff={id}&review={review}",
        identity::origin()
    ));
    response
        .headers_mut()
        .insert(header::SET_COOKIE, set(origin, "handoff", &browser, 600)?);
    Ok(response)
}

pub(crate) async fn finish(
    db: &PgPool,
    headers: &HeaderMap,
    host: &str,
    code: &str,
) -> Result<Response> {
    let origin: String =
        sqlx::query_scalar("SELECT origin FROM origins WHERE split_part(origin,'://',2)=$1")
            .bind(host)
            .fetch_optional(db)
            .await
            .map_err(internal)?
            .ok_or(StatusCode::NOT_FOUND)?;
    let browser = cookie(headers, &origin, "handoff").ok_or(StatusCode::FORBIDDEN)?;
    let (actor, artifact, path,session): (String, Uuid, String,Vec<u8>) = sqlx::query_as(
        "DELETE FROM runtime_handoffs h USING builds b,documents d,origins o
        WHERE h.origin=$1 AND h.browser_hash=$2 AND h.code_hash=$3 AND h.expires_at>now()
        AND h.actor IS NOT NULL AND b.id=h.build_id AND d.id=b.artifact_id AND d.kind='artifact'
        AND d.owner_id=$4 AND o.id=d.origin_id AND o.origin=h.origin
        AND can_access(d.principal,d.acl,h.actor,CASE WHEN h.preview THEN 'edit' ELSE 'view' END)
        AND (h.preview OR EXISTS(SELECT FROM promotions WHERE artifact_id=d.id AND active=b.id))
        AND EXISTS(SELECT FROM browser_sessions WHERE token_hash=h.session_hash AND user_id=h.actor AND expires_at>now())
        RETURNING h.actor,d.id,h.destination,h.session_hash",
    )
    .bind(&origin)
    .bind(browser)
    .bind(hash(code))
    .bind(OWNER)
    .fetch_optional(db)
    .await
    .map_err(internal)?
    .ok_or(StatusCode::FORBIDDEN)?;
    let mut response = redirect(&format!("{origin}{path}"));
    let prior = cookie(headers, &origin, "device");
    let refreshed = sqlx::query(
        "UPDATE installations SET foreground_session=$1 WHERE actor=$2 AND origin=$3
        AND secret=$4 AND artifact_id=$5 AND paired AND expires_at>now()",
    )
    .bind(&session)
    .bind(&actor)
    .bind(&origin)
    .bind(&prior)
    .bind(artifact)
    .execute(db)
    .await
    .map_err(internal)?;
    if refreshed.rows_affected() == 1 {
        return Ok(response);
    }
    sqlx::query("DELETE FROM installations WHERE origin=$1 AND secret=$2 AND actor<>$3")
        .bind(&origin)
        .bind(prior)
        .bind(&actor)
        .execute(db)
        .await
        .map_err(internal)?;
    let (_, token) = install(db, &actor, artifact, &origin, Some(session)).await?;
    response.headers_mut().insert(header::SET_COOKIE, token);
    Ok(response)
}

pub(crate) async fn install(
    db: &PgPool,
    actor: &str,
    artifact: Uuid,
    origin: &str,
    session: Option<Vec<u8>>,
) -> Result<(Uuid, HeaderValue)> {
    let token = Uuid::new_v4().to_string();
    let id = sqlx::query_scalar(
        "INSERT INTO installations(owner_id,actor,artifact_id,origin,secret,paired,expires_at,foreground_session)
        VALUES($1,$2,$3,$4,$5,true,now()+interval '365 days',$6) RETURNING id",
    )
    .bind(OWNER)
    .bind(actor)
    .bind(artifact)
    .bind(origin)
    .bind(hash(&token))
    .bind(session)
    .fetch_one(db)
    .await
    .map_err(internal)?;
    Ok((id, set(origin, "device", &token, 31536000)?))
}

pub(crate) async fn review_actor(
    db: &PgPool,
    headers: &HeaderMap,
    origin: &str,
    artifact: Uuid,
) -> Result<String> {
    sqlx::query_scalar(
        "SELECT actor FROM installations WHERE owner_id=$1 AND origin=$2 AND artifact_id=$3
        AND secret=$4 AND paired AND actor NOT IN ('','public') AND expires_at>now()",
    )
    .bind(OWNER)
    .bind(origin)
    .bind(artifact)
    .bind(cookie(headers, origin, "device"))
    .fetch_optional(db)
    .await
    .map_err(internal)?
    .ok_or(StatusCode::FORBIDDEN)
}

pub(crate) async fn installation(
    db: &PgPool,
    headers: &HeaderMap,
    origin: &str,
    artifact: Uuid,
) -> Result<Option<(Uuid, String)>> {
    let Some(secret) = cookie(headers, origin, "device") else {
        return Ok(None);
    };
    sqlx::query_as(
        "SELECT id,actor FROM installations WHERE owner_id=$1 AND origin=$2 AND artifact_id=$3
        AND secret=$4 AND paired AND actor IS NOT NULL AND expires_at>now()
        AND (actor='public' OR EXISTS(SELECT FROM browser_sessions WHERE token_hash=foreground_session
            AND user_id=actor AND expires_at>now()))",
    )
    .bind(OWNER)
    .bind(origin)
    .bind(artifact)
    .bind(secret)
    .fetch_optional(db)
    .await
    .map_err(internal)
}

pub(crate) async fn permits(
    db: &PgPool,
    actor: &str,
    artifact: Uuid,
    version: &Value,
    preview: bool,
) -> bool {
    access::as_actor(
        actor.to_string(),
        access::allowed(
            db,
            "artifact",
            artifact,
            if preview { "edit" } else { "view" },
        ),
    )
    .await
    .is_ok()
        && if actor == "public" {
            !preview && access::public_bindings(version).is_ok()
        } else {
            approved(db, actor, artifact, version).await
        }
}

pub(crate) fn frame_key(id: Uuid) -> String {
    format!("{:x}", Sha256::digest(id.as_bytes()))
}

pub(crate) fn preview_url(origin: &str, build: Uuid, launch: &str) -> String {
    let frame = frame_key(Uuid::parse_str(launch).expect("launch id is a database uuid"));
    format!("{origin}/builds/{build}/?__frame={frame}")
}

pub(crate) async fn frame_actor(
    db: &PgPool,
    origin: &str,
    build: Uuid,
    key: &str,
) -> Result<(String, bool)> {
    if key.len() != 64 || !key.bytes().all(|c| c.is_ascii_hexdigit()) {
        return Err(StatusCode::FORBIDDEN);
    }
    sqlx::query_as("SELECT l.actor,l.installation_id IS NULL FROM launches l JOIN origins o ON o.id=l.origin_id
        LEFT JOIN installations i ON i.id=l.installation_id
        WHERE sha256(uuid_send(l.id))=decode($1,'hex') AND l.build_id=$2 AND o.origin=$3
        AND l.owner_id=$4 AND l.actor IS NOT NULL AND l.expires_at>now()
        AND ((l.installation_id IS NULL AND EXISTS(SELECT FROM browser_sessions
            WHERE token_hash=l.browser_session AND user_id=l.actor AND expires_at>now()))
           OR (i.actor=l.actor AND i.paired AND i.expires_at>now()
           AND (i.actor='public' OR EXISTS(SELECT FROM browser_sessions WHERE token_hash=i.foreground_session
            AND user_id=i.actor AND expires_at>now()))
           AND EXISTS(SELECT FROM promotions WHERE active=l.build_id AND artifact_id=i.artifact_id)))")
        .bind(key).bind(build).bind(origin).bind(OWNER).fetch_optional(db).await.map_err(internal)?.ok_or(StatusCode::FORBIDDEN)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_redirect_authorities() {
        assert!(destination(&"//elsewhere.example/path".parse().unwrap()).is_err());
        assert_eq!(
            destination(&"/nested/path?q=x%20y".parse().unwrap()).unwrap(),
            "/nested/path?q=x%20y"
        );
    }
    #[test]
    fn host_cookie_ignores_http_and_rejects_duplicates() {
        let mut h = HeaderMap::new();
        h.insert(
            header::COOKIE,
            "artifacts-device=a; __Host-artifacts-device=b"
                .parse()
                .unwrap(),
        );
        assert_eq!(cookie(&h, "https://app.test", "device"), Some(hash("b")));
        h.append(header::COOKIE, "__Host-artifacts-device=c".parse().unwrap());
        assert!(cookie(&h, "https://app.test", "device").is_none());
    }
    #[test]
    fn frame_url_does_not_disclose_launch_credentials() {
        let launch = Uuid::new_v4().to_string();
        let url = preview_url("https://app.test", Uuid::new_v4(), &launch);
        assert!(!url.contains(&launch));
        assert_eq!(url.split_once("__frame=").unwrap().1.len(), 64);
    }
}
