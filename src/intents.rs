mod authority;
mod schedule;
#[cfg(test)]
mod tests;
mod worker;

use crate::{OWNER, access, internal};
use serde_json::{Value, json};
use sqlx::{PgConnection, PgPool, Row};
use tonic::Status;
use uuid::Uuid;
pub(crate) use worker::{permitted, run};

type Result<T> = std::result::Result<T, Status>;

fn invalid() -> Status {
    Status::invalid_argument("Invalid reminder")
}
fn denied() -> Status {
    Status::permission_denied("Reminder access changed. Review this reminder again.")
}
fn conflict() -> Status {
    Status::aborted("Reminder changed. Refresh and try again.")
}

fn only(v: &Value, allowed: &[&str]) -> Result<()> {
    if v.as_object()
        .is_none_or(|m| m.keys().any(|k| !allowed.contains(&k.as_str())))
    {
        return Err(invalid());
    }
    Ok(())
}
fn identifier(v: &Value) -> Result<&str> {
    v.as_str()
        .filter(|s| !s.trim().is_empty() && s.len() <= 128 && !s.chars().any(char::is_control))
        .ok_or_else(invalid)
}

fn local(url: &str) -> bool {
    if !crate::rules::local(url) {
        return false;
    }
    let path = url.split(['?', '#']).next().unwrap_or_default();
    let root = path[1..].split('/').next().unwrap_or_default();
    !matches!(root, "_pwa" | "builds")
        && !root.contains('%')
        && url::Url::parse(&format!("https://example.org{url}")).is_ok_and(|parsed| {
            !parsed
                .query_pairs()
                .any(|(key, _)| matches!(key.as_ref(), "__build" | "__frame"))
        })
        && !path.split('/').any(|part| {
            matches!(
                part.to_ascii_lowercase().replace("%2e", ".").as_str(),
                "." | ".."
            )
        })
}

fn validate(def: &Value) -> Result<()> {
    only(
        def,
        &[
            "id",
            "server",
            "task",
            "trigger",
            "action",
            "endAt",
            "limit",
            "quietHours",
            "exceptions",
        ],
    )?;
    identifier(&def["id"])?;
    if let Some(alias) = def.get("server") {
        identifier(alias)?;
    }
    if let Some(limit) = def.get("limit")
        && !limit.as_i64().is_some_and(|n| (1..=100_000).contains(&n))
    {
        return Err(invalid());
    }
    only(&def["action"], &["notify"])?;
    let n = &def["action"]["notify"];
    only(n, &["title", "body", "url", "tag"])?;
    for (key, size) in [("title", 192), ("body", 1024), ("tag", 128), ("url", 512)] {
        if let Some(value) = n.get(key)
            && !value.as_str().is_some_and(|s| s.len() <= size)
        {
            return Err(invalid());
        }
    }
    if !n["title"].as_str().is_some_and(|s| !s.trim().is_empty())
        || n["url"].as_str().is_some_and(|s| !local(s))
    {
        return Err(invalid());
    }
    Ok(())
}

async fn clock(db: &mut PgConnection) -> Result<i64> {
    sqlx::query_scalar("SELECT floor(extract(epoch FROM clock_timestamp())*1000)::bigint")
        .fetch_one(db)
        .await
        .map_err(internal)
}

async fn items(
    db: &mut PgConnection,
    installation: Uuid,
    actor: &str,
    artifact: Uuid,
    id: Option<&str>,
) -> Result<Value> {
    let rows:Vec<Value>=sqlx::query_scalar("SELECT jsonb_build_object('id',t.id,'definition',t.definition,
        'revision',t.revision,'status',t.status,'pauseReason',t.pause_reason,
        'nextAt',CASE WHEN t.status='active' THEN coalesce(t.snooze_ms,t.next_ms,(SELECT min(w.due_ms) FROM intent_waits w WHERE w.intent=t.key)) END,
        'remainingMs',t.remaining_ms,'lastOutcome',t.last_outcome,'count',t.count,
        'deliveryEnabled',EXISTS(SELECT FROM intent_devices e JOIN push_subscriptions s USING(installation_id)
            WHERE e.installation_id=$1 AND e.intent=t.key AND e.enrollment=s.revision))
        FROM intents t WHERE owner_id=$2 AND actor=$3 AND artifact_id=$4 AND ($5::text IS NULL OR id=$5)
        ORDER BY updated_at DESC,id LIMIT 512")
        .bind(installation).bind(OWNER).bind(actor).bind(artifact).bind(id).fetch_all(db).await.map_err(internal)?;
    if id.is_some() {
        rows.into_iter()
            .next()
            .ok_or_else(|| Status::not_found("Reminder not found"))
    } else {
        Ok(Value::Array(rows))
    }
}

async fn history(db: &mut PgConnection, actor: &str, artifact: Uuid, id: &str) -> Result<Value> {
    let rows:Vec<Value>=sqlx::query_scalar("SELECT jsonb_build_object('revision',o.revision,
        'scheduledAt',o.scheduled_ms,'outcome',o.outcome,
        'receipts',coalesce((SELECT jsonb_agg(jsonb_build_object('status',d.status,'attempts',d.attempts,
        'claimed',d.claimed_at IS NOT NULL)) FROM notification_deliveries d WHERE d.occurrence=o.id),'[]'))
        FROM intent_occurrences o JOIN intents t ON o.intent=t.key
        WHERE t.owner_id=$1 AND t.actor=$2 AND t.artifact_id=$3 AND t.id=$4
        ORDER BY o.created_at DESC,o.id LIMIT 100")
        .bind(OWNER).bind(actor).bind(artifact).bind(id).fetch_all(db).await.map_err(internal)?;
    Ok(Value::Array(rows))
}

async fn preview(
    db: &mut PgConnection,
    def: &Value,
    now: i64,
    mut next: Option<i64>,
) -> Result<Value> {
    let mut dates = Vec::new();
    let mut skipped = Vec::new();
    for _ in 0..32 {
        let Some(at) = next else { break };
        if schedule::expired(def, at)? {
            break;
        }
        if schedule::quiet(db, def, at).await? {
            skipped.push(at)
        } else {
            dates.push(at);
        }
        if dates.len() >= def["limit"].as_u64().unwrap_or(5).min(5) as usize {
            break;
        }
        next = schedule::following(db, &def["trigger"], at, at).await?;
    }
    Ok(
        json!({"occurrences":dates,"skipped":skipped,"serverTime":now,
        "nonexistentLocalTime":"skip","repeatedLocalTime":"first","graceMs":schedule::GRACE}),
    )
}

pub async fn manage(db: &PgPool, installation: Uuid, route: &str, body: Value) -> Result<Value> {
    if body.to_string().len() > 16_384 {
        return Err(invalid());
    }
    let actor = access::actor();
    // Store policy checks need their own connection. Check the frozen proposal
    // before taking locks, then compare it with the current definition below.
    let approval = if route == "intents-approve" {
        let challenge: Uuid =
            serde_json::from_value(body["challenge"].clone()).map_err(|_| invalid())?;
        let proposal: Value = sqlx::query_scalar(
            "SELECT definition FROM intent_proposals
            WHERE installation_id=$1 AND actor=$2 AND challenge=$3 AND expires_at>now()",
        )
        .bind(installation)
        .bind(&actor)
        .bind(challenge)
        .fetch_optional(db)
        .await
        .map_err(internal)?
        .ok_or_else(denied)?;
        authority::conditions(db, &actor, &proposal).await?;
        Some((challenge, proposal))
    } else {
        None
    };
    let crate::rules::ApprovedInstallation {
        mut tx,
        artifact,
        build,
        version,
        ..
    } = crate::rules::approved_installation(db, installation, &actor).await?;
    // Serialize task approvals and event cursors with committed store transitions.
    // Acquire this lock before locking proposals or intent rows.
    if let Some((_, definition)) = &approval
        && (definition.get("task").is_some() || definition["trigger"].get("event").is_some())
    {
        sqlx::query("SELECT pg_advisory_xact_lock(7419005)")
            .execute(&mut *tx)
            .await
            .map_err(internal)?;
    }
    let (p, approved) = if let Some((challenge, proposal)) = approval {
        let (p,purpose):(Value,String)=sqlx::query_as("DELETE FROM intent_proposals
            WHERE installation_id=$1 AND actor=$2 AND challenge=$3 AND build_id=$4 AND expires_at>now()
            RETURNING request,purpose").bind(installation).bind(&actor).bind(challenge).bind(build)
            .fetch_optional(&mut *tx).await.map_err(internal)?.ok_or_else(denied)?;
        (p, Some((challenge, purpose, proposal)))
    } else {
        (body, None)
    };
    only(&p, &["op", "definition", "id", "after", "revision"])?;
    let op = p["op"].as_str().ok_or_else(invalid)?;
    if op == "list" {
        return items(&mut tx, installation, &actor, artifact, None).await;
    }
    let replaces = matches!(op, "create" | "update" | "preview");
    let id = identifier(if replaces {
        &p["definition"]["id"]
    } else {
        &p["id"]
    })?;
    match op {
        "inspect" => return items(&mut tx, installation, &actor, artifact, Some(id)).await,
        "history" => return history(&mut tx, &actor, artifact, id).await,
        "create" | "update" | "preview" | "resume" | "snooze" | "pause" | "cancel"
        | "enableDelivery" | "disableDelivery" => (),
        _ => return Err(invalid()),
    }
    let mut key = Uuid::new_v4();
    let mut old = Value::Null;
    let mut prior_purpose = None;
    if !matches!(op, "preview" | "create") {
        let revision = p["revision"]
            .as_i64()
            .and_then(|n| i32::try_from(n).ok())
            .ok_or_else(invalid)?;
        let row = sqlx::query(
            "SELECT key,definition,status,count,purpose FROM intents
            WHERE owner_id=$1 AND actor=$2 AND artifact_id=$3 AND id=$4 AND revision=$5 FOR UPDATE",
        )
        .bind(OWNER)
        .bind(&actor)
        .bind(artifact)
        .bind(id)
        .bind(revision)
        .fetch_optional(&mut *tx)
        .await
        .map_err(internal)?
        .ok_or_else(conflict)?;
        key = row.get("key");
        old = row.get("definition");
        prior_purpose = Some(row.get::<String, _>("purpose"));
        let state: &str = row.get("status");
        if (op == "pause" && state != "active")
            || (op == "resume" && state != "paused")
            || (op == "snooze"
                && (!matches!(state, "active" | "finished")
                    || old["limit"]
                        .as_i64()
                        .is_some_and(|limit| i64::from(row.get::<i32, _>("count")) >= limit)))
            || (state == "cancelled" && !matches!(op, "update" | "disableDelivery"))
        {
            return Err(conflict());
        }
    }
    let def = if replaces { &p["definition"] } else { &old };
    let now = clock(&mut tx).await?;
    let mut next = None;
    if replaces {
        validate(def)?;
        next = schedule::first(&mut tx, def, now).await?;
        if op == "preview" {
            authority::purpose(&version, def)?;
            return preview(&mut tx, def, now, next).await;
        }
    }
    let snooze = if op == "snooze" {
        if def["trigger"].get("event").is_some() {
            return Err(invalid());
        }
        Some(schedule::duration(&p["after"])?)
    } else {
        None
    };
    let mut grant = None;
    if !matches!(op, "pause" | "cancel" | "disableDelivery") {
        let purpose = authority::purpose(&version, def)?;
        if !replaces && prior_purpose.as_deref() != Some(purpose) {
            return Err(Status::failed_precondition(
                "Update the reminder for the new purpose",
            ));
        }
        if let Some((challenge, confirmed, proposal)) = approved {
            if confirmed != purpose || proposal != *def {
                return Err(denied());
            }
            if schedule::expired(def, now + snooze.unwrap_or_default())? {
                return Err(invalid());
            }
            grant = Some((challenge, purpose));
        } else {
            let challenge:Uuid=sqlx::query_scalar("INSERT INTO intent_proposals(installation_id,actor,build_id,request,purpose,definition)
                VALUES($1,$2,$3,$4,$5,$6) ON CONFLICT (installation_id) DO UPDATE SET actor=excluded.actor,
                build_id=excluded.build_id,request=excluded.request,purpose=excluded.purpose,
                definition=excluded.definition,challenge=excluded.challenge,expires_at=excluded.expires_at RETURNING challenge")
                .bind(installation).bind(&actor).bind(build).bind(&p).bind(purpose).bind(def).fetch_one(&mut *tx).await.map_err(internal)?;
            tx.commit().await.map_err(internal)?;
            return Ok(
                json!({"challenge":challenge,"actor":actor,"purpose":purpose,"definition":def}),
            );
        }
    }
    match op {
        "create" | "update" => {
            let (grant, purpose) = grant.ok_or_else(denied)?;
            let cursor = cursor(&mut tx, def).await?;
            if op == "create" {
                sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,231))")
                    .bind(&actor)
                    .execute(&mut *tx)
                    .await
                    .map_err(internal)?;
                if sqlx::query_scalar::<_, bool>(
                    "SELECT count(*)>=512 FROM intents WHERE owner_id=$1 AND actor=$2",
                )
                .bind(OWNER)
                .bind(&actor)
                .fetch_one(&mut *tx)
                .await
                .map_err(internal)?
                {
                    return Err(Status::resource_exhausted("Reminder limit reached"));
                }
                let inserted=sqlx::query("INSERT INTO intents(key,owner_id,actor,artifact_id,id,definition,purpose,grant_id,status,next_ms,cursor,last_outcome)
                    VALUES($1,$2,$3,$4,$5,$6,$7,$8,'active',$9,$10,'scheduled') ON CONFLICT DO NOTHING")
                    .bind(key).bind(OWNER).bind(&actor).bind(artifact).bind(id).bind(def).bind(purpose).bind(grant)
                    .bind(next).bind(cursor).execute(&mut *tx).await.map_err(internal)?;
                if inserted.rows_affected() != 1 {
                    return Err(conflict());
                }
            } else {
                sqlx::query("DELETE FROM intent_devices WHERE intent=$1")
                    .bind(key)
                    .execute(&mut *tx)
                    .await
                    .map_err(internal)?;
                sqlx::query("UPDATE intents SET definition=$2,purpose=$3,grant_id=$4,next_ms=$5,cursor=$6,
                    revision=revision+1,status='active',pause_reason=NULL,count=0,snooze_ms=NULL,remaining_ms=NULL,
                    last_outcome='scheduled',updated_at=now(),check_at=now() WHERE key=$1")
                    .bind(key).bind(def).bind(purpose).bind(grant).bind(next).bind(cursor).execute(&mut *tx).await.map_err(internal)?;
            }
        }
        "enableDelivery" => {
            let (grant, _) = grant.ok_or_else(denied)?;
            let result=sqlx::query("INSERT INTO intent_devices(intent,installation_id,enrollment,grant_id)
                SELECT $1,installation_id,revision,$3 FROM push_subscriptions WHERE installation_id=$2
                ON CONFLICT (intent,installation_id) DO UPDATE SET enrollment=excluded.enrollment,grant_id=excluded.grant_id")
                .bind(key).bind(installation).bind(grant).execute(&mut *tx).await.map_err(internal)?;
            if result.rows_affected() != 1 {
                return Err(Status::failed_precondition("Enable Web Push first"));
            }
        }
        "disableDelivery" => {
            sqlx::query("DELETE FROM intent_devices WHERE intent=$1 AND installation_id=$2")
                .bind(key)
                .bind(installation)
                .execute(&mut *tx)
                .await
                .map_err(internal)?;
        }
        "cancel" | "pause" => {
            let pause = op == "pause";
            sqlx::query("UPDATE intents SET revision=revision+1,updated_at=now(),status=$2,last_outcome=$2,
                pause_reason=CASE WHEN $3 THEN 'user' END,
                remaining_ms=CASE WHEN $3 AND (snooze_ms IS NOT NULL OR definition->'trigger' ? 'after')
                    THEN greatest(0,coalesce(snooze_ms,next_ms)-$4) END WHERE key=$1")
                .bind(key).bind(if pause{"paused"}else{"cancelled"}).bind(pause).bind(now)
                .execute(&mut *tx).await.map_err(internal)?;
        }
        "resume" | "snooze" => {
            let (grant, purpose) = grant.ok_or_else(denied)?;
            let cursor = cursor(&mut tx, def).await?;
            sqlx::query("UPDATE intents SET revision=revision+1,status='active',pause_reason=NULL,
                snooze_ms=CASE WHEN $2::bigint IS NOT NULL THEN $3+$2 WHEN remaining_ms IS NOT NULL AND snooze_ms IS NOT NULL THEN $3+remaining_ms ELSE snooze_ms END,
                next_ms=CASE WHEN snooze_ms IS NULL AND remaining_ms IS NOT NULL THEN $3+remaining_ms ELSE next_ms END,
                remaining_ms=NULL,cursor=$4,grant_id=$5,purpose=$6,last_outcome='scheduled',updated_at=now(),check_at=now() WHERE key=$1")
                .bind(key).bind(snooze).bind(now).bind(cursor).bind(grant).bind(purpose).execute(&mut *tx).await.map_err(internal)?;
        }
        _ => return Err(invalid()),
    }
    let result = items(&mut tx, installation, &actor, artifact, Some(id)).await?;
    tx.commit().await.map_err(internal)?;
    Ok(result)
}

async fn cursor(db: &mut PgConnection, def: &Value) -> Result<Option<i64>> {
    if def["trigger"].get("event").is_none() {
        return Ok(None);
    }
    sqlx::query_scalar("SELECT greatest(coalesce(max(seq),0),coalesce((SELECT seq FROM store_event_floors WHERE owner_id=$1),0))
        FROM store_events WHERE owner_id=$1").bind(OWNER).fetch_one(db).await.map(Some).map_err(internal)
}
