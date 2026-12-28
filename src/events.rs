use crate::{OWNER, Storage, bridge::Messages, internal};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use ring::{
    aead,
    rand::{SecureRandom, SystemRandom},
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::time::{Duration, Instant};
use tonic::Status;

mod filter;
pub use filter::{matches, validate};
#[cfg(test)]
mod tests;

pub(crate) const HEARTBEAT: Duration = Duration::from_secs(15);
const NAMES: &[&str] = &[
    "record.created",
    "record.updated",
    "record.deleted",
    "object.created",
    "object.updated",
    "object.deleted",
    "schema.updated",
];

pub fn list() -> Vec<Value> {
    NAMES.iter().map(|name| {
        let mut properties = json!({
            "storeId":{"type":"string","format":"uuid"},
            "where":{"$ref":"#/$defs/filter"}
        });
        if name.starts_with("record.") {
            properties["collection"] = json!({"type":"string"});
        } else if name.starts_with("object.") {
            properties["key"] = json!({"type":"string"});
        }
        let children = json!({"type":"array","minItems":1,"items":{"$ref":"#/$defs/filter"}});
        json!({
            "name":name,
            "description":"Committed store change. Filter top-level fields on after (before on deletion). Use changed, changedFrom and changedTo for transitions.",
            "delivery":["push"],
            "payloadSchema":payload(name),
            "inputSchema":{
                "type":"object","properties":properties,"additionalProperties":false,
                "$defs":{"filter":{"type":"object","oneOf":[
                    {"required":["all"],"properties":{"all":children},"additionalProperties":false},
                    {"required":["any"],"properties":{"any":children},"additionalProperties":false},
                    {"required":["not"],"properties":{"not":{"$ref":"#/$defs/filter"}},"additionalProperties":false},
                    {"required":["field","op"],"properties":{
                        "field":{"type":"string","minLength":1},
                        "op":{"enum":filter::OPS},
                        "value":{"description":"Omit for exists, missing and changed. Supply an array for in and notIn."}
                    },"additionalProperties":false}
                ]}}
            }
        })
    }).collect()
}

fn payload(name: &str) -> Value {
    let mut properties = json!({
        "id":{"type":"string"},
        "name":{"type":"string"},
        "timestamp":{"type":"string"},
        "storeId":{"type":"string"},
    });
    let mut required = vec!["id", "name", "timestamp", "storeId"];
    if name.starts_with("record.") {
        properties["collection"] = json!({"type":"string"});
        properties["recordId"] = json!({"type":"string"});
        required.push("collection");
    } else if name.starts_with("object.") {
        properties["key"] = json!({"type":"string"});
        required.push("key");
    }
    json!({"type":"object","properties":properties,"required":required})
}

/// Adds the MCP Events envelope beside `event`, which installed apps and push rules read.
pub fn standard(params: &mut Value) {
    let Some(event) = params.get("event").cloned() else {
        return;
    };
    params["eventId"] = event["id"].clone();
    params["name"] = event["name"].clone();
    params["timestamp"] = event["timestamp"].clone();
    params["data"] = event;
}

pub(crate) struct Cursors {
    key: aead::LessSafeKey,
    context: [u8; 32],
}

impl Cursors {
    pub(crate) fn new(
        secret: &[u8],
        actor: &str,
        name: &str,
        args: &Value,
    ) -> Result<Self, Status> {
        let key = aead::UnboundKey::new(&aead::CHACHA20_POLY1305, secret).map_err(internal)?;
        let binding =
            serde_json::to_vec(&("store-events-v1", OWNER, actor, name, args)).map_err(internal)?;
        Ok(Self {
            key: aead::LessSafeKey::new(key),
            context: Sha256::digest(binding).into(),
        })
    }

    pub(crate) fn cursor(&self, seq: i64) -> Result<String, Status> {
        // Reseal even an unchanged position so heartbeats cannot reveal other writes.
        let mut nonce = [0; aead::NONCE_LEN];
        SystemRandom::new().fill(&mut nonce).map_err(internal)?;
        let mut bytes = seq.to_be_bytes().to_vec();
        self.key
            .seal_in_place_append_tag(
                aead::Nonce::assume_unique_for_key(nonce),
                aead::Aad::from(self.context),
                &mut bytes,
            )
            .map_err(internal)?;
        Ok(URL_SAFE_NO_PAD.encode([nonce.as_slice(), &bytes].concat()))
    }

    pub(crate) fn resume(
        &self,
        value: Option<&Value>,
        floor: i64,
        head: i64,
    ) -> Result<(i64, bool), Status> {
        let invalid = || Status::invalid_argument("Invalid event cursor");
        let start = match value {
            None => head,
            Some(Value::Null) => 0,
            Some(Value::String(s)) if s.len() == 48 => {
                let mut token = [0; 36]; // 12-byte nonce, 8-byte position, 16-byte tag.
                URL_SAFE_NO_PAD
                    .decode_slice(s, &mut token)
                    .map_err(|_| invalid())?;
                let (nonce, ciphertext) = token.split_at_mut(aead::NONCE_LEN);
                let bytes = self
                    .key
                    .open_in_place(
                        aead::Nonce::try_assume_unique_for_key(nonce).map_err(|_| invalid())?,
                        aead::Aad::from(self.context),
                        ciphertext,
                    )
                    .map_err(|_| invalid())?;
                i64::from_be_bytes(bytes.try_into().map_err(|_| invalid())?)
            }
            _ => return Err(invalid()),
        };
        if !(0..=head).contains(&start) {
            return Err(invalid());
        }
        Ok((start.max(floor), start < floor))
    }
}

#[cfg(test)]
fn cursor(seq: i64) -> String {
    Cursors::new(&[1; 32], "alice", "record.created", &json!({}))
        .unwrap()
        .cursor(seq)
        .unwrap()
}

#[cfg(test)]
fn resume(value: Option<&Value>, floor: i64, head: i64) -> Result<(i64, bool), Status> {
    Cursors::new(&[1; 32], "alice", "record.created", &json!({}))?.resume(value, floor, head)
}

#[test]
fn cursors_hide_progress_and_authenticate_subscription() {
    let token = cursor(5);
    assert_ne!(token, cursor(5));
    assert_eq!(token.len(), cursor(i64::MAX).len());
    for other in [
        Cursors::new(&[1; 32], "bob", "record.created", &json!({})),
        Cursors::new(&[1; 32], "alice", "record.updated", &json!({})),
        Cursors::new(
            &[1; 32],
            "alice",
            "record.created",
            &json!({"collection":"tasks"}),
        ),
        Cursors::new(&[2; 32], "alice", "record.created", &json!({})),
    ] {
        assert!(other.unwrap().resume(Some(&json!(token)), 0, 9).is_err());
    }
    let mut damaged = URL_SAFE_NO_PAD.decode(token).unwrap();
    damaged[aead::NONCE_LEN] ^= 1;
    for invalid in [damaged, 5i64.to_be_bytes().to_vec()] {
        assert!(resume(Some(&json!(URL_SAFE_NO_PAD.encode(invalid))), 0, 9).is_err());
    }
}

pub async fn stream(storage: &Storage, p: Value) -> Result<Messages, Status> {
    let name = p["name"]
        .as_str()
        .ok_or_else(|| Status::invalid_argument("Event name required"))?
        .to_owned();
    let args = p.get("arguments").cloned().unwrap_or_else(|| json!({}));
    validate(&name, &args)?;
    let age = p
        .get("maxAgeMs")
        .map(|v| {
            v.as_u64()
                .map(|n| n.min(2_592_000_000) as i64)
                .ok_or_else(|| Status::invalid_argument("Invalid maxAgeMs"))
        })
        .transpose()?;
    let db = storage.db.clone();
    let (floor, aged, head, secret) = sqlx::query_as::<_, (i64, i64, i64, Vec<u8>)>(
        "WITH bounds AS (
            SELECT coalesce((SELECT seq FROM store_event_floors WHERE owner_id=$1),0) AS expired,
                   coalesce((SELECT max(seq) FROM store_events WHERE owner_id=$1),0) AS latest,
                   coalesce((SELECT max(seq) FROM store_events WHERE owner_id=$1 AND
                       created_at < now() - $2::bigint * interval '1 millisecond'),0) AS aged
        ) SELECT expired, aged, greatest(expired,latest), secret FROM bounds CROSS JOIN store_event_cursor_key",
    )
    .bind(OWNER)
    .bind(age)
    .fetch_one(&db)
    .await
    .map_err(internal)?;
    let actor = crate::access::actor();
    let cursors = Cursors::new(&secret, &actor, &name, &args)?;
    let (mut pos, mut truncated) = cursors.resume(p.get("cursor"), floor, head)?;
    let mut scope = args.clone();
    scope.as_object_mut().unwrap().remove("where");
    scope["name"] = json!(name);
    // A caller-controlled age cutoff must not report gaps caused solely by hidden writes.
    if pos < aged && !truncated {
        let start = pos;
        while pos < aged {
            let rows = sqlx::query_as::<_, (i64, Value)>(
                "SELECT seq,event FROM store_events WHERE owner_id=$1 AND seq>$2 AND seq<=$3
                 AND event @> $4 ORDER BY seq LIMIT 64",
            )
            .bind(OWNER)
            .bind(pos)
            .bind(aged)
            .bind(&scope)
            .fetch_all(&db)
            .await
            .map_err(internal)?;
            if rows.is_empty() {
                break;
            }
            for (seq, event) in rows {
                pos = seq;
                if crate::stores::event_allowed(&db, &actor, &event).await
                    && matches(&event, &name, &args)
                {
                    truncated = true;
                    break;
                }
            }
            if truncated {
                break;
            }
        }
        if !truncated {
            // Expiration during the scan may have removed an otherwise visible event.
            truncated = sqlx::query_scalar(
                "SELECT EXISTS(SELECT FROM store_event_floors WHERE owner_id=$1 AND seq>$2)",
            )
            .bind(OWNER)
            .bind(start)
            .fetch_one(&db)
            .await
            .map_err(internal)?;
        }
    }
    pos = pos.max(aged);
    let mut changes = storage.changes.subscribe();
    Ok(Box::pin(async_stream::try_stream! {
        let cursor = cursors.cursor(pos)?;
        yield ("notifications/events/active".into(),json!({"name":name,"cursor":cursor,"truncated":truncated,"heartbeatMs":HEARTBEAT.as_millis() as u64}).to_string());
        let mut heartbeat = Instant::now() + HEARTBEAT;
        loop {
            // Read the retention boundary and page from one snapshot, even for an empty page.
            let rows = sqlx::query_as::<_, (i64,Option<i64>,Option<Value>)>(
                "SELECT floor, seq, event FROM
                    (SELECT coalesce((SELECT seq FROM store_event_floors WHERE owner_id=$1),0) AS floor) f
                 LEFT JOIN (SELECT seq,CASE WHEN event @> $3 THEN event END AS event
                            FROM store_events WHERE owner_id=$1 AND seq>$2
                             ORDER BY seq LIMIT 64) page ON true ORDER BY seq")
                .bind(OWNER).bind(pos).bind(&scope).fetch_all(&db).await.map_err(internal)?;
            if rows[0].0 > pos {
                let cursor = cursors.cursor(pos)?;
                yield ("notifications/events/terminated".into(),json!({"cursor":cursor,"truncated":true,"reason":"Event history expired","error":{"code":-32000,"message":"Event history expired"}}).to_string());
                return;
            }
            let more = rows.len() == 64;
            for (_,seq,event) in rows {
                let Some(seq) = seq else {break};
                pos = seq;
                let Some(event) = event else {continue};
                if crate::stores::event_allowed(&db,&actor,&event).await && matches(&event,&name,&args) {
                    let cursor = cursors.cursor(pos)?;
                    yield ("notifications/events/event".into(),json!({"event":event,"cursor":cursor}).to_string());
                }
            }
            if !more && Instant::now() < heartbeat {
                tokio::select! {
                    _ = tokio::time::sleep_until(heartbeat) => (),
                    _ = tokio::time::sleep(Duration::from_secs(2)) => (),
                    Ok(_) = changes.recv() => (),
                }
            }
            if Instant::now() >= heartbeat {
                let cursor = cursors.cursor(pos)?;
                yield ("notifications/events/heartbeat".into(),json!({"cursor":cursor}).to_string());
                heartbeat = Instant::now() + HEARTBEAT;
            }
        }
    }))
}
