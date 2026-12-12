mod web;

use anyhow::{Result, ensure};
use serde_json::Value;
use sqlx::PgPool;
use std::{env, path::PathBuf, sync::OnceLock, time::Duration};
use tokio::time;
use tonic::Status;
use uuid::Uuid;
use web::{Sender, Subscription};

static SENDER: OnceLock<Sender> = OnceLock::new();

pub async fn init(db: PgPool) -> Result<()> {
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
                if let Err(e) = sqlx::query("DELETE FROM notification_deliveries WHERE finished_at < now()-interval '30 days'").execute(&db).await {
                    eprintln!("push cleanup: {e}");
                }
            }
            let sender = SENDER.get().expect("Web Push initialized");
            let job = next(&db, sender, crate::rules::permitted, |request| {
                sender.send(request)
            });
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
        ON CONFLICT (installation_id) DO UPDATE SET subscription=excluded.subscription,revision=gen_random_uuid()")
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
        "WITH inserted AS (
        INSERT INTO notification_deliveries(installation_id,rule_id,dedup,binding,payload)
        SELECT installation_id,id,sha256(convert_to($3,'UTF8')),
            sha256(convert_to(jsonb_build_array(connection_id,definition)::text,'UTF8')),$4
        FROM notification_rules JOIN push_subscriptions USING (installation_id)
        WHERE installation_id=$1 AND id=$2 AND updated_at::text=$5
        ON CONFLICT DO NOTHING RETURNING id
    ) SELECT pgmq.send('notifications',jsonb_build_object('id',id)) FROM inserted",
    )
    .bind(installation)
    .bind(rule)
    .bind(dedup)
    .bind(payload)
    .bind(generation)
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

async fn next<F: Future<Output = Option<u16>>>(
    db: &PgPool,
    sender: &Sender,
    permitted: impl AsyncFn(&PgPool, Uuid, &str) -> Result<bool>,
    send: impl FnOnce(reqwest::Request) -> F,
) -> Result<bool> {
    let Some((msg, id)) = sqlx::query_as::<_, (i64, Uuid)>(
        "SELECT msg_id,(message->>'id')::uuid FROM pgmq.read('notifications',60,1)",
    )
    .fetch_optional(db)
    .await?
    else {
        return Ok(false);
    };
    let job = sqlx::query_as::<_, (Uuid,String,i32,Value,Option<Uuid>,Option<Value>,bool,String)>(
        "UPDATE notification_deliveries d SET attempts=attempts+1
         FROM notification_rules r LEFT JOIN push_subscriptions s USING (installation_id)
         WHERE d.id=$1 AND d.status='queued' AND r.installation_id=d.installation_id AND r.id=d.rule_id
         RETURNING d.installation_id,d.rule_id,d.attempts,d.payload,s.revision,s.subscription,
         d.binding=sha256(convert_to(jsonb_build_array(r.connection_id,r.definition)::text,'UTF8')), r.updated_at::text"
    ).bind(id).fetch_optional(db).await?;
    let mut revision = None;
    let result = if let Some((
        installation,
        rule,
        attempt,
        payload,
        rev,
        sub,
        current,
        generation,
    )) = job
    {
        revision = rev;
        if attempt > 5 {
            Outcome::Done("failed")
        } else if !current || !permitted(db, installation, &rule).await? {
            Outcome::Done("cancelled")
        } else if let Some(subscription) = sub.and_then(|v| Subscription::parse(&v).ok()) {
            match sender.request(&subscription, payload.to_string().as_bytes()) {
                Ok(request) => {
                    let valid:bool=sqlx::query_scalar("SELECT EXISTS(SELECT FROM notification_deliveries d
                        JOIN notification_rules r ON r.installation_id=d.installation_id AND r.id=d.rule_id
                        JOIN push_subscriptions s ON s.installation_id=d.installation_id
                        WHERE d.id=$1 AND d.status='queued' AND r.updated_at::text=$2 AND s.revision=$3)")
                        .bind(id).bind(generation).bind(rev).fetch_one(db).await?;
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
        }
    } else {
        // Cascading deletes can leave a queue message without a delivery.
        Outcome::Done("cancelled")
    };
    let mut tx = db.begin().await?;
    match result {
        Outcome::Retry(delay) => {
            sqlx::query("SELECT pgmq.set_vt('notifications',$1::bigint,$2::integer)")
                .bind(msg)
                .bind(delay)
                .execute(&mut *tx)
                .await?;
        }
        Outcome::Done(status) => {
            if status == "stale" {
                sqlx::query(
                    "DELETE FROM push_subscriptions WHERE revision=$1 AND installation_id=
                    (SELECT installation_id FROM notification_deliveries WHERE id=$2)",
                )
                .bind(revision)
                .bind(id)
                .execute(&mut *tx)
                .await?;
            }
            sqlx::query(
                "UPDATE notification_deliveries SET status=$2,payload=NULL,finished_at=now()
                WHERE id=$1 AND status='queued'",
            )
            .bind(id)
            .bind(status)
            .execute(&mut *tx)
            .await?;
            sqlx::query("SELECT pgmq.delete('notifications',$1::bigint)")
                .bind(msg)
                .execute(&mut *tx)
                .await?;
        }
    }
    tx.commit().await?;
    Ok(true)
}

#[cfg(test)]
mod tests;
