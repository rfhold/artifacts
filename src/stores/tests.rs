use super::*;

fn participant(actor: &str) -> Policy {
    Policy::new(actor,Some("manager"),&json!({
        "roles":{
            "collections":{
                "topics":{"authorField":"by","visibilityField":"visibility"},
                "posts":{"authorField":"by","parent":{"collection":"topics","field":"topic"}}
            },
            "grants":{"access":[
                {"collection":"topics","scope":"all","operations":["read","create","update","delete"]},
                {"collection":"posts","scope":"all","operations":["read","create","update","delete"],"fields":["text"]}
            ]}
        },
        "assignments":{"authenticated":["access"]}
    }),actor=="admin").unwrap()
}

fn board() -> Body {
    let mut body = Body {
        policy: participant("alice"),
        ..Default::default()
    };
    body.set_spec(serde_json::from_value(json!({
        "name":"Board","relational":{
            "collections":[{"name":"topics","schemaJson":"{\"type\":\"object\"}"},
                {"name":"posts","schemaJson":"{\"type\":\"object\",\"properties\":{\"topic\":{\"type\":\"string\"}}}"}],
            "relationships":[{"name":"topic","fromCollection":"posts","fromField":"topic","toCollection":"topics","cardinality":2}]
        }
    })).unwrap()).unwrap();
    body
}

fn write(collection: &str, id: &str, fields: Value, revision: Option<&str>) -> Mutation {
    serde_json::from_value(json!({"put":{"key":{"collection":collection,"id":id},"fieldsJson":fields.to_string(),"expectedRevision":revision}})).unwrap()
}

#[test]
fn artifact_audience_gates_parent_and_child_even_after_grants_or_revocation() {
    let fixture: Value =
        serde_json::from_str(include_str!("../../examples/comments/stores.json")).unwrap();
    let acl = &fixture["policies"]["conversations"];
    let policy = |actor| Policy::new(actor, Some("manager"), acl, true).unwrap();
    let mut body = Body {
        policy: policy("alice"),
        ..Body::default()
    };
    body.set_spec(
        serde_json::from_value(json!({
            "name":"Discussion","relational":{"collections":[
                {"name":"threads","schemaJson":"{\"type\":\"object\"}"},
                {"name":"comments","schemaJson":"{\"type\":\"object\"}"}
            ]}
        }))
        .unwrap(),
    )
    .unwrap();
    let topic = || {
        write(
            "threads",
            "a",
            json!({"visibility":"shared","artifactId":"first"}),
            None,
        )
    };
    let reply = |id: &str, artifact: &str| {
        write(
            "comments",
            id,
            json!({"threadId":"a","artifactId":artifact}),
            None,
        )
    };
    assert!(body.apply(vec![topic()]).is_err());
    body.policy.audience.insert("first".into());
    let written = body.apply(vec![reply("c", "first"), topic()]).unwrap();
    let event = json!([[],[
        {"path":"comments/c","guard":body.item("comments/c").unwrap().guard()},
        {"path":"threads/a","guard":body.item("threads/a").unwrap().guard()}
    ]]);
    assert!(body.event_visible(&json!({}), &event));
    for actor in ["bob", "alice", "manager"] {
        body.policy = policy(actor);
        for (collection, id) in [("threads", "a"), ("comments", "c")] {
            assert!(body.readable(&format!("{collection}/{id}")).is_err());
            assert!(
                body.find(FindRecordsRequest {
                    collection: collection.into(),
                    ..Default::default()
                })
                .unwrap()
                .records
                .is_empty()
            );
        }
        assert!(!body.event_visible(&json!({}), &event));
        assert!(body.apply(vec![reply("denied", "first")]).is_err());
        body.policy
            .audience
            .extend(["first".to_string(), "second".to_string()]);
        assert!(body.readable("comments/c").is_ok());
        assert!(
            body.apply(vec![write(
                "threads",
                "a",
                json!({"visibility":"shared","artifactId":"second"}),
                Some(&written[1].revision)
            )])
            .is_err()
        );
    }
    assert!(body.apply(vec![reply("mismatch", "second")]).is_err());
}

#[test]
fn private_parent_governs_batches_lists_relations_and_history_even_for_owner() {
    let mut body = board();
    let written = body
        .apply(vec![
            write("posts", "one", json!({"topic":"a","text":"secret"}), None),
            write("topics", "a", json!({"visibility":"private"}), None),
            write("topics", "b", json!({"visibility":"shared"}), None),
            write("posts", "two", json!({"topic":"b","text":"hello"}), None),
        ])
        .unwrap();
    assert_eq!(
        body.item("posts/one").unwrap().fields().unwrap()["by"],
        "alice"
    );
    let history = json!([[],[
        {"path":"posts/one","guard":body.item("posts/one").unwrap().guard()},
        {"path":"topics/a","guard":body.item("topics/a").unwrap().guard()}
    ]]);
    let req: ListRelatedRecordsRequest = serde_json::from_value(
        json!({"storeId":"board","record":written[1].key,"inverse":"posts.topic"}),
    )
    .unwrap();
    assert_eq!(
        body.related(req.clone()).unwrap().records,
        [written[0].clone()]
    );
    assert!(body.event_visible(&json!({}), &history));
    for actor in ["bob", "admin", "manager"] {
        body.policy = participant(actor);
        assert!(body.readable("posts/one").is_err());
        assert!(body.related(req.clone()).is_err());
        assert!(!body.event_visible(&json!({}), &history));
        let page = body
            .find(FindRecordsRequest {
                collection: "posts".into(),
                limit: 1,
                ..Default::default()
            })
            .unwrap();
        assert_eq!(page.records, [written[3].clone()]);
        assert!(page.next_cursor.is_empty());
        assert!(
            body.apply(vec![write(
                "topics",
                "a",
                json!({"visibility":"shared"}),
                Some(&written[1].revision)
            )])
            .is_err()
        );
    }
    body.policy = participant("alice");
    body.apply(vec![write(
        "topics",
        "a",
        json!({"visibility":"shared"}),
        Some(&written[1].revision),
    )])
    .unwrap();
    body.policy = participant("bob");
    assert!(body.readable("posts/one").is_ok());
    assert!(!body.event_visible(&json!({}), &history));
    assert!(
        body.apply(vec![write(
            "posts",
            "one",
            json!({"topic":"a","extra":true}),
            Some(&written[0].revision)
        )])
        .is_err()
    );
    assert!(
        body.apply(vec![write(
            "posts",
            "one",
            json!({"topic":"b"}),
            Some(&written[0].revision)
        )])
        .is_err()
    );
    body.apply(vec![write(
        "posts",
        "one",
        json!({"topic":"a","text":"edit"}),
        Some(&written[0].revision),
    )])
    .unwrap();
    assert_eq!(
        body.item("posts/one").unwrap().fields().unwrap()["by"],
        "alice"
    );
}

#[test]
fn rejects_spoofed_authors_and_private_replies() {
    let mut body = board();
    assert!(
        body.apply(vec![write(
            "topics",
            "a",
            json!({"by":"bob","visibility":"shared"}),
            None
        )])
        .is_err()
    );
    body.apply(vec![write(
        "topics",
        "a",
        json!({"visibility":"private"}),
        None,
    )])
    .unwrap();
    body.policy = participant("bob");
    assert!(
        body.apply(vec![write("posts", "reply", json!({"topic":"a"}), None)])
            .is_err()
    );
}

#[test]
fn object_grants_isolate_visitors_and_owners() {
    let acl = json!({"roles":{"grants":{
        "drop":[{"prefix":"in/","operations":["create"],"scope":"all"},{"prefix":"in/","operations":["read"],"scope":"own"}],
        "writer":[{"prefix":"in/","operations":["read","update","move","create"],"scope":"own"}]
    }},"assignments":{"public":["drop"],"alice":["writer"],"bob":["writer"]}});
    let role = |actor| Policy::new(actor, Some("owner"), &acl, false);
    assert!(role("").is_err() && role("unknown").is_err());
    let public = role("public").unwrap();
    let alice = role("alice").unwrap();
    assert!(public.permits(true, "in/file", "create", &public.creator(), &[]));
    assert!(!public.permits(true, "in/file", "read", &public.creator(), &[]));
    assert!(
        !role("bob")
            .unwrap()
            .permits(true, "in/file", "update", &alice.creator(), &[])
    );
    assert!(alice.permits(true, "in/file", "move", &alice.creator(), &[]));
    assert!(!alice.permits(true, "out/file", "move", &alice.creator(), &[]));
}

#[test]
fn move_object_checks_both_paths_before_changing_the_snapshot() {
    use tonic::Code;
    let mut snapshot = Snapshot::decode((
        "docs".into(),
        5,
        json!({
            "kind":"objects","name":"Docs","items":[
                {"path":"old","data":{"sha256":"hash","type":"text/plain"},"size":12},
                {"path":"taken","data":{"sha256":"other"}}
            ]
        }),
    ))
    .unwrap();
    let body = &mut snapshot.body;
    let before = serde_json::to_value(&*body).unwrap();
    for (source, destination, revision, code) in [
        ("missing", "new", "5", Code::NotFound),
        ("old", "new", "4", Code::Aborted),
        ("old", "taken", "5", Code::AlreadyExists),
        ("old", "old", "5", Code::AlreadyExists),
        ("old", "../new", "5", Code::InvalidArgument),
        ("old", "dir//new", "5", Code::InvalidArgument),
    ] {
        let err = body
            .move_object(source, destination.into(), revision)
            .err()
            .unwrap();
        assert_eq!(err.code(), code);
        assert_eq!(serde_json::to_value(&*body).unwrap(), before);
    }
    body.move_object("old", "dir/new".into(), "5").unwrap();
    assert!(body.item("old").is_err());
    let moved = body.item("dir/new").unwrap();
    assert_ne!(moved.revision, "5");
    assert_eq!(moved.data, before["items"][0]["data"]);
    assert_eq!(moved.extra["size"], 12);
    assert!(moved.extra["updatedAt"].is_string());
    assert_eq!(body.item("taken").unwrap().revision, "5");
}

fn tree() -> Body {
    let spec = serde_json::from_value(json!({
        "name":"Tree",
        "relational":{
            "collections":[{"name":"nodes","schemaJson":json!({
                "type":"object","additionalProperties":false,
                "properties":{"children":{"type":"array","items":{"type":"string"}},"weight":{"type":"number"}}
            }).to_string()}],
            "relationships":[{"name":"contains","fromCollection":"nodes","fromField":"children",
                "toCollection":"nodes","cardinality":3}]
        }
    })).unwrap();
    let mut body = Body {
        policy: Policy::new("owner", Some("owner"), &json!({}), true).unwrap(),
        ..Default::default()
    };
    body.set_spec(spec).unwrap();
    assert_eq!(
        body.schema["relationships"][0]["cardinality"],
        "one-to-many"
    );
    body
}

fn put_json(id: &str, fields: Value) -> Value {
    json!({"put":{"key":{"collection":"nodes","id":id},"fieldsJson":fields.to_string()}})
}

fn put(id: &str, fields: Value) -> Mutation {
    serde_json::from_value(put_json(id, fields)).unwrap()
}

#[tokio::test]
async fn guest_checks_the_selected_page_and_the_write_reply() {
    let mut body = tree();
    body.schema["collections"][0]["schema"]["properties"]["text"] = json!({"type":"string"});
    for id in ["a", "b"] {
        body.apply(vec![put(id, json!({"text":"x".repeat(guest::IPC / 2)}))])
            .unwrap();
    }
    let mut req = FindRecordsRequest {
        collection: "nodes".into(),
        ..Default::default()
    };
    assert_eq!(body.find(req.clone()).unwrap().records.len(), 2);
    crate::endpoints::GUEST
        .scope((), async {
            assert_eq!(
                body.find(req.clone()).unwrap_err().code(),
                tonic::Code::ResourceExhausted
            );
            req.limit = 1;
            req.cursor = body.find(req.clone()).unwrap().next_cursor;
            assert_eq!(
                body.find(req).unwrap().records[0].key.as_ref().unwrap().id,
                "b"
            );

            let put = put("c", json!({"text":"x".repeat(guest::IPC - 32)}));
            assert_eq!(
                body.apply(vec![put]).unwrap_err().code(),
                tonic::Code::ResourceExhausted
            );
            assert!(body.item("nodes/c").is_err());
        })
        .await;
}

#[tokio::test]
#[ignore = "requires a disposable GUEST_STORE_FIXTURE_DATABASE_URL"]
async fn guest_store_limits_before_transfer_and_commit() -> anyhow::Result<()> {
    use crate::endpoints::GUEST;
    use base64::engine::general_purpose::STANDARD;
    use tonic::Code;

    let db = sqlx::PgPool::connect(&std::env::var("GUEST_STORE_FIXTURE_DATABASE_URL")?).await?;
    sqlx::migrate::Migrator::new(std::path::Path::new("migrations"))
        .await?
        .run(&db)
        .await?;
    let storage = Storage {
        db,
        changes: tokio::sync::broadcast::channel(8).0,
        blobs: std::sync::Arc::new(object_store::memory::InMemory::new()),
    };
    let actor = Uuid::new_v4().to_string();
    let invoke = |name, args| crate::access::as_actor(actor.clone(), call(&storage, name, args));
    let objects = invoke(
        "create_store",
        json!({"spec":{"name":"Objects","objects":{}}}),
    )
    .await?;
    let id = &objects["store"]["id"];
    let key = json!({"storeId":id,"key":"large"});
    let data = STANDARD.encode(vec![0; guest::IPC / 4 * 3]);
    invoke("put_object", json!({"key":key,"data":data})).await?;
    let read = || invoke("read_object", json!({"key":key}));
    assert_eq!(
        GUEST.scope((), read()).await.unwrap_err().code(),
        Code::ResourceExhausted
    );
    sqlx::query(
        "UPDATE documents SET body=jsonb_set(body,'{items,0,size}','1') WHERE id=$1::text::uuid",
    )
    .bind(id.as_str().unwrap())
    .execute(&storage.db)
    .await?;
    assert_eq!(
        GUEST.scope((), read()).await.unwrap_err().code(),
        Code::ResourceExhausted
    );
    assert_eq!(read().await?["data"], data);
    for key in ["a", "b"] {
        let key = json!({"storeId":id,"key":key});
        invoke(
            "put_object",
            json!({"key":key,"data":"eA==","contentType":"\n".repeat(guest::IPC / 4)}),
        )
        .await?;
        let small = GUEST
            .scope((), invoke("read_object", json!({"key":key})))
            .await?;
        assert_eq!(small["data"], "eA==");
    }
    let list = || invoke("list_objects", json!({"storeId":id}));
    assert_eq!(
        GUEST.scope((), list()).await.unwrap_err().code(),
        Code::ResourceExhausted
    );
    assert_eq!(list().await?["objects"].as_array().unwrap().len(), 3);

    let records = invoke(
        "create_store",
        json!({"spec":{"name":"Records","relational":{
            "collections":[{"name":"nodes","schemaJson":"{\"type\":\"object\"}"}]
        }}}),
    )
    .await?;
    let id = &records["store"]["id"];
    let write = |key, size| {
        invoke(
            "write_batch",
            json!({"storeId":id,"mutations":[put_json(key,json!({"text":"x".repeat(size)}))]}),
        )
    };
    GUEST.scope((), write("ok", 32)).await?;
    let large = guest::IPC - 32;
    assert_eq!(
        GUEST
            .scope((), write("large", large))
            .await
            .unwrap_err()
            .code(),
        Code::ResourceExhausted
    );
    let get = |key| {
        invoke(
            "get_record",
            json!({"storeId":id,"key":{"collection":"nodes","id":key}}),
        )
    };
    assert_eq!(get("large").await.unwrap_err().code(), Code::NotFound);
    write("large", large).await?;
    assert_eq!(
        GUEST.scope((), get("large")).await.unwrap_err().code(),
        Code::ResourceExhausted
    );
    GUEST.scope((), get("ok")).await?;
    write("padded", guest::IPC - 1024).await?;
    write("another", guest::IPC - 1024).await?;
    write("almost", guest::IPC - 4096).await?;
    assert_eq!(
        GUEST
            .scope((), write("overflow", 8192))
            .await
            .unwrap_err()
            .code(),
        Code::ResourceExhausted
    );
    assert_eq!(get("overflow").await.unwrap_err().code(), Code::NotFound);
    GUEST.scope((), get("ok")).await?;
    write("other", guest::SNAPSHOT as usize).await?;
    assert_eq!(
        GUEST.scope((), get("ok")).await.unwrap_err().code(),
        Code::ResourceExhausted
    );
    get("ok").await?;
    Ok(())
}

#[test]
fn batch_validates_final_references_and_traverses_in_both_directions() {
    let mut body = tree();
    let written = body
        .apply(vec![
            put("parent", json!({"children":["child"]})),
            put("child", json!({})),
        ])
        .unwrap();
    for (from, to, direction, name) in [
        (0, 1, "relationship", "contains"),
        (1, 0, "inverse", "nodes.contains"),
    ] {
        let req = serde_json::from_value(
            json!({"storeId":"tree","record":written[from].key,(direction):name}),
        )
        .unwrap();
        assert_eq!(
            body.related(req).unwrap().records,
            vec![written[to].clone()]
        );
    }
    let stale = Mutation {
        action: Some(mutation::Action::Delete(DeleteRecord {
            key: written[1].key.clone(),
            expected_revision: "stale".into(),
        })),
    };
    assert_eq!(
        body.apply(vec![stale]).unwrap_err().code(),
        tonic::Code::Aborted
    );
    let delete = serde_json::from_value(
        json!({"delete":{"key":written[1].key,"expectedRevision":written[1].revision}}),
    )
    .unwrap();
    assert!(
        body.apply(vec![delete])
            .unwrap_err()
            .message()
            .contains("missing record")
    );
}

#[test]
fn rejects_bad_types_duplicate_references_and_shared_children() {
    for mutations in [
        vec![put("a", json!({"weight":"NaN"}))],
        vec![put("a", json!({"children":["a","a"]}))],
        vec![
            put("a", json!({"children":["a"]})),
            put("b", json!({"children":["a"]})),
        ],
    ] {
        assert!(tree().apply(mutations).is_err());
    }
}

#[test]
fn numeric_sort_and_paging_preserve_large_integers_and_break_ties_by_id() {
    let mut body = tree();
    body.apply(vec![
        put("a", json!({"weight":9007199254740993_u64})),
        put("c", json!({"weight":9007199254740992_u64})),
        put("b", json!({"weight":9007199254740992_u64})),
    ])
    .unwrap();
    let mut req = FindRecordsRequest {
        collection: "nodes".into(),
        sort_field: Some("weight".into()),
        limit: 1,
        ..Default::default()
    };
    for id in ["b", "c", "a"] {
        let result = body.find(req.clone()).unwrap();
        assert_eq!(result.records[0].key.as_ref().unwrap().id, id);
        req.cursor = result.next_cursor;
    }
    assert!(req.cursor.is_empty());
}

#[test]
fn descriptors_accept_example_and_reject_ambiguous_mutations() {
    let tools = tools();
    assert_eq!(tools.len(), 14);
    let schema = &tools.iter().find(|t| t["name"] == "move_object").unwrap()["inputSchema"];
    let validator = jsonschema::draft7::new(schema).unwrap();
    let mut args = json!({"key":{"storeId":"docs","key":"old"},"destination":"new"});
    assert!(!validator.is_valid(&args));
    args["expectedRevision"] = json!("5");
    assert!(validator.is_valid(&args));
    let request: MoveObjectRequest = serde_json::from_value(args.clone()).unwrap();
    assert_eq!(request.expected_revision, "5");
    args["destination"] = json!({"storeId":"other","key":"new"});
    assert!(!validator.is_valid(&args));
    let schema = &tools.iter().find(|t| t["name"] == "write_batch").unwrap()["inputSchema"];
    let validator = jsonschema::draft7::new(schema).unwrap();
    let mut args = json!({"storeId":"tree","mutations":[{"put":{"key":{"collection":"nodes","id":"node"},"fieldsJson":"{}"}}]});
    assert!(validator.is_valid(&args));
    args["mutations"][0]["delete"] =
        json!({"key":{"collection":"nodes","id":"node"},"expectedRevision":"1"});
    assert!(!validator.is_valid(&args));
}
