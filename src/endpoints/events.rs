use crate::{bridge::Messages, internal};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use ring::{
    aead,
    rand::{SecureRandom, SystemRandom},
};
use serde_json::{Value, json};
use sqlx::PgPool;
use tokio::time::{Duration, Instant, sleep_until};
use tonic::Status;
use uuid::Uuid;

const MAX_DATA: usize = 64 * 1024;
const HISTORY: i64 = 1024;
const RETENTION_MS: i64 = 7 * 24 * 60 * 60 * 1000;
const PAGE: i64 = 16;
const HEARTBEAT: Duration = Duration::from_secs(15);

fn validate(actor: &str, name: &str) -> Result<(), Status> {
    if matches!(actor, "" | "public") {
        return Err(Status::permission_denied("Private event stream required"));
    }
    if name.is_empty() {
        return Err(Status::invalid_argument("Event name required"));
    }
    Ok(())
}

fn bounded(data: &Value, depth: usize, budget: &mut usize) -> bool {
    if depth == 0 || *budget == 0 {
        return false;
    }
    *budget -= 1;
    match data {
        Value::Array(values) => values.iter().all(|v| bounded(v, depth - 1, budget)),
        Value::Object(map) => map.values().all(|v| bounded(v, depth - 1, budget)),
        _ => true,
    }
}

pub async fn emit(
    db: &PgPool,
    build: Uuid,
    actor: &str,
    name: &str,
    data: Value,
) -> Result<Uuid, Status> {
    validate(actor, name)?;
    if !bounded(&data, 32, &mut 8192) {
        return Err(Status::resource_exhausted("Event data too complex"));
    }
    let data = serde_json::to_string(&data).map_err(internal)?;
    if data.len() > MAX_DATA {
        return Err(Status::resource_exhausted("Event data exceeds 64 KiB"));
    }
    let mut tx = db.begin().await.map_err(internal)?;
    // Serialize writers within one stream so a cursor cannot skip a late commit.
    let (id, seq): (i64, i64) = sqlx::query_as(
        "INSERT INTO endpoint_event_streams(build_id,actor,name,head) VALUES($1,$2,$3,1)
         ON CONFLICT(build_id,actor,name) DO UPDATE SET head=endpoint_event_streams.head+1
         RETURNING id,head",
    )
    .bind(build)
    .bind(actor)
    .bind(name)
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;
    let event_id = sqlx::query_scalar(
        "INSERT INTO endpoint_events(stream_id,seq,data) VALUES($1,$2,$3::text::json) RETURNING id",
    )
    .bind(id)
    .bind(seq)
    .bind(data)
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;
    if seq > HISTORY {
        sqlx::query("DELETE FROM endpoint_events WHERE stream_id=$1 AND seq<=$2")
            .bind(id)
            .bind(seq - HISTORY)
            .execute(&mut *tx)
            .await
            .map_err(internal)?;
    }
    // Reclaim dormant streams in bounded batches. Reads enforce expiry independently.
    sqlx::query(
        "DELETE FROM endpoint_events WHERE (stream_id,seq) IN (
           SELECT stream_id,seq FROM endpoint_events
           WHERE created_at < now() - $1::bigint * interval '1 millisecond'
           ORDER BY created_at LIMIT 128 FOR UPDATE SKIP LOCKED)",
    )
    .bind(RETENTION_MS)
    .execute(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(event_id)
}

struct Cursors {
    key: aead::LessSafeKey,
    scope: Vec<u8>,
}

impl Cursors {
    fn new(secret: &[u8], build: Uuid, actor: &str, name: &str) -> Result<Self, Status> {
        let key = aead::UnboundKey::new(&aead::CHACHA20_POLY1305, secret).map_err(internal)?;
        Ok(Self {
            key: aead::LessSafeKey::new(key),
            scope: serde_json::to_vec(&("endpoint-events-v1", build, actor, name))
                .map_err(internal)?,
        })
    }

    fn cursor(&self, seq: i64) -> Result<String, Status> {
        let mut nonce = [0; aead::NONCE_LEN];
        SystemRandom::new().fill(&mut nonce).map_err(internal)?;
        let mut data = seq.to_be_bytes().to_vec();
        self.key
            .seal_in_place_append_tag(
                aead::Nonce::assume_unique_for_key(nonce),
                aead::Aad::from(&self.scope),
                &mut data,
            )
            .map_err(internal)?;
        Ok(URL_SAFE_NO_PAD.encode([nonce.as_slice(), &data].concat()))
    }

    fn resume(&self, value: Option<&Value>, floor: i64, head: i64) -> Result<(i64, bool), Status> {
        let invalid = || Status::invalid_argument("Invalid event cursor");
        let start = match value {
            None => head,
            Some(Value::Null) => 0,
            Some(Value::String(s)) if s.len() == 48 => {
                let mut token = [0; 36];
                URL_SAFE_NO_PAD
                    .decode_slice(s, &mut token)
                    .map_err(|_| invalid())?;
                let (nonce, data) = token.split_at_mut(aead::NONCE_LEN);
                let seq = self
                    .key
                    .open_in_place(
                        aead::Nonce::try_assume_unique_for_key(nonce).map_err(|_| invalid())?,
                        aead::Aad::from(&self.scope),
                        data,
                    )
                    .map_err(|_| invalid())?;
                i64::from_be_bytes(seq.try_into().map_err(|_| invalid())?)
            }
            _ => return Err(invalid()),
        };
        if !(0..=head).contains(&start) {
            return Err(invalid());
        }
        Ok((start.max(floor), start < floor))
    }
}

pub async fn stream(
    db: PgPool,
    build: Uuid,
    actor: String,
    params: Value,
) -> Result<Messages, Status> {
    let name = params["name"].as_str().unwrap_or_default().to_owned();
    validate(&actor, &name)?;
    if let Some(args) = params.get("arguments")
        && !args.as_object().is_some_and(|o| o.is_empty())
    {
        return Err(Status::invalid_argument("Event takes no arguments"));
    }
    let age = match params.get("maxAgeMs") {
        None => RETENTION_MS,
        Some(v) => v
            .as_u64()
            .ok_or_else(|| Status::invalid_argument("Invalid maxAgeMs"))?
            .min(RETENTION_MS as u64) as i64,
    };
    let (head, floor, secret): (i64, i64, Vec<u8>) = sqlx::query_as(
        "SELECT coalesce(s.head,0), coalesce((
             SELECT min(seq)-1 FROM endpoint_events WHERE stream_id=s.id
             AND created_at >= now() - $4::bigint * interval '1 millisecond'
         ),s.head,0), secret FROM store_event_cursor_key
         LEFT JOIN endpoint_event_streams s ON s.build_id=$1 AND s.actor=$2 AND s.name=$3",
    )
    .bind(build)
    .bind(&actor)
    .bind(&name)
    .bind(age)
    .fetch_one(&db)
    .await
    .map_err(internal)?;
    let cursors = Cursors::new(&secret, build, &actor, &name)?;
    let (mut pos, truncated) = cursors.resume(params.get("cursor"), floor, head)?;
    Ok(Box::pin(async_stream::try_stream! {
        let cursor = cursors.cursor(pos)?;
        yield ("notifications/events/active".into(), json!({"name":name,"cursor":cursor,"truncated":truncated}).to_string());
        let mut heartbeat = Instant::now() + HEARTBEAT;
        loop {
            // Observe the head and page in one snapshot, including an expired last row.
            let rows = sqlx::query_as::<_, (i64, Option<i64>, Option<Value>)>(
                "SELECT s.head,e.seq,CASE WHEN e.seq IS NOT NULL THEN json_build_object(
                   'id',e.id,'name',s.name,'timestamp',e.created_at,'buildId',s.build_id,'data',e.data) END
                 FROM endpoint_event_streams s LEFT JOIN endpoint_events e
                   ON e.stream_id=s.id AND e.seq>$4
                   AND e.created_at >= now() - $5::bigint * interval '1 millisecond'
                 WHERE s.build_id=$1 AND s.actor=$2 AND s.name=$3 ORDER BY e.seq LIMIT $6",
            )
            .bind(build).bind(&actor).bind(&name).bind(pos).bind(RETENTION_MS).bind(PAGE)
            .fetch_all(&db).await.map_err(internal)?;
            let more = rows.len() == PAGE as usize;
            for (head, seq, event) in rows {
                if let (Some(seq), Some(event)) = (seq, event)
                    && seq == pos + 1
                {
                    pos = seq;
                    let cursor = cursors.cursor(pos)?;
                    yield ("notifications/events/event".into(), json!({"event":event,"cursor":cursor}).to_string());
                } else if head != pos {
                    let cursor = cursors.cursor(pos)?;
                    yield ("notifications/events/terminated".into(), json!({"cursor":cursor,"truncated":true,"reason":"Event history expired"}).to_string());
                    return;
                }
            }
            if !more {
                sleep_until(heartbeat.min(Instant::now() + Duration::from_secs(2))).await;
            }
            if Instant::now() >= heartbeat {
                let cursor = cursors.cursor(pos)?;
                yield ("notifications/events/heartbeat".into(), json!({"cursor":cursor}).to_string());
                heartbeat = Instant::now() + HEARTBEAT;
            }
        }
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::{StreamExt, future::try_join_all};

    #[test]
    fn cursors_require_the_exact_build_actor_and_event() {
        let build = Uuid::new_v4();
        let cursors = Cursors::new(&[3; 32], build, "alice", "completed").unwrap();
        let token = json!(cursors.cursor(2).unwrap());
        assert_ne!(token, cursors.cursor(2).unwrap());
        assert_eq!(cursors.resume(None, 3, 4).unwrap(), (4, false));
        assert_eq!(cursors.resume(Some(&Value::Null), 3, 4).unwrap(), (3, true));
        assert_eq!(cursors.resume(Some(&token), 2, 4).unwrap(), (2, false));
        assert_eq!(cursors.resume(Some(&token), 3, 4).unwrap(), (3, true));
        assert!(cursors.resume(Some(&token), 0, 1).is_err());
        for other in [
            Cursors::new(&[3; 32], Uuid::new_v4(), "alice", "completed"),
            Cursors::new(&[3; 32], build, "bob", "completed"),
            Cursors::new(&[3; 32], build, "alice", "created"),
        ] {
            assert!(other.unwrap().resume(Some(&token), 0, 4).is_err());
        }
        let mut damaged = URL_SAFE_NO_PAD.decode(token.as_str().unwrap()).unwrap();
        damaged[0] ^= 1;
        for bad in [json!(URL_SAFE_NO_PAD.encode(damaged)), json!(""), json!(2)] {
            assert!(cursors.resume(Some(&bad), 0, 4).is_err());
        }
    }

    #[tokio::test]
    async fn rejects_unsafe_requests_before_storage() {
        let db = PgPool::connect_lazy("postgres://localhost/unused").unwrap();
        let build = Uuid::new_v4();
        for actor in ["", "public"] {
            assert!(emit(&db, build, actor, "a", json!({})).await.is_err());
            assert!(
                stream(db.clone(), build, actor.into(), json!({"name":"a"}))
                    .await
                    .is_err()
            );
        }
        for params in [
            json!({}),
            json!({"name":"a","maxAgeMs":-1}),
            json!({"name":"a","arguments":{"user":"bob"}}),
            json!({"name":"a","arguments":null}),
        ] {
            assert!(
                matches!(stream(db.clone(), build, "alice".into(), params).await,
                Err(s) if s.code() == tonic::Code::InvalidArgument)
            );
        }
        for oversized in [
            json!("x".repeat(MAX_DATA - 1)),
            Value::Array(vec![Value::Null; 8192]),
            (0..32).fold(Value::Null, |v, _| Value::Array(vec![v])),
        ] {
            assert_eq!(
                emit(&db, build, "alice", "a", oversized)
                    .await
                    .unwrap_err()
                    .code(),
                tonic::Code::ResourceExhausted
            );
        }
    }

    async fn next(messages: &mut Messages, expected: &str) -> Value {
        let (method, params) = tokio::time::timeout(Duration::from_secs(4), messages.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(method, format!("notifications/events/{expected}"));
        serde_json::from_str(&params).unwrap()
    }

    #[tokio::test]
    #[ignore = "requires an empty disposable ENDPOINT_EVENTS_FIXTURE_DATABASE_URL"]
    async fn durable_replay_concurrency_and_expiry() -> anyhow::Result<()> {
        let db = PgPool::connect(&std::env::var("ENDPOINT_EVENTS_FIXTURE_DATABASE_URL")?).await?;
        sqlx::raw_sql(concat!(
            "CREATE TABLE builds(id uuid PRIMARY KEY);",
            include_str!("../../migrations/0018_cursor.sql"),
            include_str!("../../migrations/0023_endpoint_events.sql")
        ))
        .execute(&db)
        .await?;
        let (build, other) = (Uuid::new_v4(), Uuid::new_v4());
        sqlx::query("INSERT INTO builds VALUES ($1),($2)")
            .bind(build)
            .bind(other)
            .execute(&db)
            .await?;
        let subscribe = |params| stream(db.clone(), build, "alice".into(), params);
        let mut live = subscribe(json!({"name":"a"})).await?;
        let start = next(&mut live, "active").await;
        assert_eq!(start["truncated"], false);
        for (id, actor, name) in [
            (other, "alice", "a"),
            (build, "bob", "a"),
            (build, "alice", "b"),
        ] {
            emit(&db, id, actor, name, json!("hidden")).await?;
        }
        emit(&db, build, "alice", "a", json!({"taskId":"one"})).await?;
        let first = next(&mut live, "event").await;
        assert_eq!(first["event"]["data"], json!({"taskId":"one"}));
        assert_eq!(first["event"]["buildId"], json!(build));
        assert_eq!(first["event"]["name"], "a");
        assert!(first["event"]["timestamp"].is_string());
        assert!(first["event"]["id"].is_string());
        drop(live);
        let mut replay = subscribe(json!({"name":"a","cursor":start["cursor"]})).await?;
        assert_eq!(next(&mut replay, "active").await["truncated"], false);
        assert_eq!(next(&mut replay, "event").await["event"], first["event"]);
        drop(replay);

        try_join_all((0..PAGE + 1).map(|i| emit(&db, build, "alice", "a", json!(i)))).await?;
        let mut resumed = subscribe(json!({"name":"a","cursor":first["cursor"]})).await?;
        assert_eq!(next(&mut resumed, "active").await["truncated"], false);
        let mut numbers = Vec::new();
        for _ in 0..=PAGE {
            numbers.push(
                next(&mut resumed, "event").await["event"]["data"]
                    .as_i64()
                    .unwrap(),
            );
        }
        numbers.sort_unstable();
        assert_eq!(numbers, (0..=PAGE).collect::<Vec<_>>());
        drop(resumed);
        let mut recent = subscribe(json!({"name":"a","cursor":null,"maxAgeMs":0})).await?;
        assert_eq!(next(&mut recent, "active").await["truncated"], true);

        let mut lagging = subscribe(json!({"name":"a","cursor":null})).await?;
        assert_eq!(next(&mut lagging, "active").await["truncated"], false);
        sqlx::query("UPDATE endpoint_events SET created_at=now()-interval '8 days'")
            .execute(&db)
            .await?;
        assert_eq!(next(&mut lagging, "terminated").await["truncated"], true);
        assert!(lagging.next().await.is_none());
        let mut expired = subscribe(json!({"name":"a","cursor":first["cursor"]})).await?;
        assert_eq!(next(&mut expired, "active").await["truncated"], true);
        emit(&db, build, "alice", "a", json!("new")).await?;
        assert_eq!(next(&mut expired, "event").await["event"]["data"], "new");
        assert_eq!(
            sqlx::query_scalar::<_, i64>("SELECT count(*) FROM endpoint_events")
                .fetch_one(&db)
                .await?,
            1
        );
        sqlx::query(
            "WITH advanced AS (
               UPDATE endpoint_event_streams SET head=head+$1 WHERE build_id=$2 AND actor='alice' AND name='a'
               RETURNING id,head
             ) INSERT INTO endpoint_events(stream_id,seq,data)
               SELECT id,seq,seq::text::json FROM advanced, generate_series(head-$1+1,head) AS seq",
        )
        .bind(HISTORY - 1)
        .bind(build)
        .execute(&db)
        .await?;
        let first_retained = sqlx::query_scalar::<_, i64>("SELECT min(seq) FROM endpoint_events")
            .fetch_one(&db)
            .await?;
        emit(&db, build, "alice", "a", json!("last")).await?;
        assert_eq!(
            sqlx::query_as::<_, (i64, i64)>("SELECT min(seq),count(*) FROM endpoint_events")
                .fetch_one(&db)
                .await?,
            (first_retained + 1, HISTORY)
        );
        let mut capped = subscribe(json!({"name":"a","cursor":null})).await?;
        assert_eq!(next(&mut capped, "active").await["truncated"], true);
        assert_eq!(
            next(&mut capped, "event").await["event"]["data"],
            first_retained + 1
        );
        Ok(())
    }
}
