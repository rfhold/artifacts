use anyhow::{Result, anyhow, ensure};
use async_nats::jetstream::{
    self, Message,
    consumer::{AckPolicy, PullConsumer, pull},
    stream,
};
use futures::StreamExt;
use sqlx::PgPool;
use std::{env, ffi::OsStr, time::Duration};
use tokio::time::timeout;
use uuid::Uuid;

const IO: Duration = Duration::from_secs(5);

#[derive(Clone, Copy)]
pub enum Kind {
    Builds,
    Notifications,
}

impl Kind {
    fn subject(self, prefix: &str) -> Result<String> {
        ensure!(
            prefix.len() <= 64
                && prefix.split('.').all(|part| !part.is_empty()
                    && part
                        .bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())),
            "Invalid ARTIFACTS_QUEUE_PREFIX"
        );
        let suffix = match self {
            Self::Builds => "builds",
            Self::Notifications => "notifications",
        };
        Ok(format!("{prefix}.{suffix}.v1"))
    }
}

pub struct Queue {
    kind: Kind,
    subject: String,
    js: jetstream::Context,
    consumer: Option<PullConsumer>,
}

async fn options(file: Option<&OsStr>) -> Result<async_nats::ConnectOptions> {
    let options = async_nats::ConnectOptions::new().retry_on_initial_connect();
    match file {
        Some(path) => options
            .credentials_file(std::path::Path::new(path))
            .await
            .map_err(|_| anyhow!("Could not load NATS_CREDENTIALS_FILE")),
        None => Ok(options),
    }
}

impl Queue {
    #[cfg(test)]
    pub async fn fixture(kind: Kind) -> Result<Self> {
        let mut queue = Self::open(kind).await?;
        queue.subject = kind.subject(&format!("fixture.{}", Uuid::new_v4().simple()))?;
        Ok(queue)
    }

    #[cfg(test)]
    pub async fn duplicate(&self, id: Uuid) -> Result<()> {
        self.js
            .publish(self.subject.clone(), id.to_string().into())
            .await?
            .await?;
        Ok(())
    }

    pub async fn open(kind: Kind) -> Result<Self> {
        let prefix = match env::var("ARTIFACTS_QUEUE_PREFIX") {
            Err(env::VarError::NotPresent) => "artifacts".into(),
            value => value?,
        };
        let subject = kind.subject(&prefix)?;
        let options = options(env::var_os("NATS_CREDENTIALS_FILE").as_deref()).await?;
        let client = options
            .connect(env::var("NATS_URL")?)
            .await
            .map_err(|_| anyhow!("Cannot initialize NATS connection"))?;
        Ok(Self {
            kind,
            subject,
            js: jetstream::new(client),
            consumer: None,
        })
    }

    async fn provision(&self) -> Result<PullConsumer> {
        let config = stream::Config {
            name: self.subject.replace('.', "_").to_ascii_uppercase(),
            subjects: vec![self.subject.clone()],
            retention: stream::RetentionPolicy::WorkQueue,
            storage: stream::StorageType::File,
            discard: stream::DiscardPolicy::New,
            max_age: Duration::from_secs(3600),
            max_bytes: 16 * 1024 * 1024,
            ..Default::default()
        };
        let mut stream = self.js.get_or_create_stream(config.clone()).await?;
        let actual = &stream.info().await?.config;
        ensure!(
            actual.subjects == config.subjects
                && actual.retention == config.retention
                && actual.storage == config.storage
                && actual.discard == config.discard
                && actual.max_age == config.max_age
                && actual.max_bytes == config.max_bytes,
            "Incompatible job stream {}",
            config.name
        );
        let name = format!("{}_WORKER", config.name);
        let expected = pull::Config {
            durable_name: Some(name.clone()),
            filter_subject: self.subject.clone(),
            ack_policy: AckPolicy::Explicit,
            ack_wait: Duration::from_secs(150),
            max_ack_pending: 64,
            max_batch: 1,
            ..Default::default()
        };
        let mut consumer = stream
            .get_or_create_consumer(&name, expected.clone())
            .await?;
        let actual = &consumer.info().await?.config;
        ensure!(
            actual.durable_name == expected.durable_name
                && actual.filter_subject == expected.filter_subject
                && actual.ack_policy == expected.ack_policy
                && actual.ack_wait == expected.ack_wait
                && actual.max_batch == expected.max_batch
                && actual.max_ack_pending == expected.max_ack_pending,
            "Incompatible job consumer {name}"
        );
        Ok(consumer)
    }

    // Relay one ready row per pull. A crash before commit may duplicate
    // publication; the attempt lease is authoritative on every delivery.
    async fn dispatch(&self, db: &PgPool) -> Result<()> {
        let (select, mark) = match self.kind {
            Kind::Builds => (
                "SELECT id FROM builds WHERE status IN ('queued','running') AND actor IS NOT NULL
                 AND dispatch_at<=now() AND available_at<=now() ORDER BY dispatch_at,id
                 LIMIT 1 FOR UPDATE SKIP LOCKED",
                "UPDATE builds SET dispatch_at=now()+interval '90 seconds' WHERE id=$1",
            ),
            Kind::Notifications => (
                "SELECT id FROM notification_deliveries WHERE status='queued'
                 AND dispatch_at<=now() AND available_at<=now() ORDER BY dispatch_at,id
                 LIMIT 1 FOR UPDATE SKIP LOCKED",
                "UPDATE notification_deliveries SET dispatch_at=now()+interval '90 seconds' WHERE id=$1",
            ),
        };
        let mut tx = db.begin().await?;
        if let Some(id) = sqlx::query_scalar::<_, Uuid>(select)
            .fetch_optional(&mut *tx)
            .await?
        {
            let ack = self
                .js
                .publish(self.subject.clone(), id.to_string().into())
                .await?
                .await?;
            ensure!(
                ack.stream == self.subject.replace('.', "_").to_ascii_uppercase(),
                "Unexpected job stream"
            );
            sqlx::query(mark).bind(id).execute(&mut *tx).await?;
        }
        tx.commit().await?;
        Ok(())
    }

    pub async fn pull(&mut self, db: &PgPool) -> Result<Option<(Message, Uuid)>> {
        if self.consumer.is_none() {
            self.consumer = Some(timeout(IO, self.provision()).await??);
        }
        // Keep draining a full stream even if dispatch fails.
        let published = timeout(IO, self.dispatch(db)).await;
        let consumer = self.consumer.take().expect("provisioned consumer");
        let message = timeout(IO, async {
            let mut messages = consumer
                .fetch()
                .max_messages(1)
                .expires(Duration::from_secs(1))
                .messages()
                .await?;
            messages
                .next()
                .await
                .transpose()
                .map_err(anyhow::Error::from_boxed)
        })
        .await??;
        if let Err(err) = published.map_err(anyhow::Error::from).and_then(|r| r) {
            eprintln!("job dispatch: {err}");
        } else {
            self.consumer = Some(consumer);
        }
        let Some(message) = message else {
            return Ok(None);
        };
        match Uuid::try_parse_ascii(&message.payload) {
            Ok(id) => Ok(Some((message, id))),
            Err(_) => {
                ack(message).await?;
                anyhow::bail!("Discarded malformed job ID")
            }
        }
    }
}

pub async fn ack(message: Message) -> Result<()> {
    timeout(IO, message.double_ack())
        .await?
        .map_err(anyhow::Error::from_boxed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    #[ignore = "requires disposable OUTAGE_FIXTURE_DATABASE_URL with pgmq and NATS_URL with JetStream"]
    async fn broker_outage() -> Result<()> {
        let db = PgPool::connect(&env::var("OUTAGE_FIXTURE_DATABASE_URL")?).await?;
        sqlx::migrate::Migrator::new(std::path::Path::new("migrations"))
            .await?
            .run(&db)
            .await?;
        let id: Uuid = sqlx::query_scalar(
            "INSERT INTO builds(artifact_id,version,shell_id,digest,actor)
             VALUES(gen_random_uuid(),1,'test','fixture','alice') RETURNING id",
        )
        .fetch_one(&db)
        .await?;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let client = options(None)
            .await?
            .connect(format!("nats://{}", listener.local_addr()?))
            .await?;
        let offline = Queue {
            js: jetstream::new(client),
            kind: Kind::Builds,
            subject: Kind::Builds.subject("outage")?,
            consumer: None,
        };
        assert!(
            timeout(Duration::from_millis(500), offline.dispatch(&db))
                .await
                .is_err()
        );
        assert!(
            sqlx::query_scalar::<_, bool>(
                "SELECT dispatch_at<=now() AND attempt=0 FROM builds WHERE id=$1"
            )
            .bind(id)
            .fetch_one(&db)
            .await?
        );
        let mut restored = Queue::fixture(Kind::Builds).await?;
        let (message, received) = restored.pull(&db).await?.unwrap();
        assert_eq!(received, id);
        ack(message).await?;
        // A broker acknowledgement without a completed job is reconciled.
        sqlx::query("UPDATE builds SET dispatch_at=now() WHERE id=$1")
            .bind(id)
            .execute(&db)
            .await?;
        let (message, received) = restored.pull(&db).await?.unwrap();
        assert_eq!(received, id);
        ack(message).await?;
        Ok(())
    }

    #[tokio::test]
    async fn credentials_and_names() {
        assert!(options(None).await.is_ok());
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("fixture.creds");
        assert!(options(Some(file.as_os_str())).await.is_err());
        std::fs::write(&file, "invalid").unwrap();
        assert!(options(Some(file.as_os_str())).await.is_err());
        for prefix in ["", "a..b", "a.*", "a.>", "a_b", "UPPER", &"a".repeat(65)] {
            assert!(Kind::Builds.subject(prefix).is_err());
        }
        assert_eq!(Kind::Builds.subject("dev.a").unwrap(), "dev.a.builds.v1");
        assert_eq!(
            Kind::Notifications.subject("dev.a").unwrap(),
            "dev.a.notifications.v1"
        );
    }
}
