use super::*;

#[test]
fn filters_preserve_types_and_combine_transitions() {
    let event = json!({
        "storeId":"9f77224d-b25d-436d-b66a-0487d3eb090d",
        "name":"record.updated","collection":"todos",
        "before":{"done":false,"due":null,"priority":1},
        "after":{"done":true,"priority":1.0,"tags":["home"],"title":"Buy tea"}
    });
    let args = json!({
        "storeId":event["storeId"],"collection":"todos",
        "where":{"all":[
            {"field":"done","op":"changedFrom","value":false},
            {"field":"done","op":"changedTo","value":true},
            {"field":"due","op":"missing"},
            {"field":"due","op":"changedFrom","value":null},
            {"not":{"field":"priority","op":"changed"}},
            {"field":"priority","op":"in","value":[0,1]},
            {"field":"priority","op":"gt","value":0},
            {"field":"tags","op":"contains","value":"home"},
            {"any":[{"field":"title","op":"contains","value":"tea"},{"field":"due","op":"exists"}]}
        ]}
    });
    validate("record.updated", &args).unwrap();
    assert!(matches(&event, "record.updated", &args));
    assert!(!matches(&event, "record.created", &args));
    for (k, v) in [
        ("collection", "tasks"),
        ("storeId", "a7c8fe96-3145-4387-a08a-f65950ec1bdb"),
    ] {
        let mut other = event.clone();
        other[k] = json!(v);
        assert!(!matches(&other, "record.updated", &args));
    }
    for expr in [
        json!({"field":"priority","op":"eq","value":"1"}),
        json!({"field":"priority","op":"lte","value":"9"}),
        json!({"field":"done","op":"changedTo","value":"true"}),
        json!({"field":"due","op":"eq","value":null}),
    ] {
        assert!(!matches(&event, "record.updated", &json!({"where":expr})));
    }
}

#[test]
fn object_delete_matches_original_metadata() {
    let args =
        json!({"key":"a/b","where":{"field":"size","op":"gte","value":9007199254740993_u64}});
    validate("object.deleted", &args).unwrap();
    let mut event = json!({"key":"a/b","name":"object.deleted","before":{"size":9007199254740992_u64},"after":null});
    assert!(!matches(&event, "object.deleted", &args));
    event["before"]["size"] = json!(9007199254740993_u64);
    assert!(matches(&event, "object.deleted", &args));
}

#[test]
fn rejects_ambiguous_filters_and_misspelled_scopes() {
    for args in [
        json!({"store":"s"}),
        json!({"key":"x"}),
        json!({"where":{"all":[]}}),
        json!({"where":{"field":"x","op":"changed","value":null}}),
        json!({"where":{"field":"x","op":"in","value":1}}),
        json!({"where":{"field":"x","op":"eq"}}),
        json!({"where":{"field":"x","op":"bad","value":1}}),
    ] {
        assert!(validate("record.updated", &args).is_err());
    }
}

#[test]
fn replay_distinguishes_live_null_resume_and_expiry() {
    assert_eq!(resume(None, 3, 9).unwrap(), (9, false));
    assert_eq!(resume(Some(&Value::Null), 0, 9).unwrap(), (0, false));
    assert_eq!(resume(Some(&Value::Null), 3, 9).unwrap(), (3, true));
    assert_eq!(resume(Some(&json!(cursor(5))), 3, 9).unwrap(), (5, false));
    assert_eq!(resume(Some(&json!(cursor(3))), 3, 9).unwrap(), (3, false));
    assert_eq!(resume(Some(&json!(cursor(2))), 9, 9).unwrap(), (9, true));
    for invalid in [json!("!"), json!(1), json!(cursor(10)), json!(cursor(-1))] {
        assert!(resume(Some(&invalid), 3, 9).is_err());
    }
}
