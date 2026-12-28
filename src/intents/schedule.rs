use super::{Result, invalid};
use crate::internal;
use serde_json::Value;
use sqlx::PgConnection;

pub(super) const DAY: i64 = 86_400_000;
pub(super) const GRACE: i64 = 900_000;

pub(super) fn duration(value: &Value) -> Result<i64> {
    let value = value.as_str().ok_or_else(invalid)?;
    let (number, unit) = value
        .split_at_checked(value.len().saturating_sub(1))
        .ok_or_else(invalid)?;
    let unit = match unit {
        "s" => 1000,
        "m" => 60_000,
        "h" => 3_600_000,
        "d" => DAY,
        _ => return Err(invalid()),
    };
    number
        .parse::<i64>()
        .ok()
        .and_then(|n| n.checked_mul(unit))
        .filter(|n| (1000..=366 * DAY).contains(n))
        .ok_or_else(invalid)
}

pub(super) fn instant(value: &Value) -> Result<i64> {
    value
        .as_i64()
        .or_else(|| {
            let text = value.as_str()?;
            if !text.ends_with('Z') && !text.get(11..)?.contains(['+', '-']) {
                return None;
            }
            let ts = text.parse::<prost_types::Timestamp>().ok()?;
            ts.seconds
                .checked_mul(1000)?
                .checked_add(i64::from(ts.nanos / 1_000_000))
        })
        .filter(|n| (0..=253_402_300_799_999).contains(n))
        .ok_or_else(invalid)
}

fn field(text: &str, first: i32, last: i32) -> Result<Vec<i32>> {
    let number = |s: &str| {
        s.parse::<i32>()
            .ok()
            .filter(|n| (first..=last).contains(n))
            .ok_or_else(invalid)
    };
    let mut out = std::collections::BTreeSet::new();
    for token in text.split(',') {
        let (range, step) = match token.split_once('/') {
            Some((range, step)) => (
                range,
                step.parse::<usize>()
                    .ok()
                    .filter(|s| (1..=60).contains(s))
                    .ok_or_else(invalid)?,
            ),
            None => (token, 1),
        };
        let (start, end) = if range == "*" {
            (first, last)
        } else if let Some((a, b)) = range.split_once('-') {
            (number(a)?, number(b)?)
        } else if step == 1 {
            (number(range)?, number(range)?)
        } else {
            return Err(invalid());
        };
        if start > end {
            return Err(invalid());
        }
        out.extend((start..=end).step_by(step));
    }
    Ok(out.into_iter().collect())
}

pub(super) fn zone(trigger: &Value) -> &str {
    trigger["timezone"].as_str().unwrap_or("UTC")
}

async fn cron(db: &mut PgConnection, trigger: &Value, after: i64) -> Result<i64> {
    let expression = trigger["cron"]
        .as_str()
        .filter(|s| s.len() <= 128)
        .ok_or_else(invalid)?;
    let parts = expression.split_ascii_whitespace().collect::<Vec<_>>();
    let [minute, hour, day, month, weekday] = parts.as_slice() else {
        return Err(invalid());
    };
    let weekdays = field(weekday, 0, 7)?
        .into_iter()
        .map(|n| n % 7)
        .collect::<Vec<_>>();
    sqlx::query_scalar::<_, Option<i64>>("SELECT intent_cron($1,$2,$3,$4,$5,$6,$7,$8)")
        .bind(after)
        .bind(zone(trigger))
        .bind(field(minute, 0, 59)?)
        .bind(field(hour, 0, 23)?)
        .bind(field(day, 1, 31)?)
        .bind(field(month, 1, 12)?)
        .bind(weekdays)
        .bind(!day.starts_with('*') && !weekday.starts_with('*'))
        .fetch_one(db)
        .await
        .map_err(internal)?
        .ok_or_else(invalid)
}

fn clock(text: &str) -> bool {
    text.len() == 5
        && text.split_once(':').is_some_and(|(h, m)| {
            h.len() == 2
                && m.len() == 2
                && h.bytes().chain(m.bytes()).all(|b| b.is_ascii_digit())
                && h < "24"
                && m < "60"
        })
}

pub(super) async fn first(db: &mut PgConnection, def: &Value, now: i64) -> Result<Option<i64>> {
    let t = &def["trigger"];
    super::only(
        t,
        &[
            "at",
            "after",
            "every",
            "cron",
            "timezone",
            "event",
            "duration",
            "inactivity",
        ],
    )?;
    if ["at", "after", "every", "cron", "event"]
        .iter()
        .filter(|key| t.get(**key).is_some())
        .count()
        != 1
        || (t.get("duration").is_some() && t.get("inactivity").is_some())
        || (t.get("event").is_none()
            && (t.get("duration").is_some() || t.get("inactivity").is_some()))
        || (t.get("timezone").is_none()
            && (t.get("cron").is_some()
                || def.get("quietHours").is_some()
                || def.get("exceptions").is_some()))
    {
        return Err(invalid());
    }
    if let Some(v) = t.get("timezone") {
        let z = v
            .as_str()
            .filter(|s| s.len() <= 80 && (*s == "UTC" || s.contains('/')))
            .ok_or_else(invalid)?;
        if !sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT FROM pg_timezone_names WHERE name=$1)",
        )
        .bind(z)
        .fetch_one(&mut *db)
        .await
        .map_err(internal)?
        {
            return Err(invalid());
        }
    }
    if let Some(v) = def.get("quietHours") {
        super::only(v, &["start", "end"])?;
        if !v["start"].as_str().is_some_and(clock)
            || !v["end"].as_str().is_some_and(clock)
            || v["start"] == v["end"]
        {
            return Err(invalid());
        }
    }
    if let Some(dates) = def.get("exceptions") {
        for date in dates
            .as_array()
            .filter(|a| a.len() <= 128)
            .ok_or_else(invalid)?
        {
            let s = date
                .as_str()
                .filter(|s| s.len() == 10)
                .ok_or_else(invalid)?;
            format!("{s}T00:00:00Z")
                .parse::<prost_types::Timestamp>()
                .map_err(|_| invalid())?;
        }
    }
    if let Some(end) = def.get("endAt")
        && instant(end)? <= now
    {
        return Err(invalid());
    }
    let next = if let Some(at) = t.get("at") {
        if let Some(local) = at
            .as_str()
            .filter(|s| s.len() == 16 && s.as_bytes()[10] == b'T')
        {
            if t.get("timezone").is_none() {
                return Err(invalid());
            }
            format!("{local}:00Z")
                .parse::<prost_types::Timestamp>()
                .map_err(|_| invalid())?;
            sqlx::query_scalar::<_, Option<i64>>("SELECT intent_local($1::text::timestamp,$2)")
                .bind(local)
                .bind(zone(t))
                .fetch_one(&mut *db)
                .await
                .map_err(|_| invalid())?
                .ok_or_else(|| tonic::Status::invalid_argument("This local time does not exist"))?
        } else {
            instant(at)?
        }
    } else if let Some(after) = t.get("after") {
        now + duration(after)?
    } else if let Some(every) = t.get("every") {
        let delta = duration(every)?;
        if delta < 60_000 {
            return Err(invalid());
        }
        now + delta
    } else if t.get("cron").is_some() {
        cron(db, t, now).await?
    } else {
        if let Some(wait) = t.get("duration").or_else(|| t.get("inactivity")) {
            if duration(wait)? > 29 * DAY
                || !matches!(
                    t["event"]["name"].as_str(),
                    Some("record.created" | "record.updated")
                )
            {
                return Err(invalid());
            }
            if t.get("duration").is_some() && t["event"]["arguments"]["where"]["op"] != "changedTo"
            {
                return Err(invalid());
            }
        }
        return Ok(None);
    };
    if next <= now || expired(def, next)? {
        return Err(invalid());
    }
    Ok(Some(next))
}

pub(super) fn expired(def: &Value, now: i64) -> Result<bool> {
    Ok(def
        .get("endAt")
        .map(instant)
        .transpose()?
        .is_some_and(|end| now >= end))
}

pub(super) async fn following(
    db: &mut PgConnection,
    t: &Value,
    anchor: i64,
    now: i64,
) -> Result<Option<i64>> {
    if let Some(v) = t.get("every") {
        let period = duration(v)?;
        Ok(Some(anchor + ((now - anchor).max(0) / period + 1) * period))
    } else if t.get("cron").is_some() {
        Ok(Some(cron(db, t, now).await?))
    } else {
        Ok(None)
    }
}

pub(super) async fn quiet(db: &mut PgConnection, def: &Value, now: i64) -> Result<bool> {
    if def.get("quietHours").is_none() && def.get("exceptions").is_none() {
        return Ok(false);
    }
    let local: String = sqlx::query_scalar(
        "SELECT to_char(to_timestamp($1::bigint/1000.0) AT TIME ZONE $2,'YYYY-MM-DD HH24:MI')",
    )
    .bind(now)
    .bind(zone(&def["trigger"]))
    .fetch_one(db)
    .await
    .map_err(internal)?;
    let (date, time) = local.split_once(' ').ok_or_else(invalid)?;
    if def["exceptions"]
        .as_array()
        .is_some_and(|days| days.iter().any(|day| day == date))
    {
        return Ok(true);
    }
    let q = &def["quietHours"];
    let (Some(start), Some(end)) = (q["start"].as_str(), q["end"].as_str()) else {
        return Ok(false);
    };
    Ok(if start < end {
        time >= start && time < end
    } else {
        time >= start || time < end
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn bounds() {
        assert_eq!(duration(&json!("30m")).unwrap(), 1_800_000);
        for bad in ["", "0m", "10", "-5s", "367d", "1µ", "99999999999999999h"] {
            assert!(duration(&json!(bad)).is_err())
        }
        assert_eq!(field("1-5/2,5,7", 0, 7).unwrap(), [1, 3, 5, 7]);
        for bad in ["*", "1-0", "*/0", "1-9", "1,"] {
            assert_eq!(field(bad, 0, 7).is_ok(), bad == "*");
        }
        assert!(clock("23:59") && !clock("24:00") && !clock("+1:01"));
        assert!(instant(&json!("2026-05-01T04:00:00")).is_err());
    }
}
