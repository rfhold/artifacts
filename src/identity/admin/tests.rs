use super::*;
use crate::identity::{SESSION, cookie_name, digest, enroll, random};
use axum::http::header;
use serde_json::{Value, json};
use uuid::Uuid;

async fn login(db: &PgPool, user: &str) -> anyhow::Result<String> {
    let token = random()?;
    sqlx::query(
        "INSERT INTO browser_sessions(token_hash,user_id,origin,expires_at)
         VALUES ($1,$2,$3,now()+interval '1 hour')",
    )
    .bind(digest(&token))
    .bind(user)
    .bind(origin())
    .execute(db)
    .await?;
    Ok(format!("{}={token}", cookie_name(SESSION)))
}

#[tokio::test]
#[ignore = "requires OIDC_ISSUER, PLATFORM_ADMIN_SUBJECT and an empty migrated disposable ACCOUNT_FIXTURE_DATABASE_URL"]
async fn account_lifecycle() -> anyhow::Result<()> {
    let db = PgPool::connect(&env::var("ACCOUNT_FIXTURE_DATABASE_URL")?).await?;
    let issuer = env::var("OIDC_ISSUER")?;
    let admin = env::var("PLATFORM_ADMIN_SUBJECT")?;
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM users")
        .fetch_one(&db)
        .await?;
    anyhow::ensure!(count == 0, "fixture requires an empty database");
    sqlx::query(
        "INSERT INTO users(id,issuer,subject,name) VALUES
        ('a',$1,$2,'Admin'), ('b',$1,'private-member','Admin'),
        ('c','other-issuer',$2,'Other')",
    )
    .bind(&issuer)
    .bind(&admin)
    .execute(&db)
    .await?;
    let mut tx = db.begin().await?;
    assert!(
        enroll(&mut tx, "other-issuer", &admin, "Admin", "now")
            .await
            .is_err()
    );
    assert_eq!(
        enroll(&mut tx, &issuer, "private-member", "Admin", "now").await?,
        "b"
    );
    assert_eq!(enroll(&mut tx, &issuer, &admin, "Admin", "now").await?, "a");
    assert_eq!(enroll(&mut tx, &issuer, &admin, "Admin", "now").await?, "a");
    tx.commit().await?;
    let a = login(&db, "a").await?;
    let b = login(&db, "b").await?;
    let c = login(&db, "c").await?;
    let (send, _) = tokio::sync::broadcast::channel::<String>(4);
    let feed = send.clone();
    let live = axum::Router::new()
        .route(
            "/artifacts.v1.BuildService/WatchBuild",
            axum::routing::get(move || {
                let mut events = feed.subscribe();
                async move {
                    axum::body::Body::from_stream(async_stream::stream! {
                        yield Ok::<_,std::io::Error>("connected".to_string());
                        while let Ok(event) = events.recv().await {
                            yield Ok(event);
                        }
                    })
                }
            }),
        )
        .layer(axum::middleware::from_fn_with_state(
            db.clone(),
            crate::access::guard,
        ));
    let app = crate::identity::routes(db.clone())
        .merge(crate::authorization::routes(db.clone()))
        .merge(live);
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let base = format!("http://{}", socket.local_addr()?);
    let server = tokio::spawn(async move { axum::serve(socket, app).await.unwrap() });
    let client = reqwest::Client::builder().no_proxy().build()?;
    let host = origin().split_once("://").unwrap().1.to_owned();
    let path = format!("{base}/api/admin/users");
    let list = |cookie: &str| {
        client
            .get(&path)
            .header(header::HOST, &host)
            .header(header::COOKIE, cookie)
            .send()
    };
    let post = |cookie: &str, id: &str, action: &str, revision: i32| {
        client
            .post(format!("{path}/{id}"))
            .header(header::HOST, &host)
            .header(header::COOKIE, cookie)
            .json(&json!({"action":action,"revision":revision}))
    };
    let update = |cookie: &str, id: &str, action: &str, revision: i32| {
        post(cookie, id, action, revision)
            .header(header::ORIGIN, origin())
            .send()
    };
    for caller in ["", &b, &c] {
        assert_eq!(list(caller).await?.status(), 403);
        assert_eq!(update(caller, "b", "promote", 1).await?.status(), 403);
    }
    let directory = list(&a).await?.error_for_status()?.json::<Value>().await?;
    assert_eq!(directory["users"].as_array().unwrap().len(), 2);
    assert!(!directory.to_string().contains("private"));
    assert_eq!(post(&a, "b", "promote", 1).send().await?.status(), 403);
    assert_eq!(
        post(&a, "b", "promote", 1)
            .header(header::ORIGIN, "https://other.test")
            .send()
            .await?
            .status(),
        403
    );
    assert_eq!(update(&a, "c", "promote", 1).await?.status(), 404);
    assert_eq!(update(&a, "a", "suspend", 2).await?.status(), 409);
    assert_eq!(update(&a, "a", "demote", 2).await?.status(), 409);
    assert_eq!(update(&a, "b", "promote", 1).await?.status(), 204);
    assert_eq!(update(&a, "b", "demote", 1).await?.status(), 409);

    let access = random()?;
    let refresh = random()?;
    sqlx::query("INSERT INTO mcp_grants(id,user_id,client_id,redirect_uri,resource,scopes,challenge,allow_refresh,access_hash,refresh_hash,access_expires_at,expires_at)
        VALUES(gen_random_uuid(),'b','client','https://cb.test',$1,'{stores:read}','challenge',true,$2,$3,now()+interval '1 hour',now()+interval '1 day')")
        .bind(format!("{}/mcp",origin())).bind(digest(&access)).bind(digest(&refresh)).execute(&db).await?;
    let mut bearer = HeaderMap::new();
    bearer.insert(header::AUTHORIZATION, format!("Bearer {access}").parse()?);
    assert!(crate::authorization::bearer(&db, &bearer).await.is_ok());
    let build: Uuid = sqlx::query_scalar("INSERT INTO builds(artifact_id,version,shell_id,digest,actor,status) VALUES(gen_random_uuid(),1,'test','digest','b','running') RETURNING id").fetch_one(&db).await?;
    sqlx::query(
        "INSERT INTO promotions(artifact_id,pending) SELECT artifact_id,id FROM builds WHERE id=$1",
    )
    .bind(build)
    .execute(&db)
    .await?;
    sqlx::query("INSERT INTO runtime_handoffs(browser_hash,origin,build_id,preview,destination,expected_actor) VALUES('hash','origin',$1,false,'/','b')").bind(build).execute(&db).await?;
    sqlx::query(
        "WITH o AS (INSERT INTO origins(origin) VALUES('https://app.test') RETURNING id)
        INSERT INTO launches(owner_id,build_id,origin_id,actor) SELECT 'default',$1,id,'b' FROM o",
    )
    .bind(build)
    .execute(&db)
    .await?;
    sqlx::query("INSERT INTO documents(owner_id,kind,id,principal,body) VALUES('default','store',gen_random_uuid(),'b','{\"name\":\"private\"}')").execute(&db).await?;
    let mut stream = client
        .get(format!("{base}/artifacts.v1.BuildService/WatchBuild"))
        .header(header::HOST, &host)
        .header(header::COOKIE, &b)
        .send()
        .await?
        .error_for_status()?;
    assert_eq!(stream.chunk().await?.unwrap(), "connected");
    assert_eq!(update(&a, "b", "suspend", 2).await?.status(), 204);
    assert!(
        sqlx::query_scalar::<_, bool>(
            "SELECT status='cancelled' AND pending IS NULL AND active IS NULL
             FROM builds JOIN promotions USING(artifact_id) WHERE id=$1",
        )
        .bind(build)
        .fetch_one(&db)
        .await?
    );
    assert_eq!(list(&b).await?.status(), 403);
    let mut tx = db.begin().await?;
    assert!(
        enroll(&mut tx, &issuer, "private-member", "Admin", "now")
            .await
            .is_err()
    );
    tx.rollback().await?;
    assert_eq!(update(&a, "b", "reactivate", 3).await?.status(), 204);
    let mut tx = db.begin().await?;
    assert!(
        enroll(&mut tx, &issuer, "private-member", "Admin", "epoch")
            .await
            .is_err()
    );
    assert_eq!(
        enroll(&mut tx, &issuer, "private-member", "Admin", "now").await?,
        "b"
    );
    tx.commit().await?;
    send.send("private update".to_owned())?;
    let next = tokio::time::timeout(std::time::Duration::from_secs(3), stream.chunk()).await?;
    assert!(!matches!(next, Ok(Some(_))));
    assert_eq!(list(&b).await?.status(), 403);
    assert!(crate::authorization::bearer(&db, &bearer).await.is_err());
    assert_eq!(
        client
            .post(format!("{base}/oauth/token"))
            .form(&[
                ("client_id", "client"),
                ("grant_type", "refresh_token"),
                ("refresh_token", &refresh)
            ])
            .send()
            .await?
            .status(),
        400
    );
    let revoked: bool = sqlx::query_scalar(
        "SELECT NOT EXISTS(SELECT FROM launches WHERE actor='b')
        AND NOT EXISTS(SELECT FROM runtime_handoffs WHERE expected_actor='b')
        AND EXISTS(SELECT FROM documents WHERE principal='b' AND body->>'name'='private')",
    )
    .fetch_one(&db)
    .await?;
    assert!(revoked);
    let fresh = login(&db, "b").await?;
    assert_eq!(list(&fresh).await?.status(), 200);
    assert_eq!(update(&a, "b", "revoke", 4).await?.status(), 204);
    assert_eq!(list(&fresh).await?.status(), 403);
    let fresh = login(&db, "b").await?;
    let (one, two) = tokio::join!(
        update(&a, "a", "demote", 2),
        update(&fresh, "b", "suspend", 5)
    );
    let mut statuses = [one?.status().as_u16(), two?.status().as_u16()];
    statuses.sort();
    assert_eq!(statuses, [204, 409]);
    let audit: i64 = sqlx::query_scalar("SELECT count(*) FROM account_audit")
        .fetch_one(&db)
        .await?;
    assert_eq!(audit, 6);
    server.abort();
    Ok(())
}
