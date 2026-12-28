use super::*;
use futures::StreamExt;

async fn storage() -> anyhow::Result<Storage> {
    let db = PgPool::connect(&std::env::var("SESSION_FIXTURE_DATABASE_URL")?).await?;
    sqlx::migrate::Migrator::new(std::path::Path::new("migrations"))
        .await?
        .run(&db)
        .await?;
    Ok(Storage {
        db,
        changes: tokio::sync::broadcast::channel(64).0,
        blobs: std::sync::Arc::new(object_store::memory::InMemory::new()),
    })
}

async fn artifact(db: &PgPool, actor: &str, acl: Value) -> anyhow::Result<(Uuid, Uuid)> {
    let (id, host) = (Uuid::new_v4(), Uuid::new_v4());
    let origin: Uuid =
        sqlx::query_scalar("INSERT INTO origins(origin,principal) VALUES ($1,$2) RETURNING id")
            .bind(format!("https://{host}.test"))
            .bind(actor)
            .fetch_one(db)
            .await?;
    sqlx::query("INSERT INTO documents(owner_id,kind,id,body,principal,acl) VALUES ($1,'artifact',$2,$3,$4,$5)")
        .bind(OWNER)
        .bind(id)
        .bind(json!({"originId":origin,"versions":[{"title":"Case"}]}))
        .bind(actor)
        .bind(acl)
        .execute(db)
        .await?;
    let installation = sqlx::query_scalar(
        "INSERT INTO installations(owner_id,artifact_id,origin,secret,actor) VALUES ($1,$2,$3,$4,$5) RETURNING id",
    )
    .bind(OWNER)
    .bind(id)
    .bind(format!("https://{host}.test"))
    .bind(id.as_bytes().as_slice())
    .bind(actor)
    .fetch_one(db)
    .await?;
    Ok((id, installation))
}

fn message(text: &str) -> Value {
    json!({"text":text,"about":"Lid, cut at 60 mm","route":"/models/case/section"})
}

/// The next event of a stream, or None when only heartbeats arrive for three seconds.
async fn heard(stream: &mut Messages) -> Option<Value> {
    timeout(Duration::from_secs(3), async {
        while let Some(item) = stream.next().await {
            let (method, params) = item.unwrap();
            if method == "notifications/events/event" {
                return serde_json::from_str(&params).ok();
            }
        }
        None
    })
    .await
    .ok()
    .flatten()
}

fn subscribe(session: &str) -> Value {
    json!({"name":EVENT,"arguments":{"sessionId":session}})
}

#[test]
fn routes_stay_inside_the_artifact() {
    for good in ["/", "/models/case", "/a#b?c"] {
        assert!(route(&json!(good)).is_ok(), "{good}");
    }
    for bad in ["", "a", "//other.test", "/a?x=1", "/a\\b", "/a\nb"] {
        assert!(route(&json!(bad)).is_err(), "{bad}");
    }
}

#[tokio::test]
#[ignore = "requires a disposable SESSION_FIXTURE_DATABASE_URL"]
async fn the_newest_session_receives_each_message_once() -> anyhow::Result<()> {
    let storage = storage().await?;
    let db = &storage.db;
    let actor = Uuid::new_v4().to_string();
    let (id, _) = artifact(db, &actor, json!({})).await?;
    access::as_actor(actor.clone(), async {
        assert_eq!(send(db, id, 1, &message("before")).await?["linked"], false);
        let taken = link(db, id, "one", Some("Bench work")).await?;
        assert_eq!(taken["title"], "Case");
        assert_eq!(taken["replaced"], Value::Null);
        assert_eq!(taken["waiting"][0]["text"], "before");

        // Sent after linking and before listening, so it must still arrive.
        assert_eq!(send(db, id, 1, &message("early")).await?["linked"], true);
        let mut one = stream(&storage, subscribe("one")).await?;
        let early = heard(&mut one).await.expect("early message");
        assert_eq!(early["data"]["text"], "early");
        assert_eq!(early["data"]["about"], "Lid, cut at 60 mm");
        assert!(
            early["data"]["url"]
                .as_str()
                .unwrap()
                .ends_with(".test/models/case/section")
        );
        assert!(early["eventId"].is_string() && early["timestamp"].is_string());

        // A reconnect continues after the cursor.
        drop(one);
        send(db, id, 1, &message("missed")).await?;
        let mut resumed = subscribe("one");
        resumed["cursor"] = early["cursor"].clone();
        resumed["maxAgeMs"] = json!(3_600_000);
        let mut one = stream(&storage, resumed.clone()).await?;
        assert_eq!(
            heard(&mut one).await.expect("missed")["data"]["text"],
            "missed"
        );
        assert!(heard(&mut one).await.is_none());

        // A cursor belongs to its session.
        resumed["arguments"]["sessionId"] = json!("two");
        assert!(stream(&storage, resumed).await.is_err());

        let taken = link(db, id, "two", None).await?;
        assert_eq!(taken["replaced"], "one");
        assert_eq!(taken["waiting"].as_array().unwrap().len(), 3);
        let mut two = stream(&storage, subscribe("two")).await?;
        send(db, id, 1, &message("late")).await?;
        assert_eq!(heard(&mut two).await.expect("late")["data"]["text"], "late");
        assert!(heard(&mut one).await.is_none());

        // Only the current session can be named to unlink; its open messages wait again.
        assert_eq!(unlink(db, id, Some("one")).await?["unlinked"], false);
        let first: Uuid = serde_json::from_value(taken["waiting"][0]["id"].clone())?;
        answer(db, first, "Done").await?;
        assert!(answer(db, first, "Again").await.is_err());
        assert_eq!(list(db).await?["links"][0]["unanswered"], 3);
        assert_eq!(unlink(db, id, None).await?["unlinked"], true);
        assert_eq!(
            link(db, id, "three", None).await?["waiting"]
                .as_array()
                .unwrap()
                .len(),
            3
        );
        anyhow::Ok(())
    })
    .await
}

#[tokio::test]
#[ignore = "requires a disposable SESSION_FIXTURE_DATABASE_URL"]
async fn other_people_neither_link_send_nor_listen() -> anyhow::Result<()> {
    let storage = storage().await?;
    let db = &storage.db;
    let (owner, other) = (Uuid::new_v4().to_string(), Uuid::new_v4().to_string());
    let (id, _) = artifact(db, &owner, json!({"public":true})).await?;
    access::as_actor(owner.clone(), link(db, id, "mine", None)).await?;
    for actor in [&other, "public"] {
        access::as_actor(actor.to_owned(), async {
            assert!(link(db, id, "theirs", None).await.is_err());
            assert!(send(db, id, 1, &message("hello")).await.is_err());
            assert!(show(db, id, "/").await.is_err());
            assert_eq!(unlink(db, id, None).await?["unlinked"], false);
            anyhow::Ok(())
        })
        .await?;
    }
    let sent = access::as_actor(owner, send(db, id, 1, &message("private"))).await?;
    access::as_actor(other, async {
        // Knowing the session ID is not enough.
        let mut stream = stream(&storage, subscribe("mine")).await?;
        assert!(heard(&mut stream).await.is_none());
        let message = serde_json::from_value(sent["id"].clone())?;
        assert!(answer(db, message, "Not mine").await.is_err());
        anyhow::Ok(())
    })
    .await
}

#[tokio::test]
#[ignore = "requires a disposable SESSION_FIXTURE_DATABASE_URL"]
async fn an_open_page_follows_its_link_and_moves() -> anyhow::Result<()> {
    let storage = storage().await?;
    let db = &storage.db;
    let actor = Uuid::new_v4().to_string();
    let (id, installation) = artifact(db, &actor, json!({})).await?;
    access::as_actor(actor.clone(), async {
        let at = json!({"route":"/","title":"Case"});
        let mut lines = Box::pin(page(&storage, installation, id, &at).await?);
        let opened = lines.next().await.unwrap()?["page"].clone();
        assert_eq!(lines.next().await.unwrap()?["state"]["link"], Value::Null);
        let signal = || storage.changes.send(format!("artifacts://sessions/{id}"));

        link(db, id, "one", Some("Bench work")).await?;
        signal()?;
        let state = lines.next().await.unwrap()?;
        assert_eq!(state["state"]["link"]["label"], "Bench work");
        assert_eq!(state["state"]["link"]["listening"], false);
        assert!(
            !state.to_string().contains("\"one\""),
            "a page never learns the session ID"
        );

        moved(
            db,
            installation,
            &json!({"page":opened,"route":"/models/case","title":"Lid"}),
        )
        .await?;
        assert_eq!(list(db).await?["openPages"][0]["route"], "/models/case");
        let shown = show(db, id, "/models/case/sheets").await?;
        assert_eq!(shown["openPages"], 1);
        assert!(shown["url"].is_null(), "nothing is promoted yet");
        signal()?;
        assert_eq!(lines.next().await.unwrap()?["goto"], "/models/case/sheets");

        let sent = send(db, id, 1, &message("taller")).await?;
        answer(
            db,
            serde_json::from_value(sent["id"].clone())?,
            "Now 2 mm taller",
        )
        .await?;
        signal()?;
        let state = lines.next().await.unwrap()?;
        assert_eq!(state["state"]["messages"][0]["reply"], "Now 2 mm taller");

        drop(lines);
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(list(db).await?["openPages"], json!([]));

        sqlx::query("DELETE FROM documents WHERE id=$1")
            .bind(id)
            .execute(db)
            .await?;
        assert_eq!(list(db).await?["links"], json!([]));
        anyhow::Ok(())
    })
    .await
}
