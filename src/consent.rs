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

mod session;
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
    Ok(next.run(request).await)
}

async fn destinations(db: &PgPool, actor: &str, version: &Value) -> Result<Value> {
    let mut targets = serde_json::json!({});
    for binding in crate::launch::bindings(version).map_err(internal)? {
        if binding.connection_id == "artifacts" {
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
    let Ok(targets) = destinations(db, actor, version).await else {
        return false;
    };
    let mut manifest = access::manifest(version);
    if targets != serde_json::json!({}) {
        manifest["destinations"] = targets;
    }
    !matches!(actor, "" | "public")
        && access::validate(version).is_ok()
        && sqlx::query_scalar(
            "SELECT EXISTS(SELECT FROM artifact_consents
       WHERE actor=$1 AND artifact_id=$2 AND decision='approved' AND manifest=$3)",
        )
        .bind(actor)
        .bind(artifact)
        .bind(manifest)
        .fetch_one(db)
        .await
        .unwrap_or(false)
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
     Html(format!(r#"<!doctype html><meta charset="utf-8"><meta name="viewport" content="width=device-width">
     <title>Artifact access</title><style>body{{font:16px/1.45 system-ui;margin:3rem auto;max-width:48rem;padding:0 1rem;overflow-wrap:anywhere}}pre{{white-space:pre-wrap;background:#eee;padding:1rem}}button{{font:inherit;padding:.5rem;margin:.3rem}}</style>
     <h1>Artifact access</h1>{content}"#))).into_response()
}

#[derive(Deserialize)]
struct Request {
    build: Option<Uuid>,
    handoff: Option<Uuid>,
    review: Option<bool>,
}

struct App {
    destinations: Value,
    artifact: Uuid,
    build: Uuid,
    origin: String,
    version: Value,
}

async fn load(db: &PgPool, actor: &str, req: &Request) -> Result<App> {
    let (artifact,build,origin,version,preview):(Uuid,Uuid,String,Value,bool)=sqlx::query_as(
        "SELECT d.id,b.id,o.origin,d.body->'versions'->(b.version-1),COALESCE(h.preview,b.id IS DISTINCT FROM p.active)
        FROM builds b JOIN documents d ON b.artifact_id=d.id JOIN origins o ON d.origin_id=o.id
        LEFT JOIN promotions p ON p.artifact_id=d.id
        LEFT JOIN runtime_handoffs h ON h.id=$1 AND h.build_id=b.id AND h.origin=o.origin
           AND h.expires_at>now() AND h.actor IS NULL AND (h.preview OR p.active=b.id)
           AND (h.expected_actor IS NULL OR h.expected_actor=$4)
        WHERE d.owner_id=$2 AND d.kind='artifact' AND b.status='succeeded' AND b.output IS NOT NULL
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
        destinations: destinations(db, actor, &version).await?,
        artifact,
        build,
        origin,
        version,
    })
}

fn fingerprint(app: &App, actor: &str) -> String {
    let data = serde_json::json!([actor, app.artifact, app.build, app.origin, app.manifest()]);
    format!("{:x}", Sha256::digest(data.to_string()))
}

async fn review(
    State(db): State<PgPool>,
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
        let rows:Vec<(Uuid,String,Option<Uuid>,Option<Value>)>=sqlx::query_as(
            "SELECT c.artifact_id,c.decision,p.active,d.body->'versions'->(b.version-1)
             FROM artifact_consents c LEFT JOIN promotions p ON p.artifact_id=c.artifact_id
             LEFT JOIN builds b ON b.id=p.active LEFT JOIN documents d ON d.id=c.artifact_id AND d.kind='artifact'
             AND d.owner_id=$2 AND can_access(d.principal,d.acl,$1,'view')
             WHERE c.actor=$1 ORDER BY c.updated_at DESC")
            .bind(&actor).bind(OWNER).fetch_all(&db).await.map_err(internal)?;
        let mut html = String::from("<p>Saved decisions for this account</p>");
        for (id, state, build, version) in rows {
            if let (Some(build), Some(version)) = (build, version) {
                let status = if state == "approved" && !approved(&db, &actor, id, &version).await {
                    "review required"
                } else {
                    &state
                };
                html.push_str(&format!(
                    r#"<p><a href="/consent?build={build}">{}</a> — {status}</p>"#,
                    escape(version["title"].as_str().unwrap_or("Untitled"))
                ));
            } else {
                html.push_str(&format!("<p>{id} — {state}, unavailable</p>"));
            }
        }
        return Ok(page(html));
    }
    let app = load(&db, &actor, &req).await?;
    let previous: Option<(Value, String)> = sqlx::query_as(
        "SELECT manifest,decision FROM artifact_consents WHERE actor=$1 AND artifact_id=$2",
    )
    .bind(&actor)
    .bind(app.artifact)
    .fetch_optional(&db)
    .await
    .map_err(internal)?;
    let current = app.manifest();
    let mut html = format!(
        "<p>Account: {}</p><h2>{}</h2><p>{}</p>",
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
    if let Some((prior, state)) = previous {
        if prior == current
            && state == "approved"
            && req.review != Some(true)
            && let Some(id) = req.handoff
        {
            return issue(&db, &actor, id, &app, &headers).await;
        }
        html.push_str(&format!("<p>Previous decision: {state}</p>"));
        if prior != current {
            html.push_str(&format!(
                "<h3>Access changed. Previous request</h3><pre>{}</pre>",
                escape(&format!("{prior:#}"))
            ));
        }
    }
    let hash = fingerprint(&app, &actor);
    html.push_str(&format!(r#"<h3>Requested permissions and purposes</h3><pre>{}</pre>
        <p>Allow this artifact to use these permissions on your behalf until you revoke access or its request changes.</p>
        <form method="post"><input type="hidden" name="contract" value="{hash}">
        <button name="choice" value="approve">Allow</button>
        <button name="choice" value="deny">Deny</button>
        <button name="choice" value="revoke">Revoke access</button></form>"#,escape(&format!("{current:#}"))));
    Ok(page(html))
}

#[derive(Deserialize)]
struct Decision {
    contract: String,
    choice: String,
}

async fn decide(
    State(db): State<PgPool>,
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
    let app = load(&db, &actor, &req).await?;
    if fingerprint(&app, &actor) != form.contract {
        return Err(StatusCode::CONFLICT);
    }
    let decision = match form.choice.as_str() {
        "approve" => "approved",
        "deny" => "denied",
        "revoke" => "revoked",
        _ => return Err(StatusCode::BAD_REQUEST),
    };
    let mut tx = db.begin().await.map_err(internal)?;
    let live:bool=sqlx::query_scalar("SELECT EXISTS(SELECT FROM documents d JOIN builds b ON b.artifact_id=d.id WHERE d.kind='artifact' AND d.id=$1 AND b.id=$2 FOR SHARE OF d)")
        .bind(app.artifact).bind(app.build).fetch_one(&mut *tx).await.map_err(internal)?;
    if !live {
        return Err(StatusCode::CONFLICT);
    }
    sqlx::query("INSERT INTO artifact_consents(actor,artifact_id,manifest,decision) VALUES ($1,$2,$3,$4)
        ON CONFLICT(actor,artifact_id) DO UPDATE SET decision=excluded.decision,manifest=excluded.manifest,updated_at=now()")
        .bind(&actor).bind(app.artifact).bind(app.manifest()).bind(decision).execute(&mut *tx).await.map_err(internal)?;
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
