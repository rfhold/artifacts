use super::*;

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
    let mut body = Body::default();
    body.set_spec(spec).unwrap();
    assert_eq!(
        body.schema["relationships"][0]["cardinality"],
        "one-to-many"
    );
    body
}

fn put(id: &str, fields: Value) -> Mutation {
    serde_json::from_value(
        json!({"put":{"key":{"collection":"nodes","id":id},"fieldsJson":fields.to_string()}}),
    )
    .unwrap()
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
    assert_eq!(tools.len(), 13);
    let schema = &tools.iter().find(|t| t["name"] == "write_batch").unwrap()["inputSchema"];
    let validator = jsonschema::draft7::new(schema).unwrap();
    let mut args = json!({"storeId":"tree","mutations":[{"put":{"key":{"collection":"nodes","id":"node"},"fieldsJson":"{}"}}]});
    assert!(validator.is_valid(&args));
    args["mutations"][0]["delete"] =
        json!({"key":{"collection":"nodes","id":"node"},"expectedRevision":"1"});
    assert!(!validator.is_valid(&args));
}
