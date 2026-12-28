mod web;

use crate::{
    OWNER, access,
    queue::{self, Kind, Queue},
    stores,
};
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::{env, path::PathBuf, sync::OnceLock, time::Duration};
use tokio::time;
use tonic::Status;
use uuid::Uuid;
use web::{Sender, Subscription};

static SENDER: OnceLock<Sender> = OnceLock::new();

pub async fn init(db: PgPool) -> Result<()> {
    let mut queue = Queue::open(Kind::Notifications).await?;
    let path = PathBuf::from(env::var_os("OAUTH_KEY_PATH").unwrap_or_else(|| ".oauth.key".into()))
        .with_file_name(".vapid.key");
    let subject =
        env::var("VAPID_SUBJECT").unwrap_or_else(|_| "mailto:admin@example.invalid".into());
    ensure!(
        SENDER.set(Sender::load(&path, subject)?).is_ok(),
        "Web Push already initialized"
    );
    tokio::spawn(async move {
        let mut cleanup = time::Instant::now();
        loop {
            if time::Instant::now() >= cleanup {
                cleanup = time::Instant::now() + Duration::from_secs(3600);
                for sql in [
                    "DELETE FROM notification_proposals WHERE expires_at<=now()",
                    "DELETE FROM intent_proposals WHERE expires_at<=now()",
                    "DELETE FROM intent_occurrences WHERE created_at<now()-interval '30 days'",
                    "DELETE FROM intents WHERE status IN ('finished','cancelled') AND updated_at<now()-interval '30 days'",
                    "UPDATE notification_deliveries SET payload=NULL WHERE status='sent' AND payload IS NOT NULL AND finished_at<now()-interval '1 day'",
                ] {
                    if let Err(e) = sqlx::query(sql).execute(&db).await {
                        eprintln!("push cleanup: {e}");
                    }
                }
                if let Err(e) = sqlx::query("DELETE FROM notification_deliveries WHERE finished_at < now()-interval '30 days'").execute(&db).await {
                    eprintln!("push cleanup: {e}");
                }
            }
            let sender = SENDER.get().expect("Web Push initialized");
            let job = next(
                &mut queue,
                &db,
                sender,
                crate::rules::permitted,
                |request| sender.send(request),
            );
            match time::timeout(Duration::from_secs(30), job).await {
                Ok(Ok(true)) => continue,
                Ok(Ok(false)) => (),
                Ok(Err(err)) => eprintln!("push queue: {err}"),
                Err(_) => eprintln!("push queue timeout"),
            }
            time::sleep(Duration::from_millis(500)).await;
        }
    });
    Ok(())
}

pub fn public_key() -> String {
    SENDER.get().expect("Web Push initialized").public_key()
}

pub async fn register(db: &PgPool, installation: Uuid, subscription: Value) -> Result<(), Status> {
    if subscription.to_string().len() > 8192 || Subscription::validate(&subscription).is_err() {
        return Err(Status::invalid_argument(
            "Invalid or unsupported Web Push subscription",
        ));
    }
    let mut tx = db.begin().await.map_err(crate::internal)?;
    let enrolled = sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM installations WHERE id=$1 AND actor=$2
        AND actor NOT IN ('','public') AND owner_id=$3 AND paired AND expires_at>now() FOR UPDATE",
    )
    .bind(installation)
    .bind(access::actor())
    .bind(OWNER)
    .fetch_optional(&mut *tx)
    .await
    .map_err(crate::internal)?;
    if enrolled.is_none() {
        return Err(Status::permission_denied("Device not enrolled"));
    }
    sqlx::query(
        "DELETE FROM installations WHERE id IN (SELECT installation_id FROM push_subscriptions
        WHERE installation_id<>$1 AND subscription->>'endpoint'=$2)",
    )
    .bind(installation)
    .bind(subscription["endpoint"].as_str())
    .execute(&mut *tx)
    .await
    .map_err(crate::internal)?;
    sqlx::query("INSERT INTO push_subscriptions (installation_id, subscription) VALUES ($1,$2)
        ON CONFLICT (installation_id) DO UPDATE SET subscription=excluded.subscription,revision=gen_random_uuid()
        WHERE push_subscriptions.subscription IS DISTINCT FROM excluded.subscription")
        .bind(installation).bind(subscription).execute(&mut *tx).await
        .map_err(|_| Status::internal("Cannot register subscription"))?;
    tx.commit().await.map_err(crate::internal)?;
    Ok(())
}

pub async fn enqueue(
    db: &PgPool,
    installation: Uuid,
    rule: &str,
    generation: &str,
    dedup: &str,
    payload: &Value,
) -> Result<()> {
    sqlx::query(
        "INSERT INTO notification_deliveries(installation_id,rule_id,dedup,binding,payload,actor,enrollment,event_seq)
        SELECT installation_id,r.id,sha256(convert_to($3,'UTF8')),
            sha256(convert_to(r.updated_at::text,'UTF8')),$4,i.actor,s.revision,
            CASE WHEN r.connection_id='artifacts' THEN $6::bigint END
        FROM notification_rules r JOIN push_subscriptions s USING (installation_id)
        JOIN installations i ON i.id=r.installation_id
        WHERE installation_id=$1 AND r.id=$2 AND r.updated_at::text=$5 AND r.paused IS NULL
            AND i.paired AND i.expires_at>now() AND i.actor NOT IN ('','public')
        ON CONFLICT DO NOTHING",
    )
    .bind(installation)
    .bind(rule)
    .bind(dedup)
    .bind(payload)
    .bind(generation)
    .bind(dedup.parse::<i64>().ok())
    .execute(db)
    .await?;
    Ok(())
}

#[derive(Debug, PartialEq)]
enum Outcome {
    Done(&'static str),
    Retry(i32),
}

fn outcome(status: Option<u16>, attempt: i32) -> Outcome {
    match status {
        Some(200..=299) => Outcome::Done("sent"),
        Some(404 | 410) => Outcome::Done("stale"),
        None | Some(408 | 429 | 500..=599) if attempt < 5 => {
            Outcome::Retry(5_i32.pow(attempt as u32))
        }
        _ => Outcome::Done("failed"),
    }
}

fn reference(id: Uuid) -> Value {
    json!({"delivery":id})
}

async fn authorized(
    db: &PgPool,
    installation: Uuid,
    actor: &str,
    rule: Option<&str>,
    seq: Option<i64>,
    occurrence: Option<Uuid>,
    permitted: impl AsyncFn(&PgPool, Uuid, &str) -> Result<bool>,
) -> Result<bool> {
    if let Some(occurrence) = occurrence {
        return crate::intents::permitted(db, installation, actor, occurrence, seq).await;
    }
    let Some(rule) = rule else {
        return Ok(sqlx::query_scalar("SELECT EXISTS(SELECT FROM notification_rules WHERE installation_id=$1 AND paused IS NOT NULL)")
            .bind(installation).fetch_one(db).await?);
    };
    if !access::as_actor(actor.to_owned(), permitted(db, installation, rule)).await? {
        return Ok(false);
    }
    if let Some(seq) = seq {
        let event = sqlx::query_scalar::<_, Value>(
            "SELECT event FROM store_events WHERE owner_id=$1 AND seq=$2",
        )
        .bind(OWNER)
        .bind(seq)
        .fetch_optional(db)
        .await?;
        let Some(event) = event else { return Ok(false) };
        return Ok(stores::event_allowed(db, actor, &event).await);
    }
    Ok(true)
}

pub async fn claim(
    db: &PgPool,
    headers: &axum::http::HeaderMap,
    origin: &str,
    id: Uuid,
    endpoint: &str,
) -> Result<Option<Value>> {
    type Delivery = (
        Uuid,
        Uuid,
        String,
        Option<String>,
        Option<i64>,
        Option<Value>,
        Option<Uuid>,
    );
    let row:Option<Delivery>=sqlx::query_as(
        "SELECT i.id,i.artifact_id,i.actor,d.rule_id,d.event_seq,d.payload,d.occurrence
         FROM notification_deliveries d JOIN installations i ON i.id=d.installation_id
         JOIN push_subscriptions s ON s.installation_id=i.id
         WHERE d.id=$1 AND i.origin=$2 AND i.owner_id=$3 AND i.actor=d.actor AND i.paired AND i.expires_at>now()
           AND d.claimed_at IS NULL AND s.revision=d.enrollment AND s.subscription->>'endpoint'=$4")
        .bind(id).bind(origin).bind(OWNER).bind(endpoint).fetch_optional(db).await?;
    let Some((installation, artifact, actor, rule, seq, payload, occurrence)) = row else {
        return Ok(None);
    };
    if crate::consent::review_actor(db, headers, origin, artifact)
        .await
        .as_deref()
        != Ok(actor.as_str())
        || !authorized(
            db,
            installation,
            &actor,
            rule.as_deref(),
            seq,
            occurrence,
            crate::rules::permitted,
        )
        .await?
    {
        return Ok(None);
    }
    // A push can arrive before the provider's HTTP response. Claim once, even
    // on retries, and discard content immediately after the device reads it.
    let result=sqlx::query("UPDATE notification_deliveries d SET claimed_at=now(),payload=NULL
        FROM installations i JOIN push_subscriptions s ON s.installation_id=i.id
        WHERE d.id=$1 AND d.claimed_at IS NULL AND d.installation_id=i.id AND i.id=$2 AND i.actor=$3
          AND i.actor=d.actor AND i.paired AND i.expires_at>now() AND s.revision=d.enrollment
          AND intent_receipt_valid(d)
          AND ((d.status='sent' AND d.finished_at>now()-interval '1 day') OR (d.status='queued' AND d.attempts>0))
          AND (d.rule_id IS NULL OR EXISTS(SELECT FROM notification_rules r WHERE r.installation_id=i.id AND r.id=d.rule_id
             AND r.paused IS NULL AND (r.connection_id<>'artifacts' OR d.event_seq IS NOT NULL)
             AND d.binding=sha256(convert_to(r.updated_at::text,'UTF8'))))")
        .bind(id).bind(installation).bind(&actor).execute(db).await?;
    if result.rows_affected() != 1 {
        return Ok(None);
    }
    Ok(if rule.is_none() && occurrence.is_none() {
        Some(json!({"system":true}))
    } else {
        payload
    })
}

async fn next<F: Future<Output = Option<u16>>>(
    queue: &mut Queue,
    db: &PgPool,
    sender: &Sender,
    permitted: impl AsyncFn(&PgPool, Uuid, &str) -> Result<bool>,
    send: impl FnOnce(reqwest::Request) -> F,
) -> Result<bool> {
    let Some((message, id)) = queue.pull(db).await? else {
        return Ok(false);
    };
    let job = sqlx::query_as::<
        _,
        (
            Uuid,
            Option<String>,
            i32,
            Option<Uuid>,
            Option<Value>,
            bool,
            String,
            Option<i64>,
            Option<Uuid>,
        ),
    >(
        "UPDATE notification_deliveries d SET attempts=attempts+1,
         available_at=now()+interval '60 seconds',dispatch_at=now()+interval '60 seconds'
         FROM installations i LEFT JOIN push_subscriptions s ON s.installation_id=i.id
         WHERE d.id=$1 AND d.status='queued' AND i.id=d.installation_id AND d.available_at<=now()
         RETURNING d.installation_id,d.rule_id,d.attempts,s.revision,s.subscription,
         coalesce(i.paired AND i.expires_at>now() AND d.actor=i.actor AND d.enrollment=s.revision
            AND i.actor NOT IN ('','public'),false),coalesce(i.actor,''),d.event_seq,d.occurrence",
    )
    .bind(id)
    .fetch_optional(db)
    .await?;
    let Some((installation, rule, attempt, rev, sub, current, actor, seq, occurrence)) = job else {
        queue::ack(message).await?;
        return Ok(true);
    };
    let allowed = if current && attempt <= 5 {
        match authorized(
            db,
            installation,
            &actor,
            rule.as_deref(),
            seq,
            occurrence,
            permitted,
        )
        .await
        {
            Ok(allowed) => allowed,
            Err(err) if occurrence.is_some() => {
                // No provider call was made. Keep the attempt budget for delivery.
                sqlx::query("UPDATE notification_deliveries SET attempts=attempts-1,
                    available_at=now()+interval '10 seconds',dispatch_at=now()+interval '10 seconds'
                    WHERE id=$1 AND status='queued' AND attempts=$2 AND available_at>clock_timestamp()")
                    .bind(id).bind(attempt).execute(db).await?;
                queue::ack(message).await?;
                return Err(err);
            }
            Err(err) => return Err(err),
        }
    } else {
        false
    };
    let result = if attempt > 5 {
        Outcome::Done("failed")
    } else if !allowed {
        Outcome::Done("cancelled")
    } else if let Some(subscription) = sub.and_then(|v| Subscription::parse(&v).ok()) {
        let payload = reference(id);
        match sender.request(&subscription, payload.to_string().as_bytes()) {
            Ok(request) => {
                let valid:bool=sqlx::query_scalar("SELECT EXISTS(SELECT FROM notification_deliveries d
                        JOIN installations i ON i.id=d.installation_id
                        JOIN push_subscriptions s ON s.installation_id=d.installation_id
                        WHERE d.id=$1 AND d.status='queued' AND i.actor=d.actor AND i.paired AND i.expires_at>now()
                        AND s.revision=d.enrollment AND s.revision=$2 AND i.owner_id=$3
                        AND d.attempts=$4 AND d.available_at>clock_timestamp() AND d.claimed_at IS NULL
                        AND intent_receipt_valid(d)
                        AND (d.rule_id IS NULL OR EXISTS(SELECT FROM notification_rules r
                            WHERE r.installation_id=i.id AND r.id=d.rule_id AND r.paused IS NULL
                            AND (r.connection_id<>'artifacts' OR d.event_seq IS NOT NULL)
                            AND d.binding=sha256(convert_to(r.updated_at::text,'UTF8')))))")
                        .bind(id).bind(rev).bind(OWNER).bind(attempt).fetch_one(db).await?;
                if valid {
                    outcome(send(request).await, attempt)
                } else {
                    Outcome::Done("cancelled")
                }
            }
            Err(_) => Outcome::Done("failed"),
        }
    } else {
        Outcome::Done("stale")
    };
    let mut tx = db.begin().await?;
    match result {
        Outcome::Retry(delay) => {
            sqlx::query("UPDATE notification_deliveries SET available_at=now()+make_interval(secs=>$2::int),
                dispatch_at=now()+make_interval(secs=>$2::int)
                WHERE id=$1 AND status='queued' AND attempts=$3 AND available_at>clock_timestamp()")
                .bind(id)
                .bind(delay)
                .bind(attempt)
                .execute(&mut *tx)
                .await?;
        }
        Outcome::Done(status) => {
            let changed=sqlx::query(
                "UPDATE notification_deliveries SET status=$2,payload=CASE WHEN $2='sent' THEN payload END,finished_at=now()
                WHERE id=$1 AND status='queued' AND attempts=$3 AND available_at>clock_timestamp()",
            )
            .bind(id)
            .bind(status)
            .bind(attempt)
            .execute(&mut *tx)
            .await?;
            if status == "stale" && changed.rows_affected() == 1 {
                sqlx::query(
                    "WITH expired AS (
                        DELETE FROM push_subscriptions WHERE revision=$1 AND installation_id=$2
                        RETURNING installation_id
                    ) UPDATE notification_rules SET paused='expired',cursor=NULL,updated_at=clock_timestamp()
                       WHERE installation_id IN (SELECT installation_id FROM expired)",
                )
                .bind(rev)
                .bind(installation)
                .execute(&mut *tx)
                .await?;
            }
        }
    }
    tx.commit().await?;
    queue::ack(message).await?;
    Ok(true)
}

#[cfg(test)]
pub(crate) mod tests;
