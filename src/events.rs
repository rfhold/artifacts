use crate::{OWNER, Storage, bridge::Messages, internal};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde_json::{Value, json};
use tokio::time::{Duration, Instant};
use tonic::Status;

mod filter;
pub use filter::{matches, validate};
#[cfg(test)]
mod tests;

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

fn cursor(seq: i64) -> String {
    URL_SAFE_NO_PAD.encode(seq.to_be_bytes())
}

fn resume(value: Option<&Value>, floor: i64, head: i64) -> Result<(i64, bool), Status> {
    let invalid = || Status::invalid_argument("Invalid event cursor");
    let start = match value {
        None => head,
        Some(Value::Null) => 0,
        Some(Value::String(s)) => {
            let bytes = URL_SAFE_NO_PAD.decode(s).map_err(|_| invalid())?;
            i64::from_be_bytes(bytes.try_into().map_err(|_| invalid())?)
        }
        _ => return Err(invalid()),
    };
    if !(0..=head).contains(&start) {
        return Err(invalid());
    }
    Ok((start.max(floor), start < floor))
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
    let (floor, head) = sqlx::query_as::<_, (i64, i64)>(
        "WITH bounds AS (
            SELECT coalesce((SELECT seq FROM store_event_floors WHERE owner_id=$1),0) AS expired,
                   coalesce((SELECT max(seq) FROM store_events WHERE owner_id=$1),0) AS latest,
                   coalesce((SELECT max(seq) FROM store_events WHERE owner_id=$1 AND
                       created_at < now() - $2::bigint * interval '1 millisecond'),0) AS aged
        ) SELECT greatest(expired,aged), greatest(expired,latest) FROM bounds",
    )
    .bind(OWNER)
    .bind(age)
    .fetch_one(&db)
    .await
    .map_err(internal)?;
    let (mut pos, truncated) = resume(p.get("cursor"), floor, head)?;
    let mut changes = storage.changes.subscribe();
    Ok(Box::pin(async_stream::try_stream! {
        yield ("notifications/events/active".into(),json!({"name":name,"cursor":cursor(pos),"truncated":truncated}).to_string());
        let mut heartbeat = Instant::now() + Duration::from_secs(15);
        loop {
            // Read the retention boundary and page from one snapshot, even for an empty page.
            let rows = sqlx::query_as::<_, (i64,Option<i64>,Option<Value>)>(
                "SELECT floor, seq, event FROM
                    (SELECT coalesce((SELECT seq FROM store_event_floors WHERE owner_id=$1),0) AS floor) f
                 LEFT JOIN (SELECT seq,event FROM store_events WHERE owner_id=$1 AND seq>$2
                            ORDER BY seq LIMIT 64) page ON true ORDER BY seq")
                .bind(OWNER).bind(pos).fetch_all(&db).await.map_err(internal)?;
            if rows[0].0 > pos {
                yield ("notifications/events/terminated".into(),json!({"cursor":cursor(pos),"truncated":true,"reason":"Event history expired"}).to_string());
                return;
            }
            let more = rows.len() == 64;
            for (_,seq,event) in rows {
                let (Some(seq),Some(event)) = (seq,event) else {break};
                pos = seq;
                if matches(&event,&name,&args) {
                    yield ("notifications/events/event".into(),json!({"event":event,"cursor":cursor(pos)}).to_string());
                }
            }
            if Instant::now() >= heartbeat {
                yield ("notifications/events/heartbeat".into(),json!({"cursor":cursor(pos)}).to_string());
                heartbeat = Instant::now() + Duration::from_secs(15);
            }
            if !more {
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_secs(2)) => (),
                    Ok(_) = changes.recv() => (),
                }
            }
        }
    }))
}
