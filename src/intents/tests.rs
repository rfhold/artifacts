use super::*;

#[test]
fn rejects_unsupported_actions() {
    assert!(local("/todos/one%20two"));
    assert!(!local("/todos/%2E./_pwa/disconnect"));
    assert!(!local("/tasks?%5F_frame=1"));
    for action in [
        json!({"handler":"arbitrary"}),
        json!({"notify":{"title":"test","url":"//another.test"}}),
        json!({"notify":{"title":"test","url":"/_pwa/disconnect"}}),
        json!({"notify":{"title":"title","system":true}}),
    ] {
        assert!(validate(&json!({"id":"demo","trigger":{"after":"30m"},"action":action})).is_err());
    }
}

async fn approve(db: &PgPool, device: Uuid, body: Value) -> Result<Value> {
    let proposal = manage(db, device, "intents", body).await?;
    let confirmation = json!({"challenge":proposal["challenge"]});
    let item = manage(db, device, "intents-approve", confirmation.clone()).await?;
    assert!(
        manage(db, device, "intents-approve", confirmation)
            .await
            .is_err()
    );
    Ok(item)
}

async fn timezone_checks(db: &PgPool) -> anyhow::Result<()> {
    let mut c = db.acquire().await?;
    let ms = |s: &str| schedule::instant(&json!(s)).unwrap();
    let def = json!({"trigger":{"cron":"30 2 * * *","timezone":"America/Chicago"}});
    assert_eq!(
        schedule::first(&mut c, &def, ms("2026-03-08T06:00:00Z")).await?,
        Some(ms("2026-03-09T07:30:00Z"))
    );
    let fold = json!({"trigger":{"cron":"30 1 * * *","timezone":"America/Chicago"},
        "quietHours":{"start":"22:00","end":"06:00"}});
    let first = ms("2026-11-01T06:30:00Z");
    assert_eq!(
        schedule::first(&mut c, &fold, first - 1).await?,
        Some(first)
    );
    assert_eq!(
        schedule::first(&mut c, &fold, first).await?,
        Some(ms("2026-11-02T07:30:00Z"))
    );
    assert!(schedule::quiet(&mut c, &fold, first).await?);
    assert!(!schedule::quiet(&mut c, &fold, ms("2026-11-01T12:00:00Z")).await?);
    assert_eq!(
        schedule::following(&mut c, &json!({"every":"1h"}), first, first + 7_400_000).await?,
        Some(first + 10_800_000)
    );
    Ok(())
}

async fn trusted_upgrade(
    db: &PgPool,
    app: Uuid,
    device: Uuid,
    connection: Uuid,
    previous: &Value,
) -> anyhow::Result<()> {
    use crate::{launch, rules};
    let snooze = json!({"op":"snooze","id":"timer","after":"1h","revision":4});
    let pending = manage(db, device, "intents", snooze.clone()).await?;
    let build = Uuid::new_v4();
    let mut version = previous.clone();
    version["access"]["publicAccess"] = json!([]);
    assert_ne!(access::manifest(previous), access::manifest(&version));
    let bindings = launch::bindings(&version)?;
    let rule = json!({"id":"shipping","server":"orders","event":{"name":"shipped"},
        "notification":{"title":"Order shipped"}});
    sqlx::query("UPDATE documents SET body=jsonb_set(body,'{versions,1}',$2) WHERE id=$1")
        .bind(app)
        .bind(&version)
        .execute(db)
        .await?;
    sqlx::query(
        "INSERT INTO builds(id,artifact_id,version,shell_id,digest,status,actor)
        VALUES ($1,$2,2,'solid','next','succeeded','bob')",
    )
    .bind(build)
    .bind(app)
    .execute(db)
    .await?;
    sqlx::query("UPDATE promotions SET active=$2 WHERE artifact_id=$1")
        .bind(app)
        .bind(build)
        .execute(db)
        .await?;
    sqlx::query("UPDATE artifact_consents SET trusted_owner='alice' WHERE artifact_id=$1")
        .bind(app)
        .execute(db)
        .await?;
    let inspect = || manage(db, device, "intents", json!({"op":"inspect","id":"timer"}));
    let propose = || rules::manage(db, device, "proposal", rule.clone(), &bindings);
    assert!(inspect().await.is_err());
    assert!(propose().await.is_err());
    sqlx::query("UPDATE builds SET actor='alice' WHERE id=$1")
        .bind(build)
        .execute(db)
        .await?;
    assert!(
        manage(
            db,
            device,
            "intents-approve",
            json!({"challenge":pending["challenge"]})
        )
        .await
        .is_err()
    );
    let timer = inspect().await?;
    assert_eq!(timer["revision"], 4);
    assert_eq!(timer["deliveryEnabled"], true);
    let first = propose().await?;
    assert_eq!(first["target"][0], "https://one.test");
    assert!(!rules::permitted(db, device, "shipping").await?);
    let subscribe = |offer: &Value| {
        rules::manage(
            db,
            device,
            "subscribe",
            json!({"challenge":offer["challenge"]}),
            &bindings,
        )
    };
    sqlx::query("UPDATE documents SET body=jsonb_set(body,'{endpoint}',to_jsonb('https://two.test'::text)) WHERE id=$1")
        .bind(connection).execute(db).await?;
    assert!(subscribe(&first).await.is_err());
    assert!(propose().await.is_err());
    assert!(inspect().await.is_err());
    sqlx::query("UPDATE documents SET body=jsonb_set(body,'{endpoint}',to_jsonb('https://one.test'::text)) WHERE id=$1")
        .bind(connection).execute(db).await?;
    let second = propose().await?;
    assert_eq!(second["target"][0], "https://one.test");
    subscribe(&second).await?;
    assert!(subscribe(&second).await.is_err());
    assert!(rules::permitted(db, device, "shipping").await?);
    sqlx::query("UPDATE documents SET body=jsonb_set(body,'{endpoint}',to_jsonb('https://three.test'::text)) WHERE id=$1")
        .bind(connection).execute(db).await?;
    assert!(!rules::permitted(db, device, "shipping").await?);
    sqlx::query("UPDATE documents SET body=jsonb_set(body,'{endpoint}',to_jsonb('https://one.test'::text)) WHERE id=$1")
        .bind(connection).execute(db).await?;
    sqlx::query("UPDATE documents SET body=jsonb_set(body,'{versions,1,access,purposes,artifacts}',to_jsonb('New use'::text)) WHERE id=$1")
        .bind(app).execute(db).await?;
    assert!(manage(db, device, "intents", snooze).await.is_err());
    assert!(
        authority::current(db, "alice", app, &timer["definition"], "Todo reminders")
            .await
            .is_err()
    );
    sqlx::query("UPDATE documents SET body=jsonb_set(body,'{versions,1}',$2) WHERE id=$1")
        .bind(app)
        .bind(&version)
        .execute(db)
        .await?;
    sqlx::query("UPDATE artifact_consents SET trusted_owner=NULL WHERE artifact_id=$1")
        .bind(app)
        .execute(db)
        .await?;
    assert!(inspect().await.is_err());
    assert!(propose().await.is_err());
    sqlx::query("UPDATE artifact_consents SET trusted_owner='alice' WHERE artifact_id=$1")
        .bind(app)
        .execute(db)
        .await?;
    Ok(())
}

#[tokio::test]
#[ignore = "requires an empty disposable INTENT_FIXTURE_DATABASE_URL with pgmq and NATS_URL with JetStream"]
async fn durable_intents() -> anyhow::Result<()> {
    let db = PgPool::connect(&std::env::var("INTENT_FIXTURE_DATABASE_URL")?).await?;
    sqlx::migrate::Migrator::new(std::path::Path::new("migrations"))
        .await?
        .run(&db)
        .await?;
    timezone_checks(&db).await?;
    let app = Uuid::new_v4();
    let build = Uuid::new_v4();
    let device = Uuid::new_v4();
    let store = Uuid::new_v4();
    let connection = Uuid::new_v4();
    let version = json!({"access":{"purposes":{"artifacts":"Todo reminders","orders":"Order updates"}},"pwa":{"enabled":true},
        "bindings":[crate::rpc::Binding{alias:"artifacts".into(),connection_id:"artifacts".into(),operations:vec![3,9],
            tools:vec!["get_record".into()],resource_prefixes:vec![format!("artifacts://stores/{store}/collections/todos/")],..Default::default()},
            crate::rpc::Binding{alias:"orders".into(),connection_id:connection.to_string(),operations:vec![9],..Default::default()}]});
    let mut manifest = access::manifest(&version);
    manifest["destinations"]["orders"] =
        json!({"endpoint":"https://one.test","auth":"none","requestedScopes":[]});
    let tasks = |completed: bool, open: Value| {
        json!({"name":"Todo","kind":"relational","items":[{"path":"todos/demo",
        "data":json!({"completed":completed,"open":open}).to_string()}]})
    };
    sqlx::query("INSERT INTO users(id,issuer,subject,name) VALUES ('alice','test','a','Alice'),('bob','test','b','Bob')").execute(&db).await?;
    sqlx::query("INSERT INTO documents(owner_id,kind,id,principal,body) VALUES ('default','connection',$1,'alice',$2)")
        .bind(connection).bind(&manifest["destinations"]["orders"]).execute(&db).await?;
    sqlx::query("INSERT INTO origins(id,origin) VALUES ($1,'https://todo.test')")
        .bind(app)
        .execute(&db)
        .await?;
    sqlx::query(
        "INSERT INTO documents(owner_id,kind,id,body,principal) VALUES
        ('default','artifact',$1,$2,'alice'),('default','store',$3,$4,'alice')",
    )
    .bind(app)
    .bind(json!({"originId":app,"versions":[version]}))
    .bind(store)
    .bind(tasks(false, json!(false)))
    .execute(&db)
    .await?;
    sqlx::query("INSERT INTO builds(id,artifact_id,version,shell_id,digest,status) VALUES($1,$2,1,'solid','demo','succeeded')")
        .bind(build).bind(app).execute(&db).await?;
    sqlx::query("INSERT INTO promotions(artifact_id,active) VALUES($1,$2)")
        .bind(app)
        .bind(build)
        .execute(&db)
        .await?;
    sqlx::query("INSERT INTO artifact_consents(actor,artifact_id,manifest,decision) VALUES ('alice',$1,$2,'approved')")
        .bind(app).bind(manifest).execute(&db).await?;
    sqlx::query(
        "INSERT INTO installations(id,owner_id,artifact_id,origin,secret,paired,actor,expires_at)
        VALUES($1,'default',$2,'https://todo.test',$3,true,'alice',now()+interval '1 day')",
    )
    .bind(device)
    .bind(app)
    .bind(crate::consent::hash("fixture"))
    .execute(&db)
    .await?;
    assert!(
        access::as_actor(
            "bob".into(),
            manage(&db, device, "intents", json!({"op":"list"}))
        )
        .await
        .is_err()
    );
    let scenario = async {
        let action = json!({"notify":{"title":"Todo","url":"/todos/demo"}});
        let task = json!({"id":"demo","collection":"todos","storeId":store});
        let def = json!({"id":"timer","trigger":{"after":"10m"},"action":action});
        let timer = approve(&db, device, json!({"op":"create","definition":def})).await?;
        assert_eq!(timer["deliveryEnabled"], false);
        let pause = json!({"op":"pause","id":"timer","revision":1});
        let paused = manage(&db, device, "intents", pause.clone()).await?;
        assert!(paused["remainingMs"].as_i64().unwrap() > 0);
        assert!(manage(&db, device, "intents", pause).await.is_err());
        approve(
            &db,
            device,
            json!({"op":"resume","id":"timer","revision":2}),
        )
        .await?;
        let due = approve(
            &db,
            device,
            json!({"op":"snooze","id":"timer","after":"2m","revision":3}),
        )
        .await?["nextAt"]
            .as_i64();
        crate::push::tests::register_fixture(&db, device).await?;
        let enabled = approve(
            &db,
            device,
            json!({"op":"enableDelivery","id":"timer","revision":4}),
        )
        .await?;
        assert_eq!(enabled["deliveryEnabled"], true);
        trusted_upgrade(&db, app, device, connection, &version).await?;
        sqlx::query("ALTER TABLE artifact_consents RENAME TO unavailable_consents")
            .execute(&db)
            .await?;
        let unavailable = worker::tick(&db, due).await;
        sqlx::query("ALTER TABLE unavailable_consents RENAME TO artifact_consents")
            .execute(&db)
            .await?;
        assert!(unavailable.is_err());
        let intact = manage(&db, device, "intents", json!({"op":"inspect","id":"timer"})).await?;
        assert_eq!(intact["status"], "active");
        assert_eq!(intact["revision"], 4);
        assert_eq!(intact["deliveryEnabled"], true);
        let (a, b) = tokio::try_join!(worker::tick(&db, due), worker::tick(&db, due))?;
        assert!(a || b);
        assert!(!worker::tick(&db, due).await?);
        assert_eq!(
            manage(&db, device, "intents", json!({"op":"inspect","id":"timer"})).await?["status"],
            "finished"
        );
        let receipts: Vec<bool> =
            sqlx::query_scalar("SELECT intent_receipt_valid(d) FROM notification_deliveries d")
                .fetch_all(&db)
                .await?;
        assert_eq!(receipts, [true]);
        manage(
            &db,
            device,
            "intents",
            json!({"op":"cancel","id":"timer","revision":4}),
        )
        .await?;
        let history = manage(&db, device, "intents", json!({"op":"history","id":"timer"})).await?;
        assert_eq!(history[0]["receipts"][0]["status"], "cancelled");
        let limited = approve(
            &db,
            device,
            json!({"op":"create","definition":{
            "id":"limited","trigger":{"every":"2m"},"action":action,"limit":1}}),
        )
        .await?;
        assert!(worker::tick(&db, limited["nextAt"].as_i64()).await?);
        assert!(
            manage(
                &db,
                device,
                "intents",
                json!({"op":"snooze","id":"limited","after":"1m","revision":1})
            )
            .await
            .is_err()
        );
        let exhausted = manage(
            &db,
            device,
            "intents",
            json!({"op":"inspect","id":"limited"}),
        )
        .await?;
        assert_eq!(exhausted["status"], "finished");
        assert_eq!(exhausted["count"], 1);
        for complete in [false, true] {
            let id = if complete {
                "completed-before-send"
            } else {
                "deliver"
            };
            approve(
                &db,
                device,
                json!({"op":"create","definition":{
                "id":id,"task":task,"action":action,"trigger":{"after":"5m"}}}),
            )
            .await?;
            approve(
                &db,
                device,
                json!({"op":"enableDelivery","id":id,"revision":1}),
            )
            .await?;
            sqlx::query("UPDATE intents SET next_ms=floor(extract(epoch FROM now())*1000)::bigint WHERE id=$1")
                .bind(id).execute(&db).await?;
            assert!(worker::tick(&db, None).await?);
            let delivery = sqlx::query_scalar::<_, Uuid>(
                "SELECT id FROM notification_deliveries WHERE status='queued'",
            )
            .fetch_one(&db)
            .await?;
            if complete {
                for completed in [true, false] {
                    sqlx::query("UPDATE documents SET body=$1 WHERE id=$2")
                        .bind(tasks(completed, json!(false)))
                        .bind(store)
                        .execute(&db)
                        .await?;
                }
            }
            crate::push::tests::deliver_intent(&db, delivery, complete).await?;
        }
        for reason in ["completed", "deleted"] {
            let request = json!({"op":"create","definition":{
                "id":reason,"task":task,"action":action,"trigger":{"after":"5m"}}});
            let timer = approve(&db, device, request).await?;
            approve(
                &db,
                device,
                json!({"op":"enableDelivery","id":reason,"revision":1}),
            )
            .await?;
            let proposal = manage(
                &db,
                device,
                "intents",
                json!({"op":"create","definition":{
                "id":"pending","task":task,"action":action,"trigger":{"after":"1m"}}}),
            )
            .await?;
            let mut change = tasks(true, json!(false));
            if reason == "deleted" {
                change["items"] = json!([]);
            }
            for body in [change, tasks(false, json!(false))] {
                sqlx::query("UPDATE documents SET body=$1 WHERE id=$2")
                    .bind(body)
                    .bind(store)
                    .execute(&db)
                    .await?;
            }
            assert!(
                manage(
                    &db,
                    device,
                    "intents-approve",
                    json!({"challenge":proposal["challenge"]})
                )
                .await
                .is_err()
            );
            let cancelled =
                manage(&db, device, "intents", json!({"op":"inspect","id":reason})).await?;
            assert_eq!(cancelled["status"], "cancelled");
            assert_eq!(cancelled["pauseReason"], reason);
            assert_eq!(cancelled["deliveryEnabled"], false);
            assert_eq!(cancelled["revision"], 2);
            assert!(!worker::tick(&db, timer["nextAt"].as_i64()).await?);
        }
        let trigger = json!({"event":{"name":"record.updated","arguments":{"storeId":store,"collection":"todos",
            "where":{"field":"open","op":"changedTo","value":true}}},"duration":"10m"});
        approve(
            &db,
            device,
            json!({"op":"create","definition":{"id":"door","trigger":trigger,"action":action}}),
        )
        .await?;
        let mut future = None;
        for state in [json!(true), json!(false), json!(true), Value::Null] {
            sqlx::query("UPDATE documents SET body=$1 WHERE id=$2")
                .bind(tasks(true, state.clone()))
                .bind(store)
                .execute(&db)
                .await?;
            sqlx::query("UPDATE intents SET check_at=now() WHERE id='door'")
                .execute(&db)
                .await?;
            worker::tick(&db, future).await?;
            let result =
                manage(&db, device, "intents", json!({"op":"inspect","id":"door"})).await?;
            if state == true {
                future = Some(result["nextAt"].as_i64().unwrap() + 1)
            } else {
                assert!(result["nextAt"].is_null());
                future = None;
            }
            if state.is_null() {
                assert_eq!(result["pauseReason"], "unknown");
            }
            assert_eq!(result["count"], 0);
        }
        let event = json!({"event":trigger["event"]});
        approve(
            &db,
            device,
            json!({"op":"create","definition":{"id":"transition","trigger":event,"action":action}}),
        )
        .await?;
        let checkpoint: i64 =
            sqlx::query_scalar("SELECT cursor FROM intents WHERE id='transition'")
                .fetch_one(&db)
                .await?;
        sqlx::query("UPDATE documents SET body=$1 WHERE id=$2")
            .bind(tasks(true, json!(true)))
            .bind(store)
            .execute(&db)
            .await?;
        for _ in 0..2 {
            sqlx::query("UPDATE intents SET cursor=$1,check_at=now() WHERE id='transition'")
                .bind(checkpoint)
                .execute(&db)
                .await?;
            assert!(worker::tick(&db, None).await?);
            assert_eq!(
                manage(
                    &db,
                    device,
                    "intents",
                    json!({"op":"inspect","id":"transition"})
                )
                .await?["count"],
                1
            );
        }
        manage(
            &db,
            device,
            "intents",
            json!({"op":"cancel","id":"transition","revision":1}),
        )
        .await?;
        let expired_at = clock(&mut *db.acquire().await?).await? + 120_000;
        approve(&db,device,json!({"op":"create","definition":{"id":"expired","trigger":{"after":"1m"},"endAt":expired_at,"action":action}})).await?;
        assert!(worker::tick(&db, Some(expired_at)).await?);
        let expired = manage(
            &db,
            device,
            "intents",
            json!({"op":"inspect","id":"expired"}),
        )
        .await?;
        assert_eq!(expired["pauseReason"], "expired");
        assert_eq!(expired["count"], 0);
        approve(
            &db,
            device,
            json!({"op":"update","revision":5,"definition":def}),
        )
        .await?;
        approve(&db,device,json!({"op":"create","definition":{"id":"suspend","trigger":{"after":"1m"},"action":action}})).await?;
        approve(
            &db,
            device,
            json!({"op":"enableDelivery","id":"suspend","revision":1}),
        )
        .await?;
        sqlx::query("UPDATE intents SET next_ms=floor(extract(epoch FROM now())*1000)::bigint WHERE id='suspend'").execute(&db).await?;
        assert!(worker::tick(&db, None).await?);
        assert_eq!(
            sqlx::query_scalar::<_, i64>(
                "SELECT count(*) FROM notification_deliveries WHERE status='queued'"
            )
            .fetch_one(&db)
            .await?,
            1
        );
        sqlx::query("UPDATE users SET suspended=true WHERE id='alice'")
            .execute(&db)
            .await?;
        assert_eq!(sqlx::query_scalar::<_,i64>("SELECT count(*) FROM notification_deliveries WHERE status='queued' OR intent_receipt_valid(notification_deliveries)").fetch_one(&db).await?,0);
        assert_eq!(
            sqlx::query_scalar::<_, String>("SELECT status FROM intents WHERE id='timer'")
                .fetch_one(&db)
                .await?,
            "paused"
        );
        assert!(
            manage(&db, device, "intents", json!({"op":"list"}))
                .await
                .is_err()
        );
        Ok::<_, anyhow::Error>(())
    };
    access::as_actor("alice".into(), scenario).await
}
