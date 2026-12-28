use crate::{OWNER, access, bridge, consent, events, internal, launch, push, rpc::Binding, stores};
use axum::{
    Json, Router,
    extract::{Path, State},
    http::StatusCode,
    routing::get,
};
use serde_json::{Value, json};
use sqlx::PgPool;
use tonic::Status;
use uuid::Uuid;

fn invalid() -> Status {
    Status::invalid_argument("Invalid notification rule")
}
fn binding<'a>(bindings: &'a [Binding], p: &Value) -> Result<&'a Binding, Status> {
    let b = bindings
        .iter()
        .find(|b| p["server"] == b.alias)
        .ok_or_else(|| Status::permission_denied("Unknown server"))?;
    let event = &p["event"];
    bridge::authorize(b, "events/stream", event)?;
    let name = event["name"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(invalid)?;
    if b.connection_id == "artifacts" {
        events::validate(name, &event["arguments"])?;
    }
    Ok(b)
}

pub(crate) struct ApprovedInstallation {
    pub tx: sqlx::Transaction<'static, sqlx::Postgres>,
    pub artifact: Uuid,
    pub build: Uuid,
    pub version: Value,
    destinations: Value,
}

pub(crate) async fn approved_installation(
    db: &PgPool,
    installation: Uuid,
    actor: &str,
) -> Result<ApprovedInstallation, Status> {
    const SNAPSHOT: &str = "SELECT d.id,b.id,d.body->'versions'->(b.version-1),a.manifest,
            jsonb_build_array(a.trusted_owner,d.principal,b.actor,a.xmin::text)
         FROM installations i JOIN users u ON u.id=i.actor AND NOT u.suspended
         JOIN documents d ON d.owner_id=i.owner_id AND d.kind='artifact' AND d.id=i.artifact_id
         JOIN promotions p ON p.artifact_id=d.id JOIN builds b ON b.id=p.active AND b.artifact_id=d.id AND b.status='succeeded'
         JOIN artifact_consents a ON a.actor=i.actor AND a.artifact_id=d.id AND a.decision='approved'
         WHERE i.id=$1 AND i.actor=$2 AND i.owner_id=$3 AND i.paired AND i.expires_at>now()
             AND can_access(d.principal,d.acl,i.actor,'view')";
    let denied = || Status::permission_denied("Review access to the current app version");
    let snapshot: (Uuid, Uuid, Value, Value, Value) = sqlx::query_as(SNAPSHOT)
        .bind(installation)
        .bind(actor)
        .bind(OWNER)
        .fetch_optional(db)
        .await
        .map_err(internal)?
        .ok_or_else(denied)?;
    if !crate::pwa::device_features(&snapshot.2)
        || !consent::approved_checked(db, actor, snapshot.0, &snapshot.2)
            .await
            .map_err(|_| Status::unavailable("Consent lookup unavailable"))?
    {
        return Err(denied());
    }
    // Consent needs a separate connection. Lock and compare the inputs afterwards.
    let mut tx = db.begin().await.map_err(internal)?;
    let locked = sqlx::query_as(&format!("{SNAPSHOT} FOR SHARE OF u,i,p,a,d,b"))
        .bind(installation)
        .bind(actor)
        .bind(OWNER)
        .fetch_optional(&mut *tx)
        .await
        .map_err(internal)?;
    if locked.as_ref() != Some(&snapshot) {
        return Err(denied());
    }
    let (artifact, build, version, manifest, _) = snapshot;
    Ok(ApprovedInstallation {
        tx,
        artifact,
        build,
        version,
        destinations: manifest["destinations"].clone(),
    })
}

pub async fn manage(
    db: &PgPool,
    installation: Uuid,
    action: &str,
    p: Value,
    bindings: &[Binding],
) -> Result<Value, Status> {
    let actor = access::actor();
    if !sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(SELECT FROM installations WHERE id=$1 AND actor=$2
        AND actor NOT IN ('','public') AND paired AND expires_at>now() AND owner_id=$3)",
    )
    .bind(installation)
    .bind(&actor)
    .bind(OWNER)
    .fetch_one(db)
    .await
    .map_err(internal)?
    {
        return Err(Status::permission_denied("Device not enrolled"));
    }
    let id = p["id"].as_str().filter(|s| !s.is_empty() && s.len() <= 128);
    match action {
        "intents" | "intents-approve" => {
            return crate::intents::manage(db, installation, action, p).await;
        }
        "list" => {
            let rows: Vec<Value> = sqlx::query_scalar(
                "SELECT definition FROM notification_rules WHERE installation_id=$1
                 AND paused IS DISTINCT FROM 'expired' ORDER BY id",
            )
            .bind(installation)
            .fetch_all(db)
            .await
            .map_err(internal)?;
            return Ok(json!({"rules":rows}));
        }
        "unsubscribe" => {
            if p.get("id").is_some() && id.is_none() {
                return Err(invalid());
            }
            sqlx::query("DELETE FROM notification_rules WHERE installation_id=$1 AND ($2::text IS NULL OR id=$2)").bind(installation).bind(id).execute(db).await.map_err(internal)?;
        }
        "proposal" | "subscribe" => {
            let ApprovedInstallation {
                mut tx,
                build,
                version,
                destinations,
                ..
            } = approved_installation(db, installation, &actor).await?;
            let approval: Option<(Value, Uuid, String, String, Option<Value>)> = if action
                == "subscribe"
            {
                let challenge = serde_json::from_value::<Uuid>(p["challenge"].clone())
                    .map_err(|_| invalid())?;
                Some(sqlx::query_as("DELETE FROM notification_proposals WHERE installation_id=$1 AND actor=$2
                    AND challenge=$3 AND expires_at>now() RETURNING definition,build_id,purpose,connection_id,target")
                    .bind(installation).bind(&actor).bind(challenge).fetch_optional(&mut *tx).await.map_err(internal)?
                    .ok_or_else(||Status::permission_denied("Review the notification rule again"))?)
            } else {
                None
            };
            let p = approval.as_ref().map_or(p, |a| a.0.clone());
            let id = p["id"].as_str().filter(|s| !s.is_empty() && s.len() <= 128);
            let id = id.ok_or_else(invalid)?;
            let b = binding(bindings, &p)?;
            let n = &p["notification"];
            if p.to_string().len() > 16384
                || !n["title"].as_str().is_some_and(|s| !s.trim().is_empty())
                || n.get("url").is_some_and(|v| !v.as_str().is_some_and(local))
            {
                return Err(invalid());
            }
            let purpose = version["access"]["purposes"][&b.alias]
                .as_str()
                .filter(|s| !s.trim().is_empty())
                .ok_or_else(invalid)?;
            if binding(&launch::bindings(&version)?, &p)? != b {
                return Err(invalid());
            }
            let target: Option<Value> = if b.connection_id == "artifacts" {
                None
            } else {
                Some(sqlx::query_scalar("SELECT jsonb_build_array(body->'endpoint',body->'auth',body->'requestedScopes')
                    FROM documents WHERE owner_id=$1 AND kind='connection' AND id::text=$2
                    AND can_access(principal,acl,$3,'view') FOR SHARE")
                    .bind(OWNER).bind(&b.connection_id).bind(&actor).fetch_optional(&mut *tx).await.map_err(internal)?.ok_or_else(invalid)?)
            };
            if let Some(target) = &target
                && destinations[&b.alias]
                    != json!({"endpoint":target[0],"auth":target[1],"requestedScopes":target[2]})
            {
                return Err(Status::permission_denied(
                    "Review the new connection destination",
                ));
            }
            let Some((_, approved_build, approved_purpose, connection, approved_target)) = approval
            else {
                let challenge:Uuid=sqlx::query_scalar("INSERT INTO notification_proposals
                    (installation_id,actor,build_id,definition,purpose,connection_id,target) VALUES ($1,$2,$3,$4,$5,$6,$7)
                    ON CONFLICT (installation_id) DO UPDATE SET actor=excluded.actor,build_id=excluded.build_id,
                    challenge=excluded.challenge,definition=excluded.definition,purpose=excluded.purpose,
                    connection_id=excluded.connection_id,target=excluded.target,expires_at=excluded.expires_at RETURNING challenge")
                    .bind(installation).bind(&actor).bind(build).bind(&p).bind(purpose).bind(&b.connection_id)
                    .bind(&target).fetch_one(&mut *tx).await.map_err(internal)?;
                tx.commit().await.map_err(internal)?;
                return Ok(
                    json!({"challenge":challenge,"actor":actor,"purpose":purpose,"connection":b.connection_id,
                    "target":target,"definition":p}),
                );
            };
            if build != approved_build
                || purpose != approved_purpose
                || b.connection_id != connection
                || target != approved_target
            {
                return Err(Status::permission_denied(
                    "Notification access changed. Review the rule again",
                ));
            }
            sqlx::query("DELETE FROM notification_rules WHERE installation_id=$1 AND id=$2")
                .bind(installation)
                .bind(id)
                .execute(&mut *tx)
                .await
                .map_err(internal)?;
            sqlx::query("INSERT INTO notification_rules(installation_id,id,server,connection_id,definition,cursor,purpose,target)
              VALUES($1,$2,$3,$4,$5,CASE WHEN $4='artifacts' THEN (SELECT coalesce(max(seq),0)::text FROM store_events) END,$6,$7)")
              .bind(installation).bind(id).bind(&b.alias).bind(&b.connection_id).bind(&p).bind(purpose).bind(&target).execute(&mut *tx).await.map_err(internal)?;
            let rule:Value=sqlx::query_scalar("SELECT to_jsonb(r) FROM notification_authority r WHERE installation_id=$1 AND id=$2")
                .bind(installation).bind(id).fetch_one(&mut *tx).await.map_err(internal)?;
            if pause(&rule).is_some() {
                return Err(Status::permission_denied("Notification access unavailable"));
            }
            tx.commit().await.map_err(internal)?;
        }
        _ => return Err(invalid()),
    }
    Ok(json!({}))
}

fn incompatible(rule: &Value, version: &Value) -> Option<&'static str> {
    let p = &rule["definition"];
    let Some(alias) = p["server"].as_str() else {
        return Some("removed");
    };
    if !crate::pwa::device_features(version)
        || !launch::bindings(version).is_ok_and(|bindings| {
            binding(&bindings, p).is_ok_and(|b| b.connection_id == rule["connection_id"])
        })
    {
        return Some("removed");
    }
    if rule["purpose"]
        .as_str()
        .is_none_or(|s| s.trim().is_empty() || version["access"]["purposes"][alias] != s)
    {
        return Some("review");
    }
    None
}

fn pause(rule: &Value) -> Option<&'static str> {
    if rule["paused"] == "expired" {
        return Some("expired");
    }
    if rule["visible"] != true {
        return Some("revoked");
    }
    if let Some(reason) = incompatible(rule, &rule["version"]) {
        return Some(reason);
    }
    if rule["connection_id"] == "artifacts" {
        if rule["definition"]["event"]["arguments"]["storeId"].is_string() {
            if rule["store_present"] != true {
                return Some("removed");
            }
            // This checks for a possible audience. Each event still needs its
            // own current item and parent visibility checks at enqueue and send.
            if rule["store_readable"] != true {
                return Some("revoked");
            }
        }
    } else {
        if rule["present"] != true {
            return Some("removed");
        }
        if rule["shared"] != true {
            return Some("revoked");
        }
        if rule["target"] != rule["destination"] {
            return Some("review");
        }
        if rule["connected"] != true {
            return Some("reconnect");
        }
    }
    None
}

pub async fn permitted(db: &PgPool, installation: Uuid, id: &str) -> anyhow::Result<bool> {
    let row: Option<Value> = sqlx::query_scalar(
        "SELECT to_jsonb(r) FROM notification_authority r
        WHERE owner_id=$1 AND installation_id=$2 AND id=$3 AND paused IS NULL AND actor=$4",
    )
    .bind(OWNER)
    .bind(installation)
    .bind(id)
    .bind(access::actor())
    .fetch_optional(db)
    .await?;
    Ok(row.is_some_and(|r| pause(&r).is_none()))
}

pub fn routes(db: PgPool) -> Router {
    Router::new()
        .route("/notifications/status", get(status))
        .route("/notifications/impact/{artifact}/{version}", get(impact))
        .with_state(db)
}

type Api = Result<Json<Value>, StatusCode>;

pub(crate) async fn status(State(db): State<PgPool>) -> Api {
    let rules = sqlx::query_as::<_, (String, Value, bool)>(
        "SELECT i.origin,to_jsonb(r),s.installation_id IS NOT NULL
        FROM notification_authority r JOIN installations i ON i.id=r.installation_id
        LEFT JOIN push_subscriptions s USING(installation_id)
        WHERE r.owner_id=$1 AND r.actor=$2 ORDER BY i.origin",
    )
    .bind(OWNER)
    .bind(access::actor())
    .fetch_all(&db)
    .await
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let mut warnings = std::collections::BTreeSet::new();
    for (origin, rule, enrolled) in rules {
        let message = match pause(&rule) {
            Some("expired") => {
                "This device's push subscription expired. Subscribe to this rule again."
            }
            Some("removed") => "This version no longer supports a notification rule.",
            Some("review") => {
                "Review the changed notification purpose or destination and subscribe again."
            }
            Some("reconnect") => "Reconnect your account to resume notifications.",
            Some(_) => "Notification access was revoked.",
            None if !enrolled => "Enable notifications again on this device.",
            None => continue,
        };
        warnings.insert(format!("{origin}: {message}"));
    }
    Ok(Json(json!({"warnings":warnings})))
}

pub(crate) async fn impact(
    State(db): State<PgPool>,
    Path((artifact, version)): Path<(Uuid, i32)>,
) -> Api {
    access::allowed(&db, "artifact", artifact, "edit")
        .await
        .map_err(|_| StatusCode::FORBIDDEN)?;
    if version < 1 {
        return Err(StatusCode::BAD_REQUEST);
    }
    let candidate = sqlx::query_scalar::<_, Option<Value>>(
        "SELECT body->'versions'->($3::int-1) FROM documents
        WHERE owner_id=$1 AND kind='artifact' AND id=$2",
    )
    .bind(OWNER)
    .bind(artifact)
    .bind(version)
    .fetch_optional(&db)
    .await
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
    .flatten()
    .ok_or(StatusCode::NOT_FOUND)?;
    let rules=sqlx::query_scalar::<_,Value>("SELECT to_jsonb(r) FROM notification_authority r
        JOIN push_subscriptions USING(installation_id) WHERE owner_id=$1 AND artifact_id=$2 AND paused IS NULL")
        .bind(OWNER).bind(artifact).fetch_all(&db).await.map_err(|_|StatusCode::INTERNAL_SERVER_ERROR)?;
    let mut warnings = std::collections::BTreeSet::new();
    for rule in rules {
        if pause(&rule).is_none()
            && let Some(reason) = incompatible(&rule, &candidate)
        {
            warnings.insert(if reason == "removed" {
                "Promotion will pause notifications that lose their event binding."
            } else {
                "Promotion will pause notifications until users review the new purpose."
            });
        }
    }
    Ok(Json(json!({"warnings":warnings})))
}

// Compare-and-swap each generation and enqueue one notice per affected device
// in the same statement, including when multiple rules change together.
pub(crate) async fn reconcile(db: &PgPool) -> anyhow::Result<()> {
    let rules = sqlx::query_scalar::<_, Value>(
        "SELECT to_jsonb(r) FROM notification_authority r WHERE owner_id=$1",
    )
    .bind(OWNER)
    .fetch_all(db)
    .await?;
    let mut changes = Vec::new();
    for rule in rules {
        let reason = pause(&rule);
        if reason != rule["paused"].as_str() {
            changes.push(json!({"device":rule["installation_id"],"id":rule["id"],"generation":rule["generation"],"reason":reason}));
        }
    }
    if changes.is_empty() {
        return Ok(());
    }
    sqlx::query("WITH changed AS (
        UPDATE notification_rules r SET paused=c.reason,updated_at=clock_timestamp(),
            cursor=CASE WHEN r.connection_id='artifacts' THEN (SELECT coalesce(max(seq),0)::text FROM store_events) END
        FROM jsonb_to_recordset($1) c(device uuid,id text,generation text,reason text)
        WHERE r.installation_id=c.device AND r.id=c.id AND r.updated_at::text=c.generation
        RETURNING r.installation_id,r.id,r.updated_at,r.paused
    ), devices AS (
        SELECT installation_id,sha256(convert_to(jsonb_agg(jsonb_build_array(id,updated_at) ORDER BY id)::text,'UTF8')) AS digest
        FROM changed WHERE paused IS NOT NULL GROUP BY installation_id
    )
        INSERT INTO notification_deliveries(installation_id,dedup,binding,actor,enrollment)
        SELECT i.id,d.digest,d.digest,i.actor,s.revision FROM devices d JOIN installations i ON i.id=d.installation_id
        JOIN push_subscriptions s USING(installation_id) WHERE i.paired AND i.expires_at>now()
        ON CONFLICT DO NOTHING")
        .bind(Value::Array(changes)).execute(db).await?;
    Ok(())
}

pub(crate) fn local(s: &str) -> bool {
    s.starts_with('/')
        && !s.starts_with("//")
        && !s.contains('\\')
        && !s.chars().any(char::is_control)
}
fn render(mut s: &str, event: &Value, limit: usize) -> String {
    let mut out = String::new();
    while let Some((text, tail)) = s.split_once("{{") {
        let Some((key, rest)) = tail.split_once("}}") else {
            break;
        };
        out.push_str(text);
        let v = key.trim().split('.').fold(event, |v, k| &v[k]);
        match v {
            Value::String(value) => out.extend(value.chars().take(limit)),
            Value::Number(_) | Value::Bool(_) => out.push_str(&v.to_string()),
            _ => {}
        }
        s = rest;
        if out.len() >= limit {
            break;
        }
    }
    out.extend(s.chars().take(limit));
    out.retain(|c| !c.is_control() || matches!(c, '\n' | '\t'));
    let end = out.floor_char_boundary(limit);
    out.truncate(end);
    out
}

pub async fn deliver(
    db: &PgPool,
    installation: Uuid,
    id: &str,
    definition: &Value,
    generation: &str,
    event: &Value,
    dedup: &str,
) -> anyhow::Result<()> {
    let n = &definition["notification"];
    let text = |key: &str, limit| render(n[key].as_str().unwrap_or_default(), event, limit);
    let url = text("url", 512);
    let payload = json!({"title":text("title",192),"body":text("body",1024),"tag":text("tag",128),"url":if local(&url){&url}else{"/"}});
    push::enqueue(db, installation, id, generation, dedup, &payload).await
}

async fn tick(db: &PgPool) -> anyhow::Result<()> {
    reconcile(db).await?;
    let rules:Vec<(Uuid,String,Value,String,String,String)>=sqlx::query_as("SELECT r.installation_id,r.id,r.definition,r.cursor,r.updated_at::text,i.actor
        FROM notification_rules r JOIN installations i ON i.id=r.installation_id JOIN push_subscriptions USING(installation_id)
        WHERE r.connection_id='artifacts' AND r.paused IS NULL AND i.owner_id=$1 AND i.paired AND i.expires_at>now()
        AND i.actor NOT IN ('','public')").bind(OWNER).fetch_all(db).await?;
    for (installation, id, p, cursor, version, actor) in rules {
        let rows:Vec<(i64,Value)>=sqlx::query_as("SELECT seq,event FROM store_events WHERE owner_id=$1 AND seq>$2 ORDER BY seq LIMIT 256")
            .bind(OWNER).bind(cursor.parse::<i64>()?).fetch_all(db).await?;
        let Some((through, _)) = rows.last() else {
            continue;
        };
        let filter = &p["event"];
        let mut failed = false;
        for (seq, event) in &rows {
            if events::matches(
                event,
                filter["name"].as_str().unwrap_or_default(),
                &filter["arguments"],
            ) && access::as_actor(actor.clone(), permitted(db, installation, &id)).await?
                && stores::event_allowed(db, &actor, event).await
                && deliver(db, installation, &id, &p, &version, event, &seq.to_string())
                    .await
                    .is_err()
            {
                failed = true;
                break;
            }
        }
        if !failed {
            sqlx::query("UPDATE notification_rules SET cursor=$1 WHERE installation_id=$2 AND id=$3 AND updated_at::text=$4 AND cursor=$5")
                .bind(through.to_string()).bind(installation).bind(id).bind(version).bind(cursor).execute(db).await?;
        }
    }
    Ok(())
}

pub async fn run(db: PgPool) {
    tokio::spawn(crate::intents::run(db.clone()));
    let mut cleanup = tokio::time::interval(std::time::Duration::from_secs(600));
    loop {
        tokio::select! {
            _=cleanup.tick()=>{
                for sql in ["DELETE FROM installations WHERE expires_at<=now()","DELETE FROM store_events WHERE created_at<now()-interval '30 days'"]{
                    if let Err(e)=sqlx::query(sql).execute(&db).await{eprintln!("retention: {e}")}
                }
            }
            _=tokio::time::sleep(std::time::Duration::from_secs(1))=>if let Err(e)=tick(&db).await{eprintln!("notification rules: {e}")}
        }
    }
}

#[test]
fn promotions_only_pause_affected_rules() {
    let binding = Binding {
        alias: "orders".into(),
        connection_id: Uuid::new_v4().to_string(),
        operations: vec![crate::rpc::BridgeOperation::StreamEvents as i32],
        ..Default::default()
    };
    let mut rule = json!({
        "definition":{"server":"orders","event":{"name":"shipped"}},
        "connection_id":binding.connection_id,"purpose":"Shipping updates",
        "target":["example","dcr",[]],"destination":["example","dcr",[]],
        "visible":true,"shared":true,"present":true,"connected":true,
        "version":{"pwa":{"enabled":true},"bindings":[binding],
            "access":{"purposes":{"orders":"Shipping updates"}}}
    });
    let prior = access::manifest(&rule["version"]);
    rule["version"]["access"]["publicAccess"] = json!([]);
    assert_ne!(prior, access::manifest(&rule["version"]));
    assert_eq!(pause(&rule), None);
    for (field, reason) in [
        ("visible", "revoked"),
        ("shared", "revoked"),
        ("connected", "reconnect"),
        ("present", "removed"),
    ] {
        rule[field] = json!(false);
        assert_eq!(pause(&rule), Some(reason));
        rule[field] = json!(true);
        assert_eq!(pause(&rule), None);
    }
    rule["destination"][0] = json!("different");
    assert_eq!(pause(&rule), Some("review"));
    rule["destination"] = rule["target"].clone();
    rule["version"]["access"]["purposes"]["orders"] = json!("Advertising");
    assert_eq!(pause(&rule), Some("review"));
    rule["version"]["bindings"][0]["operations"] = json!([]);
    assert_eq!(pause(&rule), Some("removed"));
}

#[test]
fn template_values_are_literal_and_clicks_local() {
    let event = json!({"after":{"title":"{{secret}}"},"secret":"oops","id":"/elsewhere"});
    assert_eq!(
        render("New: {{after.title}}", &event, 64),
        "New: {{secret}}"
    );
    assert!(!local(&render("/{{id}}", &event, 128)));
    assert!(!local("/\\elsewhere"));
}
