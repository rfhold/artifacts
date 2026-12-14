mod protocol;

use crate::{Storage, access, launch::Lease, oauth::Service, remote, rules};
use anyhow::{Result, ensure};
use futures::StreamExt;
use protocol::Frame;
use serde_json::Value;
use sqlx::PgPool;
use std::{collections::HashMap, time::Duration};
use tokio::{task::JoinSet, time};
use uuid::Uuid;

type Key = (Uuid, String);
const POLL: Duration = Duration::from_secs(5);

pub async fn run(storage: Storage, oauth: Service) {
    let mut tasks = JoinSet::new();
    let mut running = HashMap::new();
    loop {
        while tasks.try_join_next().is_some() {}
        running.retain(|_, task: &mut tokio::task::AbortHandle| !task.is_finished());
        let keys = sqlx::query_as::<_, (Uuid,String,String)>(
            "SELECT r.installation_id,r.id,i.actor FROM notification_rules r JOIN installations i ON i.id=r.installation_id
             JOIN push_subscriptions USING(installation_id) WHERE r.connection_id <> 'artifacts' AND r.paused IS NULL
             AND i.paired AND i.expires_at>now() AND i.actor NOT IN ('','public')",
        )
        .fetch_all(&storage.db)
        .await;
        if let Ok(keys) = keys {
            for (installation, id, actor) in keys {
                let key = (installation, id);
                running.entry(key.clone()).or_insert_with(|| {
                    tasks.spawn(access::as_actor(
                        actor,
                        watch(storage.db.clone(), oauth.clone(), key),
                    ))
                });
            }
        }
        time::sleep(POLL).await;
    }
}

#[derive(PartialEq)]
struct Rule {
    connection: String,
    definition: Value,
    version: String,
    revision: i32,
    authorization: Option<Uuid>,
}

async fn load(db: &PgPool, key: &Key) -> Result<Option<(Rule, Option<String>)>> {
    let row = sqlx::query_as(
        "SELECT r.connection_id,r.definition,r.updated_at::text,d.revision,o.grant_id,r.cursor
         FROM notification_rules r JOIN installations i ON i.id=r.installation_id
         JOIN push_subscriptions s USING(installation_id)
         JOIN documents d ON d.owner_id=i.owner_id AND d.kind='connection' AND d.id::text=r.connection_id
         LEFT JOIN connection_oauth o ON o.owner_id=d.owner_id AND o.connection_id=d.id AND o.actor=i.actor
         WHERE r.installation_id=$1 AND r.id=$2 AND i.actor=$3 AND r.paused IS NULL",
    )
    .bind(key.0)
    .bind(&key.1)
    .bind(access::actor())
    .fetch_optional(db)
    .await?;
    let Some((connection, definition, version, revision, authorization, cursor)) = row else {
        return Ok(None);
    };
    if !rules::permitted(db, key.0, &key.1).await? {
        return Ok(None);
    }
    Ok(Some((
        Rule {
            connection,
            definition,
            version,
            revision,
            authorization,
        },
        cursor,
    )))
}

async fn current(db: &PgPool, key: &Key, expected: &Rule) -> Result<bool> {
    Ok(load(db, key)
        .await?
        .is_some_and(|(rule, _)| rule == *expected))
}

async fn watch(db: PgPool, oauth: Service, key: Key) {
    let mut attempt = 0u32;
    loop {
        let Ok(Some((rule, cursor))) = load(&db, &key).await else {
            return;
        };
        let start = time::Instant::now();
        let work = listen(&db, &oauth, &key, &rule, cursor);
        tokio::pin!(work);
        loop {
            tokio::select! {
                result = &mut work => {
                    if let Err(error)=result
                        && error.downcast_ref::<tonic::Status>().is_some_and(|s|s.code()==tonic::Code::Unauthenticated)
                        && let Some(grant)=rule.authorization {
                        // A late 401 must never invalidate a replacement grant.
                        if let Err(error)=sqlx::query("UPDATE connection_oauth SET status='expired',grant_id=gen_random_uuid()
                            WHERE owner_id=$1 AND actor=$2 AND connection_id::text=$3 AND grant_id=$4 AND status='authorized'")
                            .bind(crate::OWNER).bind(access::actor()).bind(&rule.connection).bind(grant)
                            .execute(&db).await {
                            eprintln!("notification grant expiry: {error}");
                        }
                        return;
                    }
                    break
                },
                _ = time::sleep(POLL) => {
                    if !matches!(current(&db, &key, &rule).await, Ok(true)) {
                        return;
                    }
                }
            }
        }
        if start.elapsed() >= Duration::from_secs(60) {
            attempt = 0;
        }
        time::sleep(protocol::backoff(attempt)).await;
        attempt = attempt.saturating_add(1);
    }
}

async fn listen(
    db: &PgPool,
    oauth: &Service,
    key: &Key,
    rule: &Rule,
    mut cursor: Option<String>,
) -> Result<()> {
    let params = protocol::request(&rule.definition, cursor.as_deref())?;
    let mut messages = remote::stream(
        oauth,
        &rule.connection,
        "events/stream",
        params,
        Lease(db, None),
    )
    .await?;
    while let Some(message) = time::timeout(Duration::from_secs(180), messages.next()).await? {
        let (method, raw) = message?;
        let params = serde_json::from_str(&raw)?;
        let next = match protocol::frame(&method, &params, cursor.is_some())? {
            Frame::Ignore => continue,
            Frame::Reset => None,
            Frame::Checkpoint(c) => Some(c),
            Frame::Deliver {
                cursor,
                event,
                dedup,
            } => {
                ensure!(current(db, key, rule).await?, "notification rule changed");
                rules::deliver(
                    db,
                    key.0,
                    &key.1,
                    &rule.definition,
                    &rule.version,
                    event.as_ref(),
                    &dedup,
                )
                .await?;
                Some(cursor)
            }
        };
        // Commit only after durable enqueue. A crash between the two reuses the dedup key.
        if next != cursor.as_deref() {
            let result = sqlx::query(
                "UPDATE notification_rules SET cursor=$1
                 WHERE installation_id=$2 AND id=$3 AND updated_at::text=$4
                 AND connection_id=$5 AND definition=$6 AND cursor IS NOT DISTINCT FROM $7",
            )
            .bind(next)
            .bind(key.0)
            .bind(&key.1)
            .bind(&rule.version)
            .bind(&rule.connection)
            .bind(&rule.definition)
            .bind(&cursor)
            .execute(db)
            .await?;
            ensure!(result.rows_affected() == 1, "stale notification stream");
            cursor = next.map(str::to_owned);
        }
        if next.is_none() {
            eprintln!(
                "remote events truncated for installation {}; resuming live",
                key.0
            );
            return Ok(());
        }
    }
    Ok(())
}
