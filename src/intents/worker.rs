use super::{authority, clock, schedule};
use crate::{OWNER, events, stores};
use serde_json::Value;
use sqlx::{PgConnection, PgPool, Row, postgres::PgRow};
use std::time::Duration;
use uuid::Uuid;

pub async fn run(db: PgPool) {
    loop {
        match tick(&db, None).await {
            Ok(true) => continue,
            Ok(false) => (),
            Err(e) => eprintln!("reminder worker: {e}"),
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

struct Intent {
    key: Uuid,
    actor: String,
    revision: i32,
    next: Option<i64>,
    snooze: Option<i64>,
    cursor: Option<i64>,
    count: i32,
    def: Value,
    grant: Uuid,
}
impl Intent {
    fn load(row: &PgRow) -> Self {
        Self {
            key: row.get("key"),
            actor: row.get("actor"),
            revision: row.get("revision"),
            next: row.get("next_ms"),
            snooze: row.get("snooze_ms"),
            cursor: row.get("cursor"),
            count: row.get("count"),
            def: row.get("definition"),
            grant: row.get("grant_id"),
        }
    }
    fn exhausted(&self) -> bool {
        self.def["limit"]
            .as_i64()
            .is_some_and(|n| i64::from(self.count) >= n)
    }

    async fn record(
        &mut self,
        tx: &mut PgConnection,
        now: i64,
        at: i64,
        seq: Option<i64>,
        forced: Option<&str>,
    ) -> anyhow::Result<()> {
        let source = seq.map_or_else(|| format!("time:{at}"), |s| format!("event:{s}"));
        let skipped = now - at > schedule::GRACE
            || schedule::quiet(tx, &self.def, at).await?
            || schedule::quiet(tx, &self.def, now).await?;
        let outcome = forced.unwrap_or(if skipped {
            "skipped"
        } else if now - at > 5000 {
            "late"
        } else {
            "fired"
        });
        let id: Option<Uuid> = sqlx::query_scalar(
            "INSERT INTO intent_occurrences(intent,revision,grant_id,scheduled_ms,source,outcome)
            VALUES($1,$2,$3,$4,$5,$6) ON CONFLICT DO NOTHING RETURNING id",
        )
        .bind(self.key)
        .bind(self.revision)
        .bind(self.grant)
        .bind(at)
        .bind(source)
        .bind(outcome)
        .fetch_optional(&mut *tx)
        .await?;
        let Some(id) = id else { return Ok(()) };
        if matches!(outcome, "fired" | "late") {
            sqlx::query("INSERT INTO notification_deliveries(installation_id,actor,dedup,binding,enrollment,occurrence,payload,event_seq)
                SELECT i.id,i.actor,uuid_send($2),uuid_send(e.grant_id),e.enrollment,$2,$3,$4
                FROM intent_devices e JOIN push_subscriptions s USING(installation_id)
                JOIN installations i ON i.id=e.installation_id JOIN intents t ON t.key=e.intent
                WHERE t.key=$1 AND i.paired AND i.expires_at>now() AND e.enrollment=s.revision
                    AND i.owner_id=t.owner_id AND i.artifact_id=t.artifact_id AND i.actor=t.actor ON CONFLICT DO NOTHING")
                .bind(self.key).bind(id).bind(&self.def["action"]["notify"]).bind(seq).execute(&mut *tx).await?;
            self.count += 1;
        }
        sqlx::query("UPDATE intents SET last_outcome=$2,updated_at=now(),count=$3 WHERE key=$1")
            .bind(self.key)
            .bind(outcome)
            .bind(self.count)
            .execute(tx)
            .await?;
        Ok(())
    }

    async fn stop(&mut self, tx: &mut PgConnection, now: i64, reason: &str) -> anyhow::Result<()> {
        let (state, outcome) = match reason {
            "completed" | "deleted" => ("cancelled", "cancelled"),
            "expired" => ("finished", "skipped"),
            "gap" | "unknown" => ("paused", "unknown"),
            _ => ("paused", "paused"),
        };
        self.record(tx, now, now, None, Some(outcome)).await?;
        sqlx::query(
            "UPDATE intents SET revision=revision+1,status=$2,pause_reason=$3,last_outcome=$4,
            updated_at=now() WHERE key=$1",
        )
        .bind(self.key)
        .bind(state)
        .bind(reason)
        .bind(outcome)
        .execute(tx)
        .await?;
        Ok(())
    }
}

pub(super) async fn tick(db: &PgPool, fake_now: Option<i64>) -> anyhow::Result<bool> {
    let now = match fake_now {
        Some(t) => t,
        None => clock(&mut *db.acquire().await?).await?,
    };
    let Some(row) = sqlx::query(
        "SELECT * FROM intents WHERE owner_id=$1 AND status='active'
        AND (coalesce(snooze_ms,next_ms)<=$2 OR check_at<=now())
        ORDER BY coalesce(snooze_ms,next_ms)<=$2 DESC NULLS LAST,
            CASE WHEN coalesce(snooze_ms,next_ms)<=$2 THEN coalesce(snooze_ms,next_ms) END,check_at,key LIMIT 1",
    )
    .bind(OWNER)
    .bind(now)
    .fetch_optional(db)
    .await?
    else {
        return Ok(false);
    };
    let mut item = Intent::load(&row);
    let mut stop = None;
    if schedule::expired(&item.def, now)? {
        stop = Some("expired")
    } else if let Err(err) = authority::current(
        db,
        &item.actor,
        row.get("artifact_id"),
        &item.def,
        row.get("purpose"),
    )
    .await
    {
        stop = Some(match err.code() {
            tonic::Code::NotFound => "deleted",
            tonic::Code::FailedPrecondition if err.message() == "Task completed" => "completed",
            tonic::Code::Internal | tonic::Code::Unavailable => return Err(err.into()),
            _ => "review",
        });
    }
    let batch = if let Some(cursor) = item.cursor
        && stop.is_none()
    {
        Some(EventBatch::read(db, &item, cursor, now).await?)
    } else {
        None
    };
    let mut tx = db.begin().await?;
    // Validate the snapshot after policy checks, without holding locks while
    // the store service needs a separate connection.
    let claimed=sqlx::query_scalar::<_,Uuid>("SELECT key FROM intents WHERE key=$1 AND status='active' AND revision=$2
        AND cursor IS NOT DISTINCT FROM $3 AND next_ms IS NOT DISTINCT FROM $4
        AND snooze_ms IS NOT DISTINCT FROM $5 AND (coalesce(snooze_ms,next_ms)<=$6 OR check_at<=now())
        FOR UPDATE SKIP LOCKED")
        .bind(item.key).bind(item.revision).bind(item.cursor).bind(item.next).bind(item.snooze).bind(now)
        .fetch_optional(&mut *tx).await?;
    if claimed.is_none() {
        return Ok(false);
    }
    if let Some(reason) = stop {
        item.stop(&mut tx, now, reason).await?;
    } else if let Some(batch) = batch {
        batch.apply(&mut tx, &mut item, now).await?;
    } else {
        if let Some(at) = item.snooze.or(item.next)
            && at <= now
        {
            let anchor = item.next.unwrap_or(at);
            let following = if item.snooze.is_some()
                && anchor > at
                && (item.def["trigger"].get("every").is_some()
                    || item.def["trigger"].get("cron").is_some())
            {
                Some(anchor)
            } else {
                schedule::following(&mut tx, &item.def["trigger"], anchor, now).await?
            };
            let at = if item.snooze.is_none()
                && let Some(period) = item.def["trigger"].get("every")
            {
                let step = schedule::duration(period)?;
                anchor + ((now - anchor) / step) * step
            } else {
                at
            };
            item.record(&mut tx, now, at, None, None).await?;
            item.next = following;
            item.snooze = None;
        }
        let finished = item.exhausted()
            || (item.snooze.is_none()
                && match item.next {
                    Some(t) => schedule::expired(&item.def, t)?,
                    None => true,
                });
        sqlx::query(
            "UPDATE intents SET status=CASE WHEN $2 THEN 'finished' ELSE 'active' END,
            next_ms=$3,snooze_ms=$4,check_at=now()+interval '30 seconds' WHERE key=$1",
        )
        .bind(item.key)
        .bind(finished)
        .bind(item.next)
        .bind(item.snooze)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(true)
}

struct EventBatch {
    events: Vec<(i64, Value, i64, bool)>,
    waits: Vec<(String, i64, i64, bool)>,
    through: i64,
    backlog: bool,
    gap: bool,
}

impl EventBatch {
    async fn read(db: &PgPool, item: &Intent, cursor: i64, now: i64) -> anyhow::Result<Self> {
        let filter = &item.def["trigger"]["event"];
        let args = &filter["arguments"];
        let filter_name = filter["name"].as_str().unwrap_or_default();
        let rows: Vec<(i64, Value, i64)> = sqlx::query_as(
            "SELECT seq,event,floor(extract(epoch FROM created_at)*1000)::bigint
            FROM store_events WHERE owner_id=$1 AND seq>$2 ORDER BY seq LIMIT 64",
        )
        .bind(OWNER)
        .bind(cursor)
        .fetch_all(db)
        .await?;
        let through = rows.last().map_or(cursor, |r| r.0);
        let backlog = rows.len() == 64;
        let gap: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT FROM store_event_floors WHERE owner_id=$1 AND seq>$2)",
        )
        .bind(OWNER)
        .bind(cursor)
        .fetch_one(db)
        .await?;
        let mut events = Vec::new();
        let mut waits = Vec::new();
        for (seq, event, at) in rows {
            if args["storeId"] != event["storeId"]
                || args
                    .get("collection")
                    .is_some_and(|c| *c != event["collection"])
            {
                continue;
            }
            let matched = events::matches(&event, filter_name, args);
            if !matched
                && item.def["trigger"].get("duration").is_none()
                && item.def["trigger"].get("inactivity").is_none()
            {
                continue;
            }
            let allowed = stores::event_allowed(db, &item.actor, &event).await;
            events.push((seq, event, at, allowed));
        }
        if !backlog {
            let due: Vec<(String, i64, i64, Option<Value>)> = sqlx::query_as(
                "SELECT w.record_id,w.event_seq,w.due_ms,e.event
                FROM intent_waits w LEFT JOIN store_events e ON e.seq=w.event_seq
                WHERE w.intent=$1 AND w.due_ms<=$2 ORDER BY w.due_ms LIMIT 32",
            )
            .bind(item.key)
            .bind(now)
            .fetch_all(db)
            .await?;
            for (record, seq, due, event) in due {
                let valid = if let Some(e) = event {
                    stores::event_allowed(db, &item.actor, &e).await
                } else {
                    false
                };
                waits.push((record, seq, due, valid));
            }
        }
        Ok(Self {
            events,
            waits,
            through,
            backlog,
            gap,
        })
    }

    async fn apply(self, tx: &mut PgConnection, item: &mut Intent, now: i64) -> anyhow::Result<()> {
        if self.gap {
            return item.stop(tx, now, "gap").await;
        }
        let trigger = item.def["trigger"].clone();
        let filter = &trigger["event"];
        let args = &filter["arguments"];
        let wait = trigger
            .get("duration")
            .or_else(|| trigger.get("inactivity"))
            .map(schedule::duration)
            .transpose()?;
        for (seq, event, at, allowed) in self.events {
            if item.exhausted() {
                break;
            }
            let matches =
                events::matches(&event, filter["name"].as_str().unwrap_or_default(), args);
            if let Some(delta) = wait {
                let Some(record) = event["recordId"].as_str() else {
                    continue;
                };
                let field = args["where"]["field"].as_str();
                let state = field.and_then(|f| event["after"].get(f));
                let lost = field.is_some() && state.is_none_or(Value::is_null);
                if !allowed
                    || event["name"] == "record.deleted"
                    || lost
                    || (trigger.get("duration").is_some() && state != Some(&args["where"]["value"]))
                {
                    let removed =
                        sqlx::query("DELETE FROM intent_waits WHERE intent=$1 AND record_id=$2")
                            .bind(item.key)
                            .bind(record)
                            .execute(&mut *tx)
                            .await?;
                    if removed.rows_affected() > 0
                        && (!allowed || lost || event["name"] == "record.deleted")
                    {
                        return item.stop(tx, now, "unknown").await;
                    }
                } else if matches {
                    let inserted=sqlx::query("INSERT INTO intent_waits(intent,record_id,event_seq,due_ms)
                        SELECT $1,$2,$3,$4 WHERE (SELECT count(*) FROM intent_waits WHERE intent=$1)<128
                        ON CONFLICT(intent,record_id) DO UPDATE SET event_seq=excluded.event_seq,due_ms=excluded.due_ms")
                        .bind(item.key).bind(record).bind(seq).bind(at+delta).execute(&mut *tx).await?;
                    if inserted.rows_affected() == 0 {
                        return item.stop(tx, now, "quota").await;
                    }
                }
            } else if allowed && matches {
                item.record(tx, now, at, Some(seq), None).await?;
            }
        }
        for (record, seq, due, valid) in self.waits {
            if item.exhausted() {
                break;
            }
            let removed = sqlx::query(
                "DELETE FROM intent_waits WHERE intent=$1 AND record_id=$2 AND event_seq=$3",
            )
            .bind(item.key)
            .bind(record)
            .bind(seq)
            .execute(&mut *tx)
            .await?;
            if removed.rows_affected() == 0 {
                continue;
            }
            if !valid {
                return item.stop(tx, now, "unknown").await;
            }
            item.record(tx, now, due, Some(seq), None).await?;
        }
        sqlx::query("UPDATE intents SET cursor=$2,status=CASE WHEN $3 THEN 'finished' ELSE 'active' END,
            check_at=now()+CASE WHEN $4 THEN interval '0' ELSE interval '1 second' END WHERE key=$1")
            .bind(item.key).bind(self.through).bind(item.exhausted()).bind(self.backlog).execute(tx).await?;
        Ok(())
    }
}

pub async fn permitted(
    db: &PgPool,
    installation: Uuid,
    actor: &str,
    occurrence: Uuid,
    seq: Option<i64>,
) -> anyhow::Result<bool> {
    let Some(row)=sqlx::query("SELECT t.artifact_id,t.definition,t.purpose,o.scheduled_ms
        FROM notification_deliveries d JOIN intent_occurrences o ON o.id=d.occurrence JOIN intents t ON t.key=o.intent
        WHERE d.occurrence=$1 AND d.installation_id=$2 AND t.actor=$3 AND t.owner_id=$4 AND intent_receipt_valid(d)")
        .bind(occurrence).bind(installation).bind(actor).bind(OWNER).fetch_optional(db).await? else {return Ok(false)};
    let def: Value = row.get("definition");
    let mut conn = db.acquire().await?;
    let now = clock(&mut conn).await?;
    let scheduled: i64 = row.get("scheduled_ms");
    if !(scheduled..=scheduled + schedule::GRACE).contains(&now)
        || schedule::expired(&def, now)?
        || schedule::quiet(&mut conn, &def, now).await?
    {
        return Ok(false);
    }
    drop(conn);
    if let Err(err) =
        authority::current(db, actor, row.get("artifact_id"), &def, row.get("purpose")).await
    {
        if matches!(err.code(), tonic::Code::Internal | tonic::Code::Unavailable) {
            return Err(err.into());
        }
        return Ok(false);
    }
    let t = &def["trigger"];
    let Some(seq) = seq else {
        return Ok(t.get("event").is_none());
    };
    let Some(event) = sqlx::query_scalar::<_, Value>(
        "SELECT event FROM store_events WHERE owner_id=$1 AND seq=$2",
    )
    .bind(OWNER)
    .bind(seq)
    .fetch_optional(db)
    .await?
    else {
        return Ok(false);
    };
    let args = &t["event"]["arguments"];
    if !events::matches(
        &event,
        t["event"]["name"].as_str().unwrap_or_default(),
        args,
    ) || !stores::event_allowed(db, actor, &event).await
    {
        return Ok(false);
    }
    if t.get("duration").is_some() || t.get("inactivity").is_some() {
        let later:Vec<Value>=sqlx::query_scalar("SELECT event FROM store_events WHERE owner_id=$1 AND seq>$2
            AND event->>'storeId'=$3 AND event->>'collection'=$4 AND event->>'recordId'=$5 ORDER BY seq LIMIT 65")
            .bind(OWNER).bind(seq).bind(event["storeId"].as_str()).bind(event["collection"].as_str()).bind(event["recordId"].as_str())
            .fetch_all(db).await?;
        if later.len() > 64 {
            return Ok(false);
        }
        for e in later {
            if e["name"] == "record.deleted"
                || args["where"]["field"]
                    .as_str()
                    .is_some_and(|f| e["after"].get(f).is_none_or(Value::is_null))
                || !stores::event_allowed(db, actor, &e).await
                || (t.get("duration").is_some()
                    && e["after"].get(args["where"]["field"].as_str().unwrap_or_default())
                        != Some(&args["where"]["value"]))
                || (t.get("inactivity").is_some()
                    && events::matches(&e, t["event"]["name"].as_str().unwrap_or_default(), args))
            {
                return Ok(false);
            }
        }
    }
    Ok(true)
}
