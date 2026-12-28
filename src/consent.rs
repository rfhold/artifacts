use crate::{OWNER, access, identity};
use axum::{
    Form, Router,
    extract::{Query, State},
    http::{HeaderMap, StatusCode, Uri, header},
    response::{Html, IntoResponse, Redirect, Response},
    routing::get,
};
use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use uuid::Uuid;

mod presentation;
mod session;
use crate::{
    oauth,
    rpc::{GetConnectionRequest, StartOAuthRequest, connection_service_server::ConnectionService},
};
pub(crate) use session::*;

type Result<T> = std::result::Result<T, StatusCode>;
fn internal(error: impl std::fmt::Display) -> StatusCode {
    eprintln!("consent: {error}");
    StatusCode::INTERNAL_SERVER_ERROR
}

pub fn routes(db: PgPool) -> Router {
    Router::new()
        .route("/consent", get(review).post(decide))
        .layer(axum::middleware::from_fn(configuration_only))
        .with_state(db)
}

async fn configuration_only(
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> Result<Response> {
    let host = crate::runtime::authority(request.headers(), request.uri())?;
    if identity::origin()
        .split_once("://")
        .is_none_or(|(_, authority)| authority != host)
    {
        return Err(StatusCode::FORBIDDEN);
    }
    let response = next.run(request).await;
    if matches!(
        response.status(),
        StatusCode::NOT_FOUND | StatusCode::FORBIDDEN | StatusCode::CONFLICT
    ) {
        return Ok((response.status(),page("<h2>Access request unavailable</h2><p>This link may have expired, the app may have changed, or your account may lack access. Open the app again in the same browser. If it still fails, ask the owner to share it with your account.</p><a href=\"/\">Open your apps</a>".into())).into_response());
    }
    Ok(response)
}

async fn destinations(db: &PgPool, actor: &str, version: &Value) -> Result<Value> {
    let mut targets = serde_json::json!({});
    for binding in crate::launch::bindings(version).map_err(internal)? {
        if binding.connection_id == "artifacts" {
            continue;
        }
        if crate::endpoints::local(&binding.connection_id) {
            targets[binding.alias] = serde_json::json!({"endpoint":binding.connection_id,"auth":"Artifact access and separate server consent"});
            continue;
        }
        let target:Value=sqlx::query_scalar("SELECT jsonb_build_object('endpoint',body->'endpoint','auth',body->'auth','requestedScopes',body->'requestedScopes')
          FROM documents WHERE owner_id=$1 AND kind='connection' AND id=$2::text::uuid AND can_access(principal,acl,$3,'view')")
          .bind(OWNER).bind(binding.connection_id).bind(actor).fetch_optional(db).await.map_err(internal)?.ok_or(StatusCode::FORBIDDEN)?;
        targets[binding.alias] = target;
    }
    Ok(targets)
}

pub async fn approved(db: &PgPool, actor: &str, artifact: Uuid, version: &Value) -> bool {
    approved_checked(db, actor, artifact, version)
        .await
        .unwrap_or(false)
}

pub(crate) async fn approved_checked(
    db: &PgPool,
    actor: &str,
    artifact: Uuid,
    version: &Value,
) -> Result<bool> {
    if matches!(actor, "" | "public") || access::validate(version).is_err() {
        return Ok(false);
    }
    let targets = match destinations(db, actor, version).await {
        Ok(targets) => targets,
        Err(StatusCode::FORBIDDEN) => return Ok(false),
        Err(error) => return Err(error),
    };
    let mut manifest = access::manifest(version);
    if targets != serde_json::json!({}) {
        manifest["destinations"] = targets;
    }
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT FROM artifact_consents c
       WHERE c.actor=$1 AND c.artifact_id=$2 AND c.decision='approved' AND
       (c.manifest=$3 OR (c.trusted_owner IS NOT NULL
           AND (c.manifest->'destinations') IS NOT DISTINCT FROM ($3::jsonb->'destinations') AND EXISTS(
           SELECT FROM documents d JOIN promotions p ON p.artifact_id=d.id
           JOIN builds b ON b.id=p.active AND b.artifact_id=d.id
           WHERE d.owner_id=$4 AND d.kind='artifact' AND d.id=c.artifact_id
           AND d.principal=c.trusted_owner AND b.actor=d.principal
           AND b.status='succeeded' AND d.body->'versions'->(b.version-1)=$5
           AND can_access(d.principal,d.acl,c.actor,'view')))))",
    )
    .bind(actor)
    .bind(artifact)
    .bind(manifest)
    .bind(OWNER)
    .bind(version)
    .fetch_one(db)
    .await
    .map_err(internal)
}

pub async fn logout(tx: &mut sqlx::PgConnection, session: Option<Vec<u8>>) -> anyhow::Result<()> {
    sqlx::query("DELETE FROM installations WHERE foreground_session=$1")
        .bind(session)
        .execute(tx)
        .await?;
    Ok(())
}

async fn withdraw(
    tx: &mut sqlx::PgConnection,
    actor: &str,
    artifact: Option<Uuid>,
) -> sqlx::Result<()> {
    sqlx::query(
        "DELETE FROM runtime_handoffs h USING builds b WHERE h.actor=$1 AND h.build_id=b.id
        AND ($2::uuid IS NULL OR b.artifact_id=$2)",
    )
    .bind(actor)
    .bind(artifact)
    .execute(&mut *tx)
    .await?;
    sqlx::query("UPDATE installations SET paired=false WHERE actor=$1 AND ($2::uuid IS NULL OR artifact_id=$2)")
        .bind(actor).bind(artifact).execute(&mut *tx).await?;
    sqlx::query(
        "DELETE FROM push_subscriptions p USING installations i WHERE p.installation_id=i.id
        AND i.actor=$1 AND ($2::uuid IS NULL OR i.artifact_id=$2)",
    )
    .bind(actor)
    .bind(artifact)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "DELETE FROM launches l USING builds b WHERE l.actor=$1 AND l.build_id=b.id
        AND ($2::uuid IS NULL OR b.artifact_id=$2)",
    )
    .bind(actor)
    .bind(artifact)
    .execute(tx)
    .await?;
    Ok(())
}

fn escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn page(content: String) -> Response {
    ([(header::CACHE_CONTROL, "no-store"),(header::REFERRER_POLICY,"same-origin"),
      (header::CONTENT_SECURITY_POLICY,"default-src 'none'; style-src 'unsafe-inline'; base-uri 'none'; frame-ancestors 'none'")],
     Html(format!(r#"<!doctype html><html lang="en"><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1">
     <title>Artifact access</title><style>{}</style>
     <main><h1>Artifact access</h1>{content}</main></html>"#,presentation::STYLE))).into_response()
}

#[derive(Deserialize)]
struct Request {
    revoke: Option<Uuid>,
    build: Option<Uuid>,
    handoff: Option<Uuid>,
    review: Option<bool>,
}

struct App {
    decision_id: String,
    publisher: Option<String>,
    destinations: Value,
    artifact: Uuid,
    build: Uuid,
    origin: String,
    version: Value,
}

pub(crate) async fn missing_connections(
    oauth: &oauth::Service,
    actor: &str,
    version: &Value,
) -> Result<std::collections::BTreeMap<String, String>> {
    access::as_actor(actor.to_owned(), async {
        let mut missing = std::collections::BTreeMap::new();
        let mut seen = std::collections::HashSet::new();
        for binding in crate::launch::bindings(version).map_err(internal)? {
            let id = binding.connection_id;
            if id == "artifacts" || crate::endpoints::local(&id) || !seen.insert(id.clone()) {
                continue;
            }
            let connection = oauth
                .get_connection(tonic::Request::new(GetConnectionRequest { id: id.clone() }))
                .await
                .map_err(|_| StatusCode::FORBIDDEN)?
                .into_inner()
                .connection
                .ok_or(StatusCode::FORBIDDEN)?;
            if !connection.authorized {
                missing.insert(id, binding.alias);
            }
        }
        Ok(missing)
    })
    .await
}

async fn load(db: &PgPool, actor: &str, req: &Request) -> Result<App> {
    let (artifact,build,origin,version,preview,publisher):(Uuid,Uuid,String,Value,bool,Option<String>)=sqlx::query_as(
        "SELECT d.id,b.id,COALESCE(o.origin,''),d.body->'versions'->(b.version-1),COALESCE(h.preview,b.id IS DISTINCT FROM p.active),
         CASE WHEN b.actor=d.principal AND p.active=b.id AND NOT coalesce(h.preview,false) THEN d.principal END
        FROM builds b JOIN documents d ON b.artifact_id=d.id LEFT JOIN origins o ON d.origin_id=o.id
        LEFT JOIN promotions p ON p.artifact_id=d.id
        LEFT JOIN runtime_handoffs h ON h.id=$1 AND h.build_id=b.id AND h.origin=o.origin
           AND h.expires_at>now() AND h.actor IS NULL AND (h.preview OR p.active=b.id)
           AND (h.expected_actor IS NULL OR h.expected_actor=$4)
        WHERE d.owner_id=$2 AND d.kind='artifact' AND b.status='succeeded' AND b.output IS NOT NULL
          AND (o.id IS NOT NULL OR (p.active=b.id AND b.shell_id='mcp-v1'))
          AND CASE WHEN $1::uuid IS NULL THEN b.id=$3 ELSE h.id IS NOT NULL END")
        .bind(req.handoff).bind(OWNER).bind(req.build).bind(actor).fetch_optional(db).await.map_err(internal)?
        .ok_or(StatusCode::NOT_FOUND)?;
    access::as_actor(
        actor.to_owned(),
        access::allowed(
            db,
            "artifact",
            artifact,
            if preview { "edit" } else { "view" },
        ),
    )
    .await
    .map_err(|_| StatusCode::NOT_FOUND)?;
    access::validate(&version).map_err(|_| StatusCode::UNPROCESSABLE_ENTITY)?;
    Ok(App {
        decision_id: sqlx::query_scalar(
            "SELECT xmin::text FROM artifact_consents WHERE actor=$1 AND artifact_id=$2",
        )
        .bind(actor)
        .bind(artifact)
        .fetch_optional(db)
        .await
        .map_err(internal)?
        .unwrap_or_default(),
        publisher,
        destinations: destinations(db, actor, &version).await?,
        artifact,
        build,
        origin,
        version,
    })
}

fn fingerprint(app: &App, actor: &str) -> String {
    let data = serde_json::json!([
        actor,
        app.artifact,
        app.build,
        app.origin,
        app.publisher,
        app.decision_id,
        app.manifest()
    ]);
    format!("{:x}", Sha256::digest(data.to_string()))
}

async fn review(
    State(db): State<PgPool>,
    axum::Extension(oauth): axum::Extension<oauth::Service>,
    headers: HeaderMap,
    uri: Uri,
    Query(req): Query<Request>,
) -> Result<Response> {
    let Some(actor) = identity::user(&db, &headers).await.map_err(internal)? else {
        let path = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("next", uri.path_and_query().unwrap().as_str())
            .finish();
        return Ok(Redirect::to(&format!("/auth/login?{path}")).into_response());
    };
    if req.handoff.is_none() && req.build.is_none() {
        type SavedDecision = (Uuid, String, Option<Uuid>, Option<Value>, bool, String);
        let rows:Vec<SavedDecision>=sqlx::query_as(
            "SELECT c.artifact_id,c.decision,p.active,d.body->'versions'->(b.version-1),c.trusted_owner IS NOT NULL,c.xmin::text
             FROM artifact_consents c LEFT JOIN promotions p ON p.artifact_id=c.artifact_id
             LEFT JOIN builds b ON b.id=p.active LEFT JOIN documents d ON d.id=c.artifact_id AND d.kind='artifact'
             AND d.owner_id=$2 AND can_access(d.principal,d.acl,$1,'view')
             WHERE c.actor=$1 ORDER BY c.updated_at DESC")
            .bind(&actor).bind(OWNER).fetch_all(&db).await.map_err(internal)?;
        let mut html = String::from("<p>Saved decisions for this account</p>");
        for (id, state, build, version, trusted, revision) in rows {
            if let (Some(build), Some(version)) = (build, version) {
                let status = if state == "approved" && !approved(&db, &actor, id, &version).await {
                    "review required"
                } else if trusted && state == "approved" {
                    "future versions trusted"
                } else {
                    &state
                };
                html.push_str(&format!(
                    r#"<p><a href="/consent?build={build}">{}</a> — {}</p>"#,
                    escape(version["title"].as_str().unwrap_or("Untitled")),
                    escape(status)
                ));
            } else {
                html.push_str(&format!("<p>{id} — {}, unavailable</p>", escape(&state)));
            }
            if state == "approved" {
                let token = withdraw_token(&actor, id, &revision);
                html.push_str(&format!(r#"<form action="/consent?revoke={id}" method="post"><input type="hidden" name="contract" value="{token}"><button name="choice" value="revoke">Revoke access</button></form>"#));
            }
        }
        return Ok(page(html));
    }
    let app = load(&db, &actor, &req).await?;
    let previous: Option<(Value, String, String,Option<String>)> = sqlx::query_as(
        "SELECT manifest,decision,to_char(updated_at AT TIME ZONE 'UTC','YYYY-MM-DD HH24:MI:SS'),trusted_owner
         FROM artifact_consents WHERE actor=$1 AND artifact_id=$2",
    )
    .bind(&actor)
    .bind(app.artifact)
    .fetch_optional(&db)
    .await
    .map_err(internal)?;
    let current = app.manifest();
    let missing = missing_connections(&oauth, &actor, &app.version).await?;
    let mut html = format!(
        "<p>Account: <bdi>{}</bdi></p><h2><bdi>{}</bdi></h2><p>Origin: <bdi>{}</bdi></p>",
        escape(&actor),
        escape(app.version["title"].as_str().unwrap_or("Untitled")),
        escape(&app.origin)
    );
    let paused: Vec<String> = sqlx::query_scalar(
        "SELECT DISTINCT paused FROM notification_authority
        WHERE actor=$1 AND artifact_id=$2 AND paused IS NOT NULL ORDER BY paused",
    )
    .bind(&actor)
    .bind(app.artifact)
    .fetch_all(&db)
    .await
    .map_err(internal)?;
    for reason in paused {
        let message = match reason.as_str() {
            "review" => "The purpose or destination changed. Review it and subscribe again.",
            "reconnect" => "Reconnect the account to resume notifications.",
            "removed" => "This version no longer supports a notification rule.",
            _ => "Notification access was revoked.",
        };
        html.push_str(&format!("<p>Notifications paused: {message}</p>"));
    }
    if let Some((prior, state, when, owner)) = previous {
        let trusted = owner.is_some()
            && owner == app.publisher
            && state == "approved"
            && prior.get("destinations") == current.get("destinations");
        if (prior == current || trusted)
            && missing.is_empty()
            && state == "approved"
            && req.review != Some(true)
            && let Some(id) = req.handoff
        {
            return issue(&db, &actor, id, &app, &headers).await;
        }
        let label = match (state.as_str(), prior == current) {
            _ if trusted => "Future versions trusted",
            ("approved", true) => "Access approved",
            ("approved", false) => "Previous permissions approved",
            ("denied", _) => "Access denied",
            _ => "Access revoked",
        };
        html.push_str(&format!("<p>{label} on {when} UTC</p>"));
        if prior != current {
            html.push_str(&format!(
                "<details><summary>Access changed. Previous request</summary>{}</details>",
                presentation::permissions(&prior)
            ));
        }
    }
    let hash = fingerprint(&app, &actor);
    if !missing.is_empty() {
        html.push_str("<h3>Connect your accounts</h3><p>Authorize each required MCP server, then return here to review the app.</p>");
        for (id, alias) in &missing {
            let endpoint = app.destinations[alias]["endpoint"]
                .as_str()
                .unwrap_or_default();
            html.push_str(&format!(r#"<article><bdi>{}</bdi><form method="post"><input type="hidden" name="contract" value="{hash}"><button name="connect" value="{}">Connect <bdi>{}</bdi></button></form></article>"#,escape(endpoint),escape(id),escape(alias)));
        }
    }
    let disabled = if missing.is_empty() { "" } else { "disabled" };
    let trust=app.publisher.as_ref().map(|owner|format!(r#"<details><summary>Trust future versions</summary>
        <p>Allow this app’s current request and automatically approve future releases built by <bdi>{}</bdi> for this app. They can add permissions, read private data and take new actions through your connected accounts without asking again.</p>
        <p>This lasts until you choose Allow for current permissions or revoke access. Connection destination changes still need review. You still control account connections and device permissions.</p>
        <button name="choice" value="trust" {disabled}>Always allow future versions</button></details>"#,escape(owner))).unwrap_or_default();
    html.push_str(&format!(r#"<h3>Requested permissions and purposes</h3>{}
        <p>Allow this artifact to use these permissions on your behalf until you revoke access or its request changes.</p>
        <form method="post"><input type="hidden" name="contract" value="{hash}">
        <button name="choice" value="approve" {disabled}>Allow for current permissions</button>
        <button name="choice" value="deny">Deny</button>
        <button name="choice" value="revoke">Revoke access</button>{trust}</form>"#,presentation::permissions(&current)));
    Ok(page(html))
}

#[derive(Deserialize)]
struct Decision {
    contract: String,
    connect: Option<String>,
    #[serde(default)]
    choice: String,
}

fn withdraw_token(actor: &str, id: Uuid, revision: &str) -> String {
    format!(
        "{:x}",
        Sha256::digest(format!("withdraw:{actor}:{id}:{revision}"))
    )
}

async fn decide(
    State(db): State<PgPool>,
    axum::Extension(oauth): axum::Extension<oauth::Service>,
    headers: HeaderMap,
    Query(req): Query<Request>,
    Form(form): Form<Decision>,
) -> Result<Response> {
    if headers.get_all(header::ORIGIN).iter().count() != 1
        || headers.get(header::ORIGIN).and_then(|v| v.to_str().ok())
            != Some(identity::origin().as_str())
    {
        return Err(StatusCode::FORBIDDEN);
    }
    let actor = identity::user(&db, &headers)
        .await
        .map_err(internal)?
        .ok_or(StatusCode::UNAUTHORIZED)?;
    if let Some(id) = req.revoke {
        let mut tx = db.begin().await.map_err(internal)?;
        if !identity::lock_session(&mut tx, &actor, identity::session_hash(&headers))
            .await
            .map_err(internal)?
        {
            return Err(StatusCode::UNAUTHORIZED);
        }
        let revision:String=sqlx::query_scalar("SELECT xmin::text FROM artifact_consents WHERE actor=$1 AND artifact_id=$2 AND decision='approved' FOR UPDATE")
            .bind(&actor).bind(id).fetch_optional(&mut *tx).await.map_err(internal)?.ok_or(StatusCode::CONFLICT)?;
        if form.choice != "revoke" || form.contract != withdraw_token(&actor, id, &revision) {
            return Err(StatusCode::CONFLICT);
        }
        sqlx::query("UPDATE artifact_consents SET decision='revoked',trusted_owner=NULL,updated_at=now() WHERE actor=$1 AND artifact_id=$2")
            .bind(&actor).bind(id).execute(&mut *tx).await.map_err(internal)?;
        withdraw(&mut tx, &actor, Some(id))
            .await
            .map_err(internal)?;
        tx.commit().await.map_err(internal)?;
        return Ok(Redirect::to("/consent").into_response());
    }
    let app = load(&db, &actor, &req).await?;
    if fingerprint(&app, &actor) != form.contract {
        return Err(StatusCode::CONFLICT);
    }
    if form.connect.is_some() || matches!(form.choice.as_str(), "approve" | "trust") {
        let missing = missing_connections(&oauth, &actor, &app.version).await?;
        if let Some(connection_id) = form.connect {
            let alias = missing.get(&connection_id).ok_or(StatusCode::CONFLICT)?;
            let resume = match req.handoff {
                Some(id) => format!("/consent?handoff={id}&review=true"),
                None => format!("/consent?build={}&review=true", app.build),
            };
            let mut request = tonic::Request::new(StartOAuthRequest { connection_id });
            request.extensions_mut().insert(oauth::ConsentReturn {
                path: resume,
                destination: app.destinations[alias].clone(),
                session: identity::session_hash(&headers).ok_or(StatusCode::UNAUTHORIZED)?,
            });
            let flow = access::as_actor(actor, oauth.start_o_auth(request)).await;
            return Ok(match flow {
                Ok(response)=>redirect(&response.into_inner().authorization_url),
                Err(e) if e.code()==tonic::Code::Aborted=>return Err(StatusCode::CONFLICT),
                Err(_)=>page("<h2>Could not start authorization</h2><p>Check the MCP server configuration and try again.</p>".into()),
            });
        }
        if !missing.is_empty() {
            return Err(StatusCode::CONFLICT);
        }
    }
    let decision = match form.choice.as_str() {
        "approve" => "approved",
        "trust" if app.publisher.is_some() => "approved",
        "deny" => "denied",
        "revoke" => "revoked",
        _ => return Err(StatusCode::BAD_REQUEST),
    };
    let mut tx = db.begin().await.map_err(internal)?;
    if !identity::lock_session(&mut tx, &actor, identity::session_hash(&headers))
        .await
        .map_err(internal)?
    {
        return Err(StatusCode::UNAUTHORIZED);
    }
    let live:bool=sqlx::query_scalar("SELECT EXISTS(SELECT FROM documents d JOIN builds b ON b.artifact_id=d.id WHERE d.kind='artifact' AND d.id=$1 AND b.id=$2 FOR SHARE OF d)")
        .bind(app.artifact).bind(app.build).fetch_one(&mut *tx).await.map_err(internal)?;
    if !live {
        return Err(StatusCode::CONFLICT);
    }
    let publisher = if form.choice == "trust" {
        if !sqlx::query_scalar::<_,bool>("SELECT EXISTS(SELECT FROM documents d JOIN builds b ON b.artifact_id=d.id JOIN promotions p ON p.artifact_id=d.id AND p.active=b.id WHERE d.kind='artifact' AND d.owner_id=$1 AND d.id=$2 AND b.id=$3 AND d.principal=$4 AND b.actor=d.principal FOR SHARE OF p)")
            .bind(OWNER).bind(app.artifact).bind(app.build).bind(&app.publisher).fetch_one(&mut *tx).await.map_err(internal)?{
            return Err(StatusCode::CONFLICT)
        }
        app.publisher.as_deref()
    } else {
        None
    };
    let saved=sqlx::query("INSERT INTO artifact_consents(actor,artifact_id,manifest,decision,trusted_owner) VALUES ($1,$2,$3,$4,$5)
        ON CONFLICT(actor,artifact_id) DO UPDATE SET decision=excluded.decision,manifest=excluded.manifest,trusted_owner=excluded.trusted_owner,updated_at=now()
        WHERE artifact_consents.xmin::text=$6")
        .bind(&actor).bind(app.artifact).bind(app.manifest()).bind(decision).bind(publisher).bind(&app.decision_id).execute(&mut *tx).await.map_err(internal)?;
    if saved.rows_affected() != 1 {
        return Err(StatusCode::CONFLICT);
    }
    if decision != "approved" {
        withdraw(&mut tx, &actor, Some(app.artifact))
            .await
            .map_err(internal)?;
    }
    tx.commit().await.map_err(internal)?;
    if decision == "approved"
        && let Some(id) = req.handoff
    {
        return issue(&db, &actor, id, &app, &headers).await;
    }
    Ok(page(format!(
        r#"<p>Access {decision}. You can close this window.</p><a href="/consent">Review saved decisions</a>"#
    )))
}

async fn issue(
    db: &PgPool,
    actor: &str,
    id: Uuid,
    app: &App,
    headers: &HeaderMap,
) -> Result<Response> {
    let code = Uuid::new_v4();
    let result = sqlx::query(
        "UPDATE runtime_handoffs SET actor=$1,code_hash=$2,expires_at=now()+interval '60 seconds',session_hash=$6
        WHERE id=$3 AND actor IS NULL AND expires_at>now() AND origin=$4 AND build_id=$5
        AND EXISTS(SELECT FROM browser_sessions WHERE user_id=$1 AND token_hash=$6 AND expires_at>now())",
    )
    .bind(actor)
    .bind(hash(&code.to_string()))
    .bind(id)
    .bind(&app.origin)
    .bind(app.build)
    .bind(session::cookie(headers,&identity::origin(),"session"))
    .execute(db)
    .await
    .map_err(internal)?;
    if result.rows_affected() != 1 {
        return Err(StatusCode::CONFLICT);
    }
    Ok(redirect(&format!("{}/_pwa/finish?code={code}", app.origin)))
}

impl App {
    fn manifest(&self) -> Value {
        let mut manifest = access::manifest(&self.version);
        if self.destinations != serde_json::json!({}) {
            manifest["destinations"] = self.destinations.clone();
        }
        manifest
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn form_rejects_account_build_and_purpose_changes() {
        let mut app = App {
            decision_id: String::new(),
            publisher: None,
            destinations: serde_json::json!({}),
            artifact: Uuid::new_v4(),
            build: Uuid::new_v4(),
            origin: "https://app.test".into(),
            version: serde_json::json!({
                "bindings":[{"alias":"inbox","connectionId":"artifacts","operations":[],"tools":[],"resourcePrefixes":[]}],
                "access":{"purposes":{"inbox":"Record a report"}}
            }),
        };
        let signature = fingerprint(&app, "alice");
        assert_ne!(signature, fingerprint(&app, "bob"));
        app.version["access"]["purposes"]["inbox"] = "Read all reports".into();
        assert_ne!(signature, fingerprint(&app, "alice"));
        app.version["access"]["purposes"]["inbox"] = "Record a report".into();
        app.build = Uuid::new_v4();
        assert_ne!(signature, fingerprint(&app, "alice"));
    }

    #[test]
    fn review_escapes_artifact_markup() {
        assert_eq!(escape("</pre><script>"), "&lt;/pre&gt;&lt;script&gt;");
    }
}
