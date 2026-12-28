use super::*;
use sqlx::migrate::Migrator;

#[tokio::test]
#[ignore = "requires disposable BUILD_FIXTURE_DATABASE_URL with pgmq and NATS_URL with JetStream"]
async fn durable_builds() -> Result<()> {
    let db = PgPool::connect(&std::env::var("BUILD_FIXTURE_DATABASE_URL")?).await?;
    let migrations = Migrator::new(Path::new("migrations")).await?;
    let mut legacy = Migrator::new(Path::new("migrations")).await?;
    legacy.migrations.to_mut().retain(|m| m.version < 20);
    legacy.run(&db).await?;
    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO builds(artifact_id,version,shell_id,digest)
         VALUES(gen_random_uuid(),1,'test','fixture') RETURNING id",
    )
    .fetch_one(&db)
    .await?;
    // A failed startup drops the connection and its session advisory lock.
    assert!(
        migrations
            .run(&mut db.acquire().await?.detach())
            .await
            .is_err()
    );
    legacy.run(&db).await?;
    sqlx::query(
        "SELECT pgmq.send('builds',jsonb_build_object('build_id',$1::uuid,'actor','alice'))",
    )
    .bind(id)
    .execute(&db)
    .await?;
    assert!(
        migrations
            .run(&mut db.acquire().await?.detach())
            .await
            .is_err()
    );
    legacy.run(&db).await?;
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM pgmq.q_builds")
            .fetch_one(&db)
            .await?,
        1
    );

    sqlx::query("UPDATE builds SET status='succeeded' WHERE id=$1")
        .bind(id)
        .execute(&db)
        .await?;
    sqlx::query("DELETE FROM pgmq.q_builds")
        .execute(&db)
        .await?;
    migrations.run(&db).await?;
    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO builds(artifact_id,version,shell_id,digest,actor)
         VALUES(gen_random_uuid(),1,'test','fixture','alice') RETURNING id",
    )
    .fetch_one(&db)
    .await?;
    let blobs: Arc<dyn ObjectStore> = Arc::new(object_store::memory::InMemory::new());
    let mut queue = Queue::fixture(Kind::Builds).await?;
    let (message, received) = queue.pull(&db).await?.unwrap();
    assert_eq!(received, id);
    let first = claim(&db, &blobs, id).await?.unwrap();
    assert_eq!(first.actor, "alice");
    queue.duplicate(id).await?;
    assert!(next(&db, &blobs, &mut queue).await?);
    assert!(claim(&db, &blobs, id).await?.is_none());
    drop(message);
    // Simulate losing both the worker and broker delivery.
    let expire = "UPDATE builds SET available_at=now(),dispatch_at=now() WHERE id=$1";
    sqlx::query(expire).bind(id).execute(&db).await?;
    let (message, received) = queue.pull(&db).await?.unwrap();
    assert_eq!(received, id);
    let second = claim(&db, &blobs, id).await?.unwrap();
    assert_eq!(second.attempt, 2);
    first.finish(Ok(None)).await?;
    second
        .finish(Err(std::io::Error::other("retry").into()))
        .await?;
    queue::ack(message).await?;
    assert!(claim(&db, &blobs, id).await?.is_none());
    sqlx::query(expire).bind(id).execute(&db).await?;
    let third = claim(&db, &blobs, id).await?.unwrap();
    assert_eq!(third.attempt, 3);
    sqlx::query(expire).bind(id).execute(&db).await?;
    assert!(next(&db, &blobs, &mut queue).await?);
    let error: String =
        sqlx::query_scalar("SELECT error FROM builds WHERE id=$1 AND status='failed'")
            .bind(id)
            .fetch_one(&db)
            .await?;
    assert!(error.contains("retry limit"));
    assert!(claim(&db, &blobs, id).await?.is_none());

    let cancelled: Uuid = sqlx::query_scalar(
        "INSERT INTO builds(artifact_id,version,shell_id,digest,actor)
         VALUES(gen_random_uuid(),1,'test','fixture','alice') RETURNING id",
    )
    .fetch_one(&db)
    .await?;
    let (message, received) = queue.pull(&db).await?.unwrap();
    assert_eq!(received, cancelled);
    let job = claim(&db, &blobs, cancelled).await?.unwrap();
    sqlx::query("UPDATE builds SET status='cancelled' WHERE id=$1")
        .bind(cancelled)
        .execute(&db)
        .await?;
    job.finish(Ok(Some("ignored".into()))).await?;
    queue::ack(message).await?;
    assert!(
        sqlx::query_scalar::<_, bool>(
            "SELECT status='cancelled' AND output IS NULL FROM builds WHERE id=$1"
        )
        .bind(cancelled)
        .fetch_one(&db)
        .await?
    );
    Ok(())
}
