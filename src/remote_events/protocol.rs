use anyhow::{Result, bail, ensure};
use serde_json::{Value, json};
use std::time::Duration;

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
        event: &'a Value,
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
            let event = &params["event"];
            ensure!(event.is_object(), "invalid event");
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
                ],
            ),
            (
                Some("b"),
                vec![
                    ("active", json!({"cursor":"head"})),
                    ("terminated", json!({})),
                ],
            ),
            (
                Some("b"),
                vec![
                    ("event", json!({"cursor":"c","event":{"id":"1"}})),
                    ("heartbeat", json!({"cursor":"d"})),
                ],
            ),
            (
                Some("d"),
                vec![
                    ("active", json!({"cursor":"e","truncated":true})),
                    ("event", json!({"cursor":"f","event":{"id":"old"}})),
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
            ["id:1".to_owned(), "cursor:g".to_owned()].into()
        );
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
