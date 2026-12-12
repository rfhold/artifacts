mod protocol;

use crate::{Storage, launch::Lease, oauth::Service, remote, rules};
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
        let keys = sqlx::query_as::<_, Key>(
            "SELECT installation_id,id FROM notification_rules WHERE connection_id <> 'artifacts'",
        )
        .fetch_all(&storage.db)
        .await;
        if let Ok(keys) = keys {
            for key in keys {
                running
                    .entry(key.clone())
                    .or_insert_with(|| tasks.spawn(watch(storage.db.clone(), oauth.clone(), key)));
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
    authorization: Option<String>,
}

async fn load(db: &PgPool, key: &Key) -> Result<Option<(Rule, Option<String>)>> {
    let row = sqlx::query_as(
        "SELECT r.connection_id,r.definition,r.updated_at::text,d.revision,o.status,r.cursor
         FROM notification_rules r JOIN installations i ON i.id=r.installation_id
         JOIN documents d ON d.owner_id=i.owner_id AND d.kind='connection' AND d.id::text=r.connection_id
         LEFT JOIN connection_oauth o ON o.owner_id=d.owner_id AND o.connection_id=d.id
         WHERE r.installation_id=$1 AND r.id=$2",
    )
    .bind(key.0)
    .bind(&key.1)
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
                _ = &mut work => break,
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
                    event,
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
