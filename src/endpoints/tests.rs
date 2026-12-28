use super::*;
use crate::{
    Storage, identity, oauth,
    rpc::{BridgeOperation, Target, target},
};
use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Request, StatusCode, header},
};
use sqlx::PgPool;
use tonic::{Code, codegen::Service as _};

async fn todo_version(storage: &Storage) -> anyhow::Result<Value> {
    let schema = json!({
        "type":"object", "additionalProperties":false, "required":["title","completed"],
        "properties":{"title":{"type":"string"},"completed":{"type":"boolean"}}
    });
    let store = access::as_actor(
        "alice".into(),
        crate::stores::call(storage, "create_store", json!({"spec":{
            "name":"Todo", "relational":{"collections":[{"name":"todos","schemaJson":schema.to_string()}]}
        }})),
    ).await?;
    let store_id = store["store"]["id"].as_str().context("Missing store ID")?;
    let mut manifest: Value =
        serde_json::from_str(include_str!("../../examples/todo/artifact.json"))?;
    manifest["external"] = json!(true);
    manifest["stores"]["tasks"]["id"] = json!(store_id);

    let mut hashes = Files::new();
    let mut files = vec![];
    for path in [
        "artifact.json",
        "server/create.js",
        "server/list.js",
        "server/get.js",
        "server/complete.js",
        "server/update.js",
        "server/delete.js",
        "server/plan.js",
        "skills/manage-tasks/SKILL.md",
        "skills/manage-tasks/references/reminders.md",
    ] {
        let data = if path == "artifact.json" {
            manifest.to_string()
        } else {
            std::fs::read_to_string(format!("examples/todo/{path}"))?
        };
        let hash = format!("{:x}", Sha256::digest(data.as_bytes()));
        storage
            .blobs
            .put(&format!("{OWNER}/{hash}").into(), data.into())
            .await?;
        files.push(json!({"path":path,"data":{"sha256":hash}}));
        hashes.insert(path.to_owned(), hash);
    }
    validate(&storage.blobs, &hashes).await?;
    let call = BridgeOperation::CallTool as i32;
    let version = json!({
        "files":files,
        "bindings":[
            {"alias":"todo","connectionId":"self","operations":[call,BridgeOperation::ReadResource as i32],
             "tools":["create_task","complete_task","update_task"],"resourcePrefixes":["todo://tasks"]},
            {"alias":"artifacts","connectionId":"artifacts","operations":[call],
             "tools":["write_batch","get_record","find_records"],
             "resourcePrefixes":[format!("artifacts://stores/{store_id}/collections/todos/")]}
        ],
        "access":{"purposes":{"todo":"Manage tasks","artifacts":"Store tasks"}}
    });
    access::validate(&version)?;
    Ok(version)
}

struct Todo {
    service: Service,
    app: Router,
    id: Uuid,
    target: Target,
}

impl Todo {
    async fn new() -> anyhow::Result<Self> {
        let issuer = std::env::var("OIDC_ISSUER")?;
        std::env::var("OAUTH_KEY_PATH")?;
        let db = PgPool::connect(&std::env::var("ENDPOINT_TODO_FIXTURE_DATABASE_URL")?).await?;
        anyhow::ensure!(
            sqlx::query_scalar::<_, bool>(
                "SELECT NOT EXISTS (SELECT FROM pg_tables WHERE schemaname='public')"
            )
            .fetch_one(&db)
            .await?,
            "Todo fixture requires an empty disposable database"
        );
        sqlx::migrate::Migrator::new(std::path::Path::new("migrations"))
            .await?
            .run(&db)
            .await?;
        let storage = Storage {
            db: db.clone(),
            changes: tokio::sync::broadcast::channel(8).0,
            blobs: Arc::new(object_store::memory::InMemory::new()),
        };
        let (id, build, origin) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
        sqlx::query("INSERT INTO users(id,issuer,subject,name) VALUES ('alice',$1,'alice','Alice'),('bob',$1,'bob','Bob')")
            .bind(issuer).execute(&db).await?;
        let version = todo_version(&storage).await?;
        sqlx::query(
            "INSERT INTO origins(id,origin,principal) VALUES ($1,'https://todo.test','alice')",
        )
        .bind(origin)
        .execute(&db)
        .await?;
        sqlx::query("INSERT INTO documents(owner_id,kind,id,body,principal,acl) VALUES ($1,'artifact',$2,$3,'alice',$4)")
            .bind(OWNER).bind(id).bind(json!({"originId":origin,"versions":[version]}))
            .bind(json!({"members":{"bob":"viewer"}})).execute(&db).await?;
        sqlx::query("INSERT INTO builds(id,artifact_id,version,shell_id,digest,status,actor,endpoint_abi) VALUES ($1,$2,1,'solid','todo','succeeded','alice',1)")
            .bind(build).bind(id).execute(&db).await?;
        sqlx::query("INSERT INTO promotions(artifact_id,active) VALUES ($1,$2)")
            .bind(id)
            .bind(build)
            .execute(&db)
            .await?;

        let mut consent = access::manifest(&version);
        consent["destinations"]["todo"] =
            json!({"endpoint":"self","auth":"Artifact access and separate server consent"});
        for (actor, token) in [("alice", "A"), ("bob", "B")] {
            sqlx::query("INSERT INTO artifact_consents(actor,artifact_id,manifest,decision) VALUES ($1,$2,$3,'approved')")
                .bind(actor).bind(id).bind(&consent).execute(&db).await?;
            assert!(consent::approved(&db, actor, id, &version).await);
            sqlx::query("INSERT INTO mcp_grants(id,user_id,client_id,redirect_uri,resource,scopes,challenge,allow_refresh,access_hash,access_expires_at,expires_at)
                VALUES ($1,$2,'fixture','http://localhost/cb',$3,'{endpoint:read,endpoint:call}','',false,$4,now()+interval '1 hour',now()+interval '1 hour')")
                .bind(Uuid::new_v4()).bind(actor).bind(format!("{}/mcp/{id}", identity::origin()))
                .bind(Sha256::digest(token.repeat(43)).to_vec()).execute(&db).await?;
        }
        sqlx::query(
            "UPDATE artifact_consents SET manifest='{}',trusted_owner='alice' WHERE artifact_id=$1 AND actor='alice'",
        )
        .bind(id)
        .execute(&db)
        .await?;
        assert!(!consent::approved(&db, "alice", id, &version).await);
        sqlx::query("UPDATE artifact_consents SET manifest=jsonb_build_object('destinations',$2::jsonb) WHERE artifact_id=$1 AND actor='alice'")
            .bind(id).bind(&consent["destinations"]).execute(&db).await?;
        for (owner, expected) in [("bob", false), ("alice", true)] {
            sqlx::query("UPDATE artifact_consents SET trusted_owner=$2 WHERE artifact_id=$1 AND actor='alice'").bind(id).bind(owner).execute(&db).await?;
            assert_eq!(
                consent::approved(&db, "alice", id, &version).await,
                expected
            );
        }
        let mut draft = version.clone();
        draft["title"] = json!("Unpublished");
        assert!(!consent::approved(&db, "alice", id, &draft).await);
        let session = Sha256::digest(b"todo fixture").to_vec();
        sqlx::query("INSERT INTO browser_sessions(token_hash,user_id,origin,expires_at) VALUES ($1,'alice',$2,now()+interval '1 hour')")
            .bind(&session).bind(identity::origin()).execute(&db).await?;
        let launch_id = sqlx::query_scalar("INSERT INTO launches(owner_id,build_id,origin_id,actor,browser_session) VALUES ($1,$2,$3,'alice',$4) RETURNING id::text")
            .bind(OWNER).bind(build).bind(origin).bind(session).fetch_one(&db).await?;
        let target = Target {
            route: Some(target::Route::Binding(LaunchBinding {
                launch_id,
                alias: "todo".into(),
            })),
        };
        let service = Service(storage, oauth::Service::new(db)?);
        Ok(Self {
            app: routes(service.clone()),
            service,
            id,
            target,
        })
    }

    async fn internal(&self, actor: &str, method: &str, params: Value) -> Result<Value> {
        access::as_actor(
            actor.into(),
            self.service
                .invoke(Some(self.target.clone()), method, params),
        )
        .await
    }

    async fn external(&self, token: &str, method: &str, params: Value) -> anyhow::Result<Value> {
        let request = Request::post(format!("/mcp/{}", self.id))
            .header(header::HOST, "localhost")
            .header(header::ACCEPT, "application/json, text/event-stream")
            .header(header::CONTENT_TYPE, "application/json")
            .header(
                header::AUTHORIZATION,
                format!("Bearer {}", token.repeat(43)),
            )
            .body(Body::from(
                json!({"jsonrpc":"2.0","id":1,"method":method,"params":params}).to_string(),
            ))?;
        let response = self.app.clone().call(request).await?;
        assert_eq!(response.status(), StatusCode::OK);
        Ok(serde_json::from_slice(
            &to_bytes(response.into_body(), 32768).await?,
        )?)
    }
}

fn resource(result: &Value) -> anyhow::Result<Value> {
    let text = result["contents"][0]["text"]
        .as_str()
        .with_context(|| format!("Missing resource: {result}"))?;
    Ok(serde_json::from_str(text)?)
}

fn assert_denied(response: &Value) {
    // A failed store call is deliberately opaque once it crosses the guest boundary.
    assert!(
        matches!(response["error"]["code"].as_i64(), Some(-32003 | -32603))
            && response.get("result").is_none(),
        "{response}"
    );
}

#[tokio::test]
#[ignore = "requires empty disposable ENDPOINT_TODO_FIXTURE_DATABASE_URL with pgmq, OIDC_ISSUER, fixture OAUTH_KEY_PATH and release artifacts-runtime beside the test binary"]
async fn todo_through_launch_and_external_mcp() -> anyhow::Result<()> {
    let todo = Todo::new().await?;
    let db = &todo.service.0.db;
    let create = |key: &str| json!({"name":"create_task","arguments":{"title":"Plant herbs","idempotencyKey":key}});
    let complete = |task: &Value| json!({"name":"complete_task","arguments":{"id":task["id"],"expectedRevision":task["revision"]}});
    let read = json!({"uri":"todo://tasks/task-first"});
    let created = todo.external("A", "tools/call", create("first")).await?;
    let first = &created["result"]["structuredContent"];
    assert_eq!(first["id"], "task-first", "{created}");
    assert_eq!(
        first["fields"],
        json!({"title":"Plant herbs","completed":false})
    );
    assert!(first["revision"].is_string());
    let retry = todo
        .internal("alice", "tools/call", create("first"))
        .await?;
    assert_eq!(retry["structuredContent"], *first);
    let list = todo
        .internal("alice", "resources/read", json!({"uri":"todo://tasks"}))
        .await?;
    assert_eq!(resource(&list)?["records"], json!([first]));

    let renamed = todo
        .internal(
            "alice",
            "tools/call",
            json!({"name":"update_task","arguments":{
                "id":first["id"],"title":"Plant thyme","expectedRevision":first["revision"]
            }}),
        )
        .await?;
    let current = &renamed["structuredContent"];
    assert_ne!(current["revision"], first["revision"]);
    let stale = todo.external("A", "tools/call", complete(first)).await?;
    assert_eq!(stale["error"]["code"], -32603, "{stale}");
    let latest = todo.external("A", "resources/read", read.clone()).await?;
    assert_eq!(resource(&latest["result"])?, *current);
    let done = todo
        .internal("alice", "tools/call", complete(current))
        .await?;
    assert_eq!(
        done["structuredContent"]["fields"],
        json!({"title":"Plant thyme","completed":true})
    );
    let persisted = todo.external("A", "resources/read", read.clone()).await?;
    assert_eq!(resource(&persisted["result"])?, done["structuredContent"]);

    let second = todo
        .internal("alice", "tools/call", create("second"))
        .await?;
    let finished = todo
        .external("A", "tools/call", complete(&second["structuredContent"]))
        .await?;
    assert_eq!(
        finished["result"]["structuredContent"]["fields"]["completed"], true,
        "{finished}"
    );
    let events: Vec<Value> = sqlx::query_scalar("SELECT e.data FROM endpoint_events e JOIN endpoint_event_streams s ON s.id=e.stream_id WHERE s.actor='alice' AND s.name='task.completed' ORDER BY e.seq")
        .fetch_all(db).await?;
    assert_eq!(events, [json!({}), json!({})]);

    // Bob has artifact access and consent, but neither Alice's launch nor her store.
    let stolen = todo
        .internal("bob", "resources/read", read.clone())
        .await
        .unwrap_err();
    assert_eq!(stolen.code(), Code::Unauthenticated);
    let catalog = todo.external("B", "tools/list", json!({})).await?;
    assert!(catalog["result"]["tools"].is_array(), "{catalog}");
    assert_denied(&todo.external("B", "resources/read", read.clone()).await?);
    assert_denied(&todo.external("B", "tools/call", create("third")).await?);
    let list = todo
        .internal("alice", "resources/read", json!({"uri":"todo://tasks"}))
        .await?;
    assert_eq!(resource(&list)?["records"].as_array().unwrap().len(), 2);

    sqlx::query(
        "UPDATE artifact_consents SET decision='revoked' WHERE actor='alice' AND artifact_id=$1",
    )
    .bind(todo.id)
    .execute(db)
    .await?;
    let revoked = todo
        .internal("alice", "resources/read", read.clone())
        .await
        .unwrap_err();
    assert_eq!(revoked.code(), Code::Unauthenticated);
    assert_denied(&todo.external("A", "resources/read", read).await?);
    assert_denied(&todo.external("A", "tools/call", create("revoked")).await?);
    Ok(())
}
