use super::*;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use ring::{
    aead::{AES_128_GCM, Aad, LessSafeKey, Nonce, UnboundKey},
    agreement::{ECDH_P256, EphemeralPrivateKey, UnparsedPublicKey, agree_ephemeral},
    hmac::{HMAC_SHA256, Key, sign},
    rand::SystemRandom,
    signature::{ECDSA_P256_SHA256_FIXED, UnparsedPublicKey as Verifier},
};
use serde_json::json;

// Independent single-block HKDF using HMAC, as on the receiving side of RFC 8291.
fn expand(salt: &[u8], ikm: &[u8], info: &[u8]) -> Vec<u8> {
    let prk = sign(&Key::new(HMAC_SHA256, salt), ikm);
    sign(&Key::new(HMAC_SHA256, prk.as_ref()), &[info, &[1]].concat())
        .as_ref()
        .to_vec()
}

#[test]
fn receiver_verifies_vapid_and_decrypts_notification() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("vapid");
    let subject = "mailto:admin@example.org";
    let sender = Sender::load(&path, subject.into())?;
    assert_eq!(
        sender.public_key(),
        Sender::load(&path, subject.into())?.public_key()
    );
    let private = EphemeralPrivateKey::generate(&ECDH_P256, &SystemRandom::new()).unwrap();
    let public = private.compute_public_key().unwrap();
    let auth = [17; 16];
    let mut value = json!({
        "endpoint":"https://fcm.googleapis.com/wp/fixture",
        "keys":{"p256dh":B64.encode(&public),"auth":B64.encode(auth)}
    });
    Subscription::validate(&value)?;
    let sub = Subscription::parse(&value)?;
    let delivery = Uuid::new_v4();
    let payload = serde_json::to_vec(&reference(delivery))?;
    let request = sender.request(&sub, &payload)?;
    assert_eq!(request.headers()["content-encoding"], "aes128gcm");
    let header = request.headers()["authorization"].to_str()?;
    let (jwt, key) = header
        .strip_prefix("vapid t=")
        .unwrap()
        .split_once(", k=")
        .unwrap();
    assert_eq!(key, sender.public_key());
    let (signed, signature) = jwt.rsplit_once('.').unwrap();
    let verifier = Verifier::new(&ECDSA_P256_SHA256_FIXED, B64.decode(key)?);
    verifier
        .verify(signed.as_bytes(), &B64.decode(signature)?)
        .unwrap();
    let claims: Value = serde_json::from_slice(&B64.decode(signed.split_once('.').unwrap().1)?)?;
    assert_eq!(claims["aud"], "https://fcm.googleapis.com");
    assert_eq!(claims["sub"], subject);
    let body = request.body().unwrap().as_bytes().unwrap();
    assert_eq!(&body[16..21], &[0, 0, 16, 0, 65]);
    let server = &body[21..86];
    let shared = agree_ephemeral(private, &UnparsedPublicKey::new(&ECDH_P256, server), |k| {
        k.to_vec()
    })
    .unwrap();
    let ikm = expand(
        &auth,
        &shared,
        &[b"WebPush: info\0".as_slice(), public.as_ref(), server].concat(),
    );
    let key = expand(&body[..16], &ikm, b"Content-Encoding: aes128gcm\0");
    let iv = expand(&body[..16], &ikm, b"Content-Encoding: nonce\0");
    let cipher = LessSafeKey::new(UnboundKey::new(&AES_128_GCM, &key[..16]).unwrap());
    let open = |mut bytes: Vec<u8>| {
        cipher
            .open_in_place(
                Nonce::try_assume_unique_for_key(&iv[..12]).unwrap(),
                Aad::empty(),
                &mut bytes,
            )
            .map(|p| p.to_vec())
    };
    let mut record = body[86..].to_vec();
    let mut decoded = open(record.clone()).unwrap();
    assert_eq!(decoded.pop(), Some(2));
    assert_eq!(
        serde_json::from_slice::<Value>(&decoded)?,
        json!({"delivery":delivery})
    );
    record[0] ^= 1;
    assert!(open(record).is_err());
    assert!(sender.request(&sub, &[0; 3994]).is_err());
    value["keys"]["p256dh"] = json!(B64.encode([4; 65]));
    assert!(Subscription::validate(&value).is_err());
    value["keys"]["p256dh"] = json!(B64.encode(public));
    for bad in [
        "http://fcm.googleapis.com/a",
        "https://localhost/a",
        "https://fcm.googleapis.com:444/a",
        "https://fcm.googleapis.com.evil.test/a",
        "https://user@web.push.apple.com/a",
    ] {
        value["endpoint"] = json!(bad);
        assert!(Subscription::validate(&value).is_err());
    }
    Ok(())
}

#[test]
fn delivery_failures_are_bounded() {
    for status in [None, Some(429), Some(503)] {
        assert_eq!(outcome(status, 1), Outcome::Retry(5));
        assert_eq!(outcome(status, 4), Outcome::Retry(625));
        assert_eq!(outcome(status, 5), Outcome::Done("failed"));
    }
    for status in [404, 410] {
        assert_eq!(outcome(Some(status), 1), Outcome::Done("stale"));
    }
    assert_eq!(outcome(Some(302), 1), Outcome::Done("failed"));
    assert_eq!(outcome(Some(201), 1), Outcome::Done("sent"));
}

const FIXTURE_ENDPOINT: &str = "https://fcm.googleapis.com/wp/fixture";

pub(crate) async fn register_fixture(db: &PgPool, installation: Uuid) -> Result<()> {
    let private = EphemeralPrivateKey::generate(&ECDH_P256, &SystemRandom::new()).unwrap();
    register(db, installation, json!({
        "endpoint":FIXTURE_ENDPOINT,
        "keys":{"p256dh":B64.encode(private.compute_public_key().unwrap()),"auth":B64.encode([7;16])}
    })).await?;
    Ok(())
}

pub(crate) async fn deliver_intent(db: &PgPool, id: Uuid, completed: bool) -> Result<()> {
    let mut queue = Queue::fixture(Kind::Notifications).await?;
    let dir = tempfile::tempdir()?;
    let sender = Sender::load(&dir.path().join("vapid"), "mailto:admin@example.org".into())?;
    if completed {
        // Simulate publication before the transaction cancelling this delivery.
        assert!(queue.pull(db).await?.is_none());
        queue.duplicate(id).await?;
    } else {
        sqlx::query("ALTER TABLE artifact_consents RENAME TO unavailable_consents")
            .execute(db)
            .await?;
        let result = next(
            &mut queue,
            db,
            &sender,
            crate::rules::permitted,
            async |_| unreachable!("no dispatch while consent is unavailable"),
        )
        .await;
        sqlx::query("ALTER TABLE unavailable_consents RENAME TO artifact_consents")
            .execute(db)
            .await?;
        assert!(result.is_err());
        let receipt: (String, i32) = sqlx::query_as(
            "UPDATE notification_deliveries SET available_at=now(),dispatch_at=now()
             WHERE id=$1 RETURNING status,attempts",
        )
        .bind(id)
        .fetch_one(db)
        .await?;
        assert_eq!(receipt, ("queued".into(), 0));
    }
    assert!(
        next(
            &mut queue,
            db,
            &sender,
            crate::rules::permitted,
            async |_| {
                assert!(!completed);
                Some(201)
            }
        )
        .await?
    );
    queue.duplicate(id).await?;
    assert!(
        next(
            &mut queue,
            db,
            &sender,
            crate::rules::permitted,
            async |_| unreachable!("duplicate")
        )
        .await?
    );
    let status =
        sqlx::query_scalar::<_, String>("SELECT status FROM notification_deliveries WHERE id=$1")
            .bind(id)
            .fetch_one(db)
            .await?;
    assert_eq!(status, if completed { "cancelled" } else { "sent" });
    let mut headers = axum::http::HeaderMap::new();
    headers.insert("cookie", "__Host-artifacts-device=fixture".parse()?);
    let device_claim = || claim(db, &headers, "https://todo.test", id, FIXTURE_ENDPOINT);
    let expected = (!completed).then(|| json!({"title":"Todo","url":"/todos/demo"}));
    assert_eq!(device_claim().await?, expected);
    assert!(device_claim().await?.is_none());
    Ok(())
}

#[tokio::test]
#[ignore = "requires disposable PUSH_FIXTURE_DATABASE_URL with pgmq and NATS_URL with JetStream"]
async fn durable_queue() -> Result<()> {
    let mut queue = Queue::fixture(Kind::Notifications).await?;
    let db = PgPool::connect(&env::var("PUSH_FIXTURE_DATABASE_URL")?).await?;
    sqlx::raw_sql(
        "CREATE EXTENSION pgmq;
        SELECT pgmq.create('builds');
        CREATE TABLE store_events(seq bigint,owner_id text,event jsonb,created_at timestamptz);
        CREATE TABLE builds(id uuid PRIMARY KEY, status text);
        CREATE TABLE users(id text PRIMARY KEY,suspended boolean,revoked_at timestamptz);
        CREATE TABLE artifact_consents(actor text,artifact_id uuid,decision text);
        CREATE TABLE installations(id uuid PRIMARY KEY,owner_id text,actor text,artifact_id uuid default gen_random_uuid(),
            origin text default 'https://app.test',secret bytea default sha256(convert_to('alice-device','UTF8')),
            paired boolean default true,expires_at timestamptz default now()+interval '1 day');
        CREATE TABLE notification_rules(installation_id uuid, id text, connection_id text,
            definition jsonb, updated_at text default 'v1',cursor text, PRIMARY KEY(installation_id,id));",
    )
    .execute(&db)
    .await?;
    sqlx::raw_sql(include_str!("../../migrations/0007_push.sql"))
        .execute(&db)
        .await?;
    sqlx::raw_sql(
        include_str!("../../migrations/0015_notifications.sql")
            .split_once("CREATE OR REPLACE FUNCTION")
            .unwrap()
            .0,
    )
    .execute(&db)
    .await?;
    sqlx::raw_sql(include_str!("../../migrations/0017_push.sql"))
        .execute(&db)
        .await?;
    sqlx::raw_sql(include_str!("../../migrations/0021_job_outbox.sql"))
        .execute(&db)
        .await?;
    sqlx::raw_sql(include_str!("../../migrations/0022_intents.sql"))
        .execute(&db)
        .await?;
    let dir = tempfile::tempdir()?;
    let sender = Sender::load(&dir.path().join("vapid"), "mailto:admin@example.org".into())?;
    let installation = Uuid::new_v4();
    sqlx::query("INSERT INTO installations VALUES ($1,$2,'alice')")
        .bind(installation)
        .bind(OWNER)
        .execute(&db)
        .await?;
    sqlx::query("INSERT INTO notification_rules VALUES ($1,'rule','remote','{}')")
        .bind(installation)
        .execute(&db)
        .await?;
    access::as_actor("alice".into(), register_fixture(&db, installation)).await?;
    let payload = json!({"title":"Hello"});
    let allow = async |_: &PgPool, _: Uuid, _: &str| Ok(access::actor() == "alice");
    for _ in 0..2 {
        enqueue(&db, installation, "rule", "v1", "1", &payload).await?;
    }
    assert!(next(&mut queue, &db, &sender, allow, async |_| Some(503)).await?);
    let first = sqlx::query_scalar::<_, Uuid>("SELECT id FROM notification_deliveries")
        .fetch_one(&db)
        .await?;
    queue.duplicate(first).await?;
    assert!(
        next(&mut queue, &db, &sender, allow, async |_| unreachable!(
            "early retry"
        ))
        .await?
    );
    assert!(!next(&mut queue, &db, &sender, allow, async |_| unreachable!()).await?);
    sqlx::query("UPDATE notification_deliveries SET available_at=now(),dispatch_at=now()")
        .execute(&db)
        .await?;
    assert!(next(&mut queue, &db, &sender, allow, async |_| Some(201)).await?);
    queue.duplicate(first).await?;
    assert!(
        next(&mut queue, &db, &sender, allow, async |_| unreachable!(
            "already sent"
        ))
        .await?
    );
    enqueue(&db, installation, "rule", "v1", "1", &payload).await?;
    enqueue(&db, installation, "rule", "obsolete", "discard", &payload).await?;
    assert!(!next(&mut queue, &db, &sender, allow, async |_| unreachable!()).await?);
    let row = sqlx::query_as::<_, (String, i32, bool)>(
        "SELECT status,attempts,payload IS NULL FROM notification_deliveries",
    )
    .fetch_one(&db)
    .await?;
    assert_eq!(row, ("sent".to_owned(), 2, false));
    enqueue(&db, installation, "rule", "v1", "2", &payload).await?;
    assert!(
        next(
            &mut queue,
            &db,
            &sender,
            async |_, _, _| Ok(false),
            async |_| unreachable!()
        )
        .await?
    );
    enqueue(&db, installation, "rule", "v1", "3", &payload).await?;
    assert!(
        next(
            &mut queue,
            &db,
            &sender,
            async |db: &PgPool, _, _| {
                sqlx::query("UPDATE notification_rules SET updated_at='v2'")
                    .execute(db)
                    .await?;
                Ok(true)
            },
            async |_| unreachable!("superseded rule")
        )
        .await?
    );
    enqueue(&db, installation, "rule", "v2", "4", &payload).await?;
    sqlx::query("UPDATE installations SET actor='bob'")
        .execute(&db)
        .await?;
    assert!(
        next(
            &mut queue,
            &db,
            &sender,
            async |_, _, _| unreachable!(),
            async |_| unreachable!()
        )
        .await?
    );
    sqlx::query("UPDATE installations SET actor='alice'")
        .execute(&db)
        .await?;
    sqlx::raw_sql("CREATE VIEW notification_authority AS SELECT r.*,r.updated_at AS generation,
            i.owner_id,false AS visible FROM notification_rules r JOIN installations i ON i.id=r.installation_id;
        INSERT INTO notification_rules SELECT installation_id,'second','remote','{}' FROM notification_rules;")
        .execute(&db).await?;
    for _ in 0..2 {
        crate::rules::reconcile(&db).await?;
    }
    assert!(
        next(
            &mut queue,
            &db,
            &sender,
            async |_, _, _| unreachable!("not an app rule"),
            async |_| Some(201)
        )
        .await?
    );
    assert!(
        !next(&mut queue, &db, &sender, allow, async |_| unreachable!(
            "duplicate notice"
        ))
        .await?
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM notification_deliveries
        WHERE rule_id IS NULL AND status='sent'"
        )
        .fetch_one(&db)
        .await?,
        1
    );
    let notice = sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM notification_deliveries WHERE rule_id IS NULL",
    )
    .fetch_one(&db)
    .await?;
    let mut headers = axum::http::HeaderMap::new();
    let origin = "https://app.test";
    let endpoint = "https://fcm.googleapis.com/wp/fixture";
    assert!(
        claim(&db, &headers, origin, notice, endpoint)
            .await?
            .is_none()
    );
    headers.insert("cookie", "__Host-artifacts-device=alice-device".parse()?);
    assert!(
        claim(&db, &headers, origin, notice, "https://wrong.test")
            .await?
            .is_none()
    );
    sqlx::query("UPDATE installations SET paired=false")
        .execute(&db)
        .await?;
    assert!(
        claim(&db, &headers, origin, notice, endpoint)
            .await?
            .is_none()
    );
    sqlx::query("UPDATE installations SET paired=true,actor='bob'")
        .execute(&db)
        .await?;
    assert!(
        claim(&db, &headers, origin, notice, endpoint)
            .await?
            .is_none()
    );
    sqlx::query("UPDATE installations SET actor='alice'")
        .execute(&db)
        .await?;
    assert_eq!(
        claim(&db, &headers, origin, notice, endpoint).await?,
        Some(json!({"system":true}))
    );
    assert!(
        claim(&db, &headers, origin, notice, endpoint)
            .await?
            .is_none()
    );
    sqlx::query("UPDATE notification_rules SET paused=NULL,updated_at='v2'")
        .execute(&db)
        .await?;
    enqueue(&db, installation, "rule", "v2", "5", &payload).await?;
    assert!(next(&mut queue, &db, &sender, allow, async |_| Some(410)).await?);
    assert!(
        !sqlx::query_scalar::<_, bool>("SELECT EXISTS(SELECT FROM push_subscriptions)")
            .fetch_one(&db)
            .await?
    );
    access::as_actor("alice".into(), register_fixture(&db, installation)).await?;
    crate::rules::reconcile(&db).await?;
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM notification_rules WHERE paused='expired' AND cursor IS NULL"
        )
        .fetch_one(&db)
        .await?,
        2
    );
    let generation: String =
        sqlx::query_scalar("SELECT updated_at FROM notification_rules WHERE id='rule'")
            .fetch_one(&db)
            .await?;
    enqueue(&db, installation, "rule", &generation, "6", &payload).await?;
    assert!(!next(&mut queue, &db, &sender, allow, async |_| unreachable!()).await?);
    Ok(())
}
