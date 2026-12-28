//! Links one person's agent session to an artifact they can edit, so what they send from
//! the page reaches that session and the session can show them a page.
//!
//! Artifact code never reads any of this. Only the signed-in person's own messages count.
use crate::{
    OWNER, Storage, access,
    bridge::Messages,
    events::{Cursors, HEARTBEAT},
    internal,
};
use futures::Stream;
use serde_json::{Value, json};
use sqlx::PgPool;
use tokio::time::{Duration, Instant, sleep_until, timeout};
use tonic::Status;
use uuid::Uuid;

#[cfg(test)]
mod tests;

pub const EVENT: &str = "session.message";
/// Holds the insert order, so a cursor never passes a message that commits late.
const LOCK: i64 = 7_419_027;
const MAX_WAITING: i64 = 50;

pub fn event() -> Value {
    let text = json!({"type":"string"});
    json!({
        "name":EVENT,
        "description":"Text the signed-in person sent from an artifact linked to this session. Answer it with answer_message.",
        "delivery":["push"],
        "inputSchema":{
            "type":"object","additionalProperties":false,"required":["sessionId"],
            "properties":{"sessionId":{"type":"string","description":"The session given to link_session."}}
        },
        "payloadSchema":{
            "type":"object","required":["id","title","text","artifactId","route"],
            "properties":{
                "id":text,"title":text,"text":text,"artifactId":text,"route":text,
                "about":{"type":"string","description":"What the person was looking at."},
                "url":text,"version":{"type":"integer"}
            }
        }
    })
}

fn bounded(value: &Value, limit: usize, what: &str) -> Result<Option<String>, Status> {
    let Some(text) = value.as_str().map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    if text.chars().count() > limit {
        return Err(Status::invalid_argument(format!(
            "Keep {what} under {limit} characters"
        )));
    }
    Ok(Some(text.to_owned()))
}

pub fn route(raw: &Value) -> Result<String, Status> {
    raw.as_str()
        .filter(|r| {
            r.starts_with('/')
                && !r.starts_with("//")
                && r.len() <= 2000
                && !r.contains(['\\', '\t', '\r', '\n'])
                && !r.split('#').next().unwrap_or_default().contains('?')
        })
        .map(str::to_owned)
        .ok_or_else(|| Status::invalid_argument("Expected an artifact route such as /tasks/1"))
}

async fn announce(db: impl sqlx::PgExecutor<'_>, artifact: Uuid) -> Result<(), Status> {
    sqlx::query("SELECT pg_notify('artifact_resources','sessions/' || $1::text)")
        .bind(artifact)
        .execute(db)
        .await
        .map_err(internal)?;
    Ok(())
}

async fn address(db: &PgPool, artifact: Uuid) -> Result<(String, Option<String>), Status> {
    sqlx::query_as(
        "SELECT coalesce(d.body->'versions'->(b.version-1)->>'title', d.body->'versions'->-1->>'title', 'Artifact'),
                CASE WHEN b.id IS NOT NULL THEN o.origin END
         FROM documents d LEFT JOIN origins o ON o.id=d.origin_id
         LEFT JOIN promotions p ON p.artifact_id=d.id LEFT JOIN builds b ON b.id=p.active
         WHERE d.owner_id=$1 AND d.kind='artifact' AND d.id=$2",
    )
    .bind(OWNER)
    .bind(artifact)
    .fetch_optional(db)
    .await
    .map_err(internal)?
    .ok_or_else(|| Status::not_found("Artifact not found"))
}

/// The newest session wins. Whatever is still unanswered comes back here, not as events.
pub async fn link(
    db: &PgPool,
    artifact: Uuid,
    session: &str,
    label: Option<&str>,
) -> Result<Value, Status> {
    access::allowed(db, "artifact", artifact, "edit").await?;
    if session.is_empty() || session.len() > 200 {
        return Err(Status::invalid_argument("A session ID is required"));
    }
    let label = bounded(&json!(label), 120, "the label")?;
    let (title, origin) = address(db, artifact).await?;
    let actor = access::actor();
    let mut tx = db.begin().await.map_err(internal)?;
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(LOCK)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    let previous: Option<String> =
        sqlx::query_scalar("SELECT session FROM session_links WHERE actor=$1 AND artifact_id=$2")
            .bind(&actor)
            .bind(artifact)
            .fetch_optional(&mut *tx)
            .await
            .map_err(internal)?;
    sqlx::query(
        "INSERT INTO session_links(actor,artifact_id,session,label) VALUES ($1,$2,$3,$4)
         ON CONFLICT (actor,artifact_id) DO UPDATE SET session=excluded.session,
            label=excluded.label, linked_at=now(),
            heard_at=CASE WHEN session_links.session=excluded.session THEN session_links.heard_at END",
    )
    .bind(&actor)
    .bind(artifact)
    .bind(session)
    .bind(&label)
    .execute(&mut *tx)
    .await
    .map_err(internal)?;
    let waiting: Vec<Value> = sqlx::query_scalar(
        "WITH taken AS (
            UPDATE session_messages SET session=$3, handed_over=true
            WHERE actor=$1 AND artifact_id=$2 AND answered_at IS NULL RETURNING *
         ) SELECT jsonb_strip_nulls(jsonb_build_object('id',id,'text',text,'about',about,
             'route',route,'version',version,'sentAt',created_at)) FROM taken ORDER BY seq",
    )
    .bind(&actor)
    .bind(artifact)
    .bind(session)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    announce(&mut *tx, artifact).await?;
    tx.commit().await.map_err(internal)?;
    Ok(json!({
        "artifactId":artifact, "title":title, "url":origin, "sessionId":session,
        "replaced":previous.filter(|p| p != session),
        "waiting":waiting,
        "receive":{"event":EVENT,"arguments":{"sessionId":session}},
    }))
}

pub async fn unlink(db: &PgPool, artifact: Uuid, session: Option<&str>) -> Result<Value, Status> {
    let actor = access::actor();
    let mut tx = db.begin().await.map_err(internal)?;
    let removed = sqlx::query(
        "DELETE FROM session_links WHERE actor=$1 AND artifact_id=$2 AND ($3::text IS NULL OR session=$3)",
    )
    .bind(&actor)
    .bind(artifact)
    .bind(session)
    .execute(&mut *tx)
    .await
    .map_err(internal)?
    .rows_affected();
    if removed > 0 {
        sqlx::query(
            "UPDATE session_messages SET session=NULL, handed_over=false
             WHERE actor=$1 AND artifact_id=$2 AND answered_at IS NULL",
        )
        .bind(&actor)
        .bind(artifact)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
        announce(&mut *tx, artifact).await?;
    }
    tx.commit().await.map_err(internal)?;
    Ok(json!({"unlinked":removed > 0}))
}

pub async fn list(db: &PgPool) -> Result<Value, Status> {
    let actor = access::actor();
    let links: Vec<Value> = sqlx::query_scalar(
        "SELECT jsonb_strip_nulls(jsonb_build_object('artifactId',l.artifact_id,'sessionId',l.session,
            'label',l.label,'linkedAt',l.linked_at,
            'listening',coalesce(l.heard_at > now()-interval '45 seconds',false),
            'unanswered',(SELECT count(*) FROM session_messages m WHERE m.actor=l.actor
                AND m.artifact_id=l.artifact_id AND m.answered_at IS NULL)))
         FROM session_links l WHERE l.actor=$1 ORDER BY l.linked_at DESC",
    )
    .bind(&actor)
    .fetch_all(db)
    .await
    .map_err(internal)?;
    let pages: Vec<Value> = sqlx::query_scalar(
        "SELECT jsonb_build_object('artifactId',artifact_id,'title',title,'route',route,'seenAt',seen_at)
         FROM open_pages WHERE actor=$1 AND seen_at > now()-interval '45 seconds' ORDER BY seen_at DESC LIMIT 50",
    )
    .bind(&actor)
    .fetch_all(db)
    .await
    .map_err(internal)?;
    Ok(json!({"links":links,"openPages":pages}))
}

pub async fn show(db: &PgPool, artifact: Uuid, to: &str) -> Result<Value, Status> {
    access::allowed(db, "artifact", artifact, "edit").await?;
    let to = route(&json!(to))?;
    let (_, origin) = address(db, artifact).await?;
    let moved = sqlx::query(
        "UPDATE open_pages SET goto=$3, moves=moves+1
         WHERE actor=$1 AND artifact_id=$2 AND seen_at > now()-interval '45 seconds'",
    )
    .bind(access::actor())
    .bind(artifact)
    .bind(&to)
    .execute(db)
    .await
    .map_err(internal)?
    .rows_affected();
    announce(db, artifact).await?;
    Ok(json!({"openPages":moved,"url":origin.map(|o| o + &to)}))
}

pub async fn answer(db: &PgPool, id: Uuid, reply: &str) -> Result<Value, Status> {
    let reply = bounded(&json!(reply), 2000, "the reply")?
        .ok_or_else(|| Status::invalid_argument("Write a short reply"))?;
    let artifact: Uuid = sqlx::query_scalar(
        "UPDATE session_messages SET reply=$3, answered_at=now()
         WHERE id=$1 AND actor=$2 AND answered_at IS NULL RETURNING artifact_id",
    )
    .bind(id)
    .bind(access::actor())
    .bind(reply)
    .fetch_optional(db)
    .await
    .map_err(internal)?
    .ok_or_else(|| Status::not_found("No unanswered message has this ID"))?;
    announce(db, artifact).await?;
    Ok(json!({"answered":true}))
}

/// Called for the person's own page after a click or key press there.
pub async fn send(db: &PgPool, artifact: Uuid, version: i32, p: &Value) -> Result<Value, Status> {
    access::allowed(db, "artifact", artifact, "edit").await?;
    let text = bounded(&p["text"], 4000, "the message")?
        .ok_or_else(|| Status::invalid_argument("Write a message first"))?;
    let about = bounded(&p["about"], 500, "the description")?;
    let route = route(&p["route"])?;
    let actor = access::actor();
    let mut tx = db.begin().await.map_err(internal)?;
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(LOCK)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    let waiting: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM session_messages WHERE actor=$1 AND artifact_id=$2 AND answered_at IS NULL",
    )
    .bind(&actor)
    .bind(artifact)
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;
    if waiting >= MAX_WAITING {
        return Err(Status::resource_exhausted(
            "Too many messages are still waiting for an answer",
        ));
    }
    let (seq, id, linked): (i64, Uuid, bool) = sqlx::query_as(
        "INSERT INTO session_messages(actor,artifact_id,session,text,about,route,version)
         VALUES ($1,$2,(SELECT session FROM session_links WHERE actor=$1 AND artifact_id=$2),$3,$4,$5,$6)
         RETURNING seq,id,session IS NOT NULL",
    )
    .bind(&actor)
    .bind(artifact)
    .bind(text)
    .bind(about)
    .bind(route)
    .bind(version)
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;
    // The row just written stays, so the highest position never falls behind a saved cursor.
    sqlx::query(
        "DELETE FROM session_messages WHERE created_at < now()-interval '30 days' AND seq < $1",
    )
    .bind(seq)
    .execute(&mut *tx)
    .await
    .map_err(internal)?;
    announce(&mut *tx, artifact).await?;
    tx.commit().await.map_err(internal)?;
    Ok(json!({"id":id,"linked":linked}))
}

struct Page {
    db: PgPool,
    id: Uuid,
}

impl Drop for Page {
    fn drop(&mut self) {
        let (db, id) = (self.db.clone(), self.id);
        tokio::spawn(async move {
            let _ = sqlx::query("DELETE FROM open_pages WHERE id=$1")
                .bind(id)
                .execute(&db)
                .await;
        });
    }
}

async fn state(db: &PgPool, actor: &str, artifact: Uuid) -> Result<Value, Status> {
    sqlx::query_scalar(
        "SELECT jsonb_build_object(
            'link',(SELECT jsonb_build_object('label',label,'since',linked_at,
                'listening',coalesce(heard_at > now()-interval '45 seconds',false))
                FROM session_links WHERE actor=$1 AND artifact_id=$2),
            'messages',(SELECT coalesce(jsonb_agg(m ORDER BY m->>'sentAt'),'[]') FROM (
                SELECT jsonb_build_object('id',id,'text',text,'about',about,'sentAt',created_at,
                    'reply',reply,'answeredAt',answered_at) AS m
                FROM session_messages WHERE actor=$1 AND artifact_id=$2 ORDER BY seq DESC LIMIT 20) recent))",
    )
    .bind(actor)
    .bind(artifact)
    .fetch_one(db)
    .await
    .map_err(internal)
}

/// What one open page follows: its link, its recent messages and where the session sends it.
pub async fn page(
    storage: &Storage,
    installation: Uuid,
    artifact: Uuid,
    p: &Value,
) -> Result<impl Stream<Item = Result<Value, Status>> + use<>, Status> {
    let db = storage.db.clone();
    access::allowed(&db, "artifact", artifact, "edit").await?;
    let actor = access::actor();
    let id = Uuid::new_v4();
    let title: String = p["title"]
        .as_str()
        .unwrap_or_default()
        .chars()
        .take(200)
        .collect();
    sqlx::query("DELETE FROM open_pages WHERE actor=$1 AND seen_at < now()-interval '1 hour'")
        .bind(&actor)
        .execute(&db)
        .await
        .map_err(internal)?;
    let mut changes = storage.changes.subscribe();
    sqlx::query(
        "INSERT INTO open_pages(id,installation_id,actor,artifact_id,route,title) VALUES ($1,$2,$3,$4,$5,$6)",
    )
    .bind(id)
    .bind(installation)
    .bind(&actor)
    .bind(artifact)
    .bind(route(&p["route"])?)
    .bind(title)
    .execute(&db)
    .await
    .map_err(internal)?;
    let open = Page { db: db.clone(), id };
    let topic = format!("artifacts://sessions/{artifact}");
    Ok(async_stream::try_stream! {
        let _open = open;
        yield json!({"page":id});
        let (mut shown, mut moves) = (Value::Null, 0);
        let mut heartbeat = Instant::now() + HEARTBEAT;
        loop {
            let now = state(&db, &actor, artifact).await?;
            if now != shown {
                yield json!({"state":now});
                shown = now;
            }
            let target: Option<(i32, Option<String>)> =
                sqlx::query_as("SELECT moves,goto FROM open_pages WHERE id=$1")
                    .bind(id).fetch_optional(&db).await.map_err(internal)?;
            let Some((count, goto)) = target else { return };
            if count != moves {
                moves = count;
                yield json!({"goto":goto});
            }
            let beat = loop {
                let changed = tokio::select! {
                    () = sleep_until(heartbeat) => break true,
                    changed = changes.recv() => changed,
                };
                match changed {
                    Ok(uri) if uri != topic => (),
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
                    _ => break false,
                }
            };
            if beat {
                access::allowed_for(&db, &actor, "artifact", artifact, "edit").await?;
                sqlx::query("UPDATE open_pages SET seen_at=now() WHERE id=$1")
                    .bind(id).execute(&db).await.map_err(internal)?;
                yield json!({});
                heartbeat = Instant::now() + HEARTBEAT;
            }
        }
    })
}

pub async fn moved(db: &PgPool, installation: Uuid, p: &Value) -> Result<Value, Status> {
    let id: Uuid = serde_json::from_value(p["page"].clone())
        .map_err(|_| Status::invalid_argument("Unknown page"))?;
    let title: String = p["title"]
        .as_str()
        .unwrap_or_default()
        .chars()
        .take(200)
        .collect();
    sqlx::query(
        "UPDATE open_pages SET route=$4,title=$5,seen_at=now() WHERE id=$1 AND installation_id=$2 AND actor=$3",
    )
    .bind(id)
    .bind(installation)
    .bind(access::actor())
    .bind(route(&p["route"])?)
    .bind(title)
    .execute(db)
    .await
    .map_err(internal)?;
    Ok(json!({}))
}

fn arguments(p: &Value) -> Result<String, Status> {
    p["arguments"]
        .as_object()
        .filter(|args| args.len() == 1)
        .and_then(|args| args.get("sessionId"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty() && s.len() <= 200)
        .map(str::to_owned)
        .ok_or_else(|| Status::invalid_argument("Expected only a sessionId"))
}

type Row = (i64, String, Value);

async fn after(db: &PgPool, actor: &str, session: &str, seq: i64) -> Result<Vec<Row>, Status> {
    sqlx::query_as(
        "SELECT m.seq, to_json(m.created_at)#>>'{}', jsonb_strip_nulls(jsonb_build_object(
            'id',m.id,'text',m.text,'about',m.about,'route',m.route,'version',m.version,
            'artifactId',m.artifact_id,'url',o.origin || m.route,
            'title',coalesce(d.body->'versions'->(m.version-1)->>'title','Artifact')))
         FROM session_messages m
         JOIN documents d ON d.owner_id=$4 AND d.kind='artifact' AND d.id=m.artifact_id
         LEFT JOIN origins o ON o.id=d.origin_id
         WHERE m.actor=$1 AND m.session=$2 AND m.seq>$3 AND NOT m.handed_over
           AND m.answered_at IS NULL ORDER BY m.seq LIMIT 64",
    )
    .bind(actor)
    .bind(session)
    .bind(seq)
    .bind(OWNER)
    .fetch_all(db)
    .await
    .map_err(internal)
}

pub async fn stream(storage: &Storage, p: Value) -> Result<Messages, Status> {
    let session = arguments(&p)?;
    let age = match p.get("maxAgeMs") {
        None => None,
        Some(v) => Some(
            v.as_u64()
                .map(|n| n.min(2_592_000_000) as i64)
                .ok_or_else(|| Status::invalid_argument("Invalid maxAgeMs"))?,
        ),
    };
    let db = storage.db.clone();
    let actor = access::actor();
    let (head, aged, secret): (i64, i64, Vec<u8>) = sqlx::query_as(
        "SELECT coalesce((SELECT max(seq) FROM session_messages),0),
                coalesce((SELECT max(seq) FROM session_messages WHERE actor=$1 AND session=$2
                    AND created_at < now() - $3::bigint * interval '1 millisecond'),0),
                secret FROM store_event_cursor_key",
    )
    .bind(&actor)
    .bind(&session)
    .bind(age)
    .fetch_one(&db)
    .await
    .map_err(internal)?;
    let cursors = Cursors::new(&secret, &actor, EVENT, &p["arguments"])?;
    // Without a cursor, start at the oldest unanswered message, so nothing sent between
    // linking and listening is lost.
    let saved = p.get("cursor").filter(|c| !c.is_null());
    let mut pos = match saved {
        Some(_) => cursors.resume(saved, 0, head)?.0,
        None => 0,
    };
    let truncated = after(&db, &actor, &session, pos)
        .await?
        .first()
        .is_some_and(|(seq, ..)| *seq <= aged);
    pos = pos.max(aged);
    let mut changes = storage.changes.subscribe();
    Ok(Box::pin(async_stream::try_stream! {
        let cursor = cursors.cursor(pos)?;
        yield ("notifications/events/active".into(), json!({
            "cursor":cursor,"truncated":truncated,"heartbeatMs":HEARTBEAT.as_millis() as u64,
        }).to_string());
        let mut heartbeat = Instant::now();
        loop {
            if Instant::now() >= heartbeat {
                let artifacts: Vec<Uuid> = sqlx::query_scalar(
                    "WITH heard AS (SELECT artifact_id, coalesce(heard_at > now()-interval '45 seconds',false) AS was
                        FROM session_links WHERE actor=$1 AND session=$2 FOR UPDATE),
                     kept AS (UPDATE session_links SET heard_at=now() WHERE actor=$1 AND session=$2)
                     SELECT artifact_id FROM heard WHERE NOT was")
                    .bind(&actor).bind(&session).fetch_all(&db).await.map_err(internal)?;
                for artifact in artifacts {
                    announce(&db, artifact).await?;
                }
                let cursor = cursors.cursor(pos)?;
                yield ("notifications/events/heartbeat".into(), json!({"cursor":cursor}).to_string());
                heartbeat = Instant::now() + HEARTBEAT;
            }
            let rows = after(&db, &actor, &session, pos).await?;
            let more = rows.len() == 64;
            for (seq, timestamp, data) in rows {
                pos = seq;
                let cursor = cursors.cursor(pos)?;
                yield ("notifications/events/event".into(), json!({
                    "eventId":data["id"],"name":EVENT,"timestamp":timestamp,"data":data,"cursor":cursor,
                }).to_string());
            }
            if !more {
                // A missed signal costs at most two seconds.
                let limit = Duration::from_secs(2).min(heartbeat.saturating_duration_since(Instant::now()));
                let _ = timeout(limit, changes.recv()).await;
            }
        }
    }))
}
