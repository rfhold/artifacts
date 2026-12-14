use anyhow::{Result, bail, ensure};
use serde_json::{Value, json};
use std::{borrow::Cow, sync::LazyLock, time::Duration};

static TIMESTAMP: LazyLock<jsonschema::Validator> = LazyLock::new(|| {
    jsonschema::draft7::options()
        .should_validate_formats(true)
        .build(&json!({"type":"string","format":"date-time"}))
        .expect("valid event timestamp schema")
});

pub(super) fn request(definition: &Value, cursor: Option<&str>) -> Result<Value> {
    let event = &definition["event"];
    ensure!(event["name"].is_string(), "missing event name");
    let mut params = json!({"name":event["name"]});
    if let Some(arguments) = event.get("arguments") {
        params["arguments"] = arguments.clone();
    }
    if let Some(cursor) = cursor {
        params["cursor"] = json!(cursor);
    }
    Ok(params)
}

#[derive(Debug, PartialEq)]
pub(super) enum Frame<'a> {
    Reset,
    Ignore,
    Checkpoint(&'a str),
    Deliver {
        cursor: &'a str,
        event: Cow<'a, Value>,
        dedup: String,
    },
}

pub(super) fn frame<'a>(method: &str, params: &'a Value, resume: bool) -> Result<Frame<'a>> {
    if params["truncated"] == true {
        return Ok(Frame::Reset);
    }
    let cursor = params["cursor"].as_str().filter(|s| !s.is_empty());
    Ok(match method {
        // A high-water mark on active must not skip pending replay on disconnect.
        "notifications/events/active" if resume => Frame::Ignore,
        "notifications/events/active" | "notifications/events/heartbeat" => {
            cursor.map_or(Frame::Ignore, Frame::Checkpoint)
        }
        "notifications/events/event" => {
            let Some(cursor) = cursor else {
                bail!("event has no resume cursor")
            };
            let event = if let Some(event) = params.get("event") {
                ensure!(event.is_object(), "invalid event");
                Cow::Borrowed(event)
            } else {
                let id = params["eventId"]
                    .as_str()
                    .filter(|id| !id.is_empty())
                    .ok_or_else(|| anyhow::anyhow!("invalid event ID"))?;
                let name = params["name"]
                    .as_str()
                    .filter(|name| !name.is_empty())
                    .ok_or_else(|| anyhow::anyhow!("invalid event name"))?;
                let timestamp = &params["timestamp"];
                ensure!(TIMESTAMP.is_valid(timestamp), "invalid event timestamp");
                let data = params
                    .get("data")
                    .ok_or_else(|| anyhow::anyhow!("missing event data"))?;
                Cow::Owned(json!({"id":id,"name":name,"timestamp":timestamp,"data":data}))
            };
            let dedup = match event["id"].as_str().filter(|id| !id.is_empty()) {
                Some(id) => format!("id:{id}"),
                None => format!("cursor:{cursor}"),
            };
            Frame::Deliver {
                cursor,
                event,
                dedup,
            }
        }
        "notifications/events/error" | "notifications/events/terminated" => {
            bail!("remote stream stopped")
        }
        _ => Frame::Ignore,
    })
}

pub(super) fn backoff(attempt: u32) -> Duration {
    Duration::from_secs(1 << attempt.min(6))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn waltr_event(id: &str, cursor: &str) -> Value {
        json!({
            "eventId": id,
            "name": "kubernetes.resource.changed",
            "timestamp": "2026-12-13T20:30:45.123+00:00",
            "data": {
                "operation": "modified",
                "kind": "pod",
                "namespace": "default",
                "name": "example",
                "uid": "pod-123"
            },
            "cursor": cursor,
            "_meta": {"io.modelcontextprotocol/subscriptionId": "request-1"}
        })
    }

    #[test]
    fn waltr_event_keeps_payload_under_data_for_templates() {
        let params = waltr_event("transition-1", "checkpoint-1");
        let Frame::Deliver {
            cursor,
            event,
            dedup,
        } = frame("notifications/events/event", &params, false).unwrap()
        else {
            panic!("expected event delivery");
        };
        assert_eq!(cursor, "checkpoint-1");
        assert_eq!(dedup, "id:transition-1");
        assert_eq!(
            event.as_ref(),
            &json!({
                "id":"transition-1",
                "name":params["name"],
                "timestamp":params["timestamp"],
                "data":params["data"],
            })
        );
    }

    #[test]
    fn reconnect_resumes_at_committed_cursor_without_requesting_history() {
        let definition = json!({"event":{"name":"changed","arguments":{"x":1},"cursor":null}});
        let mut cursor = None;
        let mut deliveries = std::collections::HashSet::new();
        for (expected, frames) in [
            (
                None,
                vec![
                    ("active", json!({"cursor":"a"})),
                    ("event", json!({"cursor":"b","event":{"id":"1"}})),
                    ("event", waltr_event("transition-1", "c")),
                ],
            ),
            (
                Some("c"),
                vec![
                    ("active", json!({"cursor":"head"})),
                    ("terminated", json!({})),
                ],
            ),
            (
                Some("c"),
                vec![
                    ("event", json!({"cursor":"d","event":{"id":"1"}})),
                    ("event", waltr_event("transition-1", "e")),
                    ("event", waltr_event("", "never-committed")),
                    ("heartbeat", json!({"cursor":"never-reached"})),
                ],
            ),
            (
                Some("e"),
                vec![
                    ("heartbeat", json!({"cursor":"f"})),
                    ("active", json!({"cursor":"head","truncated":true})),
                    ("event", json!({"cursor":"old","event":{"id":"old"}})),
                ],
            ),
            (None, vec![("event", json!({"cursor":"g","event":{}}))]),
        ] {
            let params = request(&definition, cursor.as_deref()).unwrap();
            assert_eq!(params.get("cursor").map(|v| v.as_str().unwrap()), expected);
            assert_eq!(params["arguments"], json!({"x":1}));
            for (name, data) in frames {
                let next = match frame(
                    &format!("notifications/events/{name}"),
                    &data,
                    cursor.is_some(),
                ) {
                    Ok(Frame::Ignore) => continue,
                    Ok(Frame::Reset) => {
                        cursor = None;
                        break;
                    }
                    Ok(Frame::Checkpoint(c)) => c,
                    Ok(Frame::Deliver { cursor, dedup, .. }) => {
                        deliveries.insert(dedup);
                        cursor
                    }
                    Err(_) => break,
                };
                cursor = Some(next.to_owned());
            }
        }
        assert_eq!(
            deliveries,
            [
                "id:1".to_owned(),
                "id:transition-1".to_owned(),
                "cursor:g".to_owned()
            ]
            .into()
        );
    }

    #[test]
    fn waltr_event_rejects_malformed_fields() {
        for (field, invalid) in [
            ("eventId", json!("")),
            ("eventId", json!(1)),
            ("name", json!("")),
            ("name", json!({})),
            ("timestamp", json!(123)),
            ("timestamp", json!("2026-12-13T20:30:45")),
            ("timestamp", json!("2026-02-30T20:30:45Z")),
            ("cursor", json!("")),
            ("cursor", Value::Null),
        ] {
            let mut params = waltr_event("transition-1", "checkpoint-1");
            params[field] = invalid;
            assert!(
                frame("notifications/events/event", &params, true).is_err(),
                "accepted invalid {field}: {}",
                params[field]
            );
        }
        for field in ["eventId", "name", "timestamp", "data", "cursor"] {
            let mut params = waltr_event("transition-1", "checkpoint-1");
            params.as_object_mut().unwrap().remove(field);
            assert!(
                frame("notifications/events/event", &params, true).is_err(),
                "accepted missing {field}"
            );
        }
    }

    #[test]
    fn standard_event_retains_scalar_and_null_payloads() {
        for data in [Value::Null, json!("payload"), json!([1, 2])] {
            let mut params = waltr_event("transition-1", "checkpoint-1");
            params["data"] = data.clone();
            let Frame::Deliver { event, .. } =
                frame("notifications/events/event", &params, true).unwrap()
            else {
                panic!("expected delivery");
            };
            assert_eq!(event["data"], data);
        }
    }

    #[test]
    fn malformed_event_or_error_stops_progress_and_backoff_is_bounded() {
        assert!(frame("notifications/events/event", &json!({"event":{}}), false).is_err());
        assert!(
            frame(
                "notifications/events/event",
                &json!({"cursor":"next"}),
                true
            )
            .is_err()
        );
        assert!(
            frame(
                "notifications/events/error",
                &json!({"cursor":"next"}),
                true
            )
            .is_err()
        );
        assert!(backoff(1) > backoff(0));
        assert_eq!(backoff(u32::MAX), Duration::from_secs(64));
    }
}
