use super::*;
use base64::engine::general_purpose::STANDARD;
use std::sync::LazyLock;

fn object(properties: Value, required: &[&str]) -> Value {
    json!({"type":"object","properties":properties,"required":required,"additionalProperties":false})
}

fn descriptor(name: &str, description: &str, schema: Value) -> Value {
    json!({"name":name,"description":description,"inputSchema":schema})
}

fn descriptors() -> Vec<Value> {
    let text = json!({"type":"string"});
    let limit = json!({"type":"integer","minimum":0,"maximum":1000,"description":"Default 100"});
    let record = object(json!({"collection":text,"id":text}), &["collection", "id"]);
    let key = object(json!({"storeId":text,"key":text}), &["storeId", "key"]);
    let collection = object(
        json!({
            "name":text,"schemaJson":{"type":"string","description":"JSON Schema (draft 7), object root"},
            "indexedFields":{"type":"array","items":text}
        }),
        &["name", "schemaJson"],
    );
    let relationship = object(
        json!({
            "name":text,"fromCollection":text,"fromField":text,"toCollection":text,"inverse":{"type":["string","null"]},
            "cardinality":{"type":"integer","enum":[1,2,3,4],"description":"1 one-to-one; 2 many-to-one; 3 one-to-many; 4 many-to-many"}
        }),
        &[
            "name",
            "fromCollection",
            "fromField",
            "toCollection",
            "cardinality",
        ],
    );
    let relational = object(
        json!({
            "collections":{"type":"array","items":collection},"relationships":{"type":"array","items":relationship}
        }),
        &[],
    );
    let mut spec = object(
        json!({"name":text,"objects":object(json!({}),&[]),"relational":relational}),
        &["name"],
    );
    spec["oneOf"] = json!([{"required":["objects"]},{"required":["relational"]}]);
    let predicate = object(
        json!({
            "field":text,"comparison":{"type":"integer","enum":[1,2,3,4,5,6],"description":"1 =; 2 !=; 3 <; 4 <=; 5 >; 6 >="},"valueJson":text
        }),
        &["field", "comparison", "valueJson"],
    );
    let mut related = object(
        json!({
            "storeId":text,"record":record,"relationship":text,"inverse":text,"cursor":text,"limit":limit
        }),
        &["storeId", "record"],
    );
    related["oneOf"] = json!([{"required":["relationship"]},{"required":["inverse"]}]);
    let put = object(
        json!({"key":record,"fieldsJson":text,"expectedRevision":text}),
        &["key", "fieldsJson"],
    );
    let delete = object(
        json!({"key":record,"expectedRevision":text}),
        &["key", "expectedRevision"],
    );
    let mutation = json!({"oneOf":[object(json!({"put":put}),&["put"]),object(json!({"delete":delete}),&["delete"])]});
    vec![
        descriptor(
            "list_stores",
            "List store specifications and revisions.",
            object(json!({"cursor":text,"limit":limit}), &[]),
        ),
        descriptor(
            "get_store",
            "Read a store specification.",
            object(json!({"id":text}), &["id"]),
        ),
        descriptor(
            "create_store",
            "Create a relational or object store.",
            object(json!({"spec":spec}), &["spec"]),
        ),
        descriptor(
            "update_store",
            "Replace a store specification compatible with existing data.",
            object(
                json!({"id":text,"expectedRevision":text,"spec":spec}),
                &["id", "expectedRevision", "spec"],
            ),
        ),
        descriptor(
            "delete_store",
            "Remove an empty store.",
            object(
                json!({"id":text,"expectedRevision":text}),
                &["id", "expectedRevision"],
            ),
        ),
        descriptor(
            "get_record",
            "Read fields and revision by record key.",
            object(json!({"storeId":text,"key":record}), &["storeId", "key"]),
        ),
        descriptor(
            "find_records",
            "Find records matching all predicates, with optional sorting.",
            object(
                json!({
                    "storeId":text,"collection":text,"filters":{"type":"array","items":predicate},"sortField":text,
                    "descending":{"type":"boolean"},"cursor":text,"limit":limit
                }),
                &["storeId", "collection"],
            ),
        ),
        descriptor(
            "list_related_records",
            "Follow a relationship or its inverse from a record.",
            related,
        ),
        descriptor(
            "write_batch",
            "Atomically create, replace or delete records. Omit expectedRevision only for creates.",
            object(
                json!({
                    "storeId":text,"mutations":{"type":"array","minItems":1,"items":mutation}
                }),
                &["storeId", "mutations"],
            ),
        ),
        descriptor(
            "list_objects",
            "List object metadata by path prefix.",
            object(
                json!({"storeId":text,"prefix":text,"limit":limit,"cursor":text}),
                &["storeId"],
            ),
        ),
        descriptor(
            "read_object",
            "Read object metadata and base64 data, optionally checking the revision.",
            object(json!({"key":key,"revision":text}), &["key"]),
        ),
        descriptor(
            "put_object",
            "Write base64 data. Omit expectedRevision only for creates.",
            object(
                json!({
                    "key":key,"contentType":text,"data":{"type":"string","contentEncoding":"base64"},"expectedRevision":text
                }),
                &["key", "data"],
            ),
        ),
        descriptor(
            "move_object",
            "Atomically rename an object at the specified revision. Destination is an unused full key in the same store.",
            object(
                json!({"key":key,"destination":text,"expectedRevision":text}),
                &["key", "destination", "expectedRevision"],
            ),
        ),
        descriptor(
            "delete_object",
            "Remove an object at the specified revision.",
            object(
                json!({"key":key,"expectedRevision":text}),
                &["key", "expectedRevision"],
            ),
        ),
    ]
}

static TOOLS: LazyLock<Vec<(Value, jsonschema::Validator)>> = LazyLock::new(|| {
    descriptors()
        .into_iter()
        .map(|tool| {
            let validator =
                jsonschema::draft7::new(&tool["inputSchema"]).expect("valid store tool schema");
            (tool, validator)
        })
        .collect()
});

pub fn tools() -> Vec<Value> {
    TOOLS.iter().map(|(tool, _)| tool.clone()).collect()
}

fn info(object: ObjectInfo) -> Result<Value> {
    let mut value = serde_json::to_value(&object).map_err(internal)?;
    value["updatedAt"] = json!(object.updated_at.map(|t| t.to_string()));
    Ok(value)
}

pub async fn call(storage: &Storage, name: &str, mut args: Value) -> Result<Value> {
    let (_, validator) = TOOLS
        .iter()
        .find(|(tool, _)| tool["name"] == name)
        .ok_or_else(|| Status::not_found("Unknown store tool"))?;
    validator.validate(&args).map_err(invalid)?;
    let service = Service(storage.clone());
    macro_rules! invoke {
        ($method:ident) => {
            service
                .$method(Request::new(serde_json::from_value(args).map_err(invalid)?))
                .await?
                .into_inner()
        };
    }
    let response = match name {
        "list_stores" => json!(invoke!(list_stores)),
        "get_store" => json!(invoke!(get_store)),
        "create_store" => json!(invoke!(create_store)),
        "update_store" => json!(invoke!(update_store)),
        "delete_store" => json!(invoke!(delete_store)),
        "get_record" => json!(invoke!(get_record)),
        "find_records" => json!(invoke!(find_records)),
        "list_related_records" => json!(invoke!(list_related_records)),
        "write_batch" => json!(invoke!(write_batch)),
        "list_objects" => {
            let result = invoke!(list_objects);
            json!({"objects":result.objects.into_iter().map(info).collect::<Result<Vec<_>>>()?,"nextCursor":result.next_cursor})
        }
        "read_object" => {
            let result = invoke!(read_object);
            json!({"object":info(required(result.object)?)?,"data":STANDARD.encode(result.data)})
        }
        "put_object" => {
            let data = STANDARD
                .decode(required(args["data"].as_str())?)
                .map_err(invalid)?;
            args.as_object_mut().unwrap().remove("data");
            let mut input: PutObjectRequest = serde_json::from_value(args).map_err(invalid)?;
            input.data = data;
            let result = service.put_object(Request::new(input)).await?.into_inner();
            json!({"object":info(required(result.object)?)?})
        }
        "move_object" => json!({"object":info(required(invoke!(move_object).object)?)?}),
        "delete_object" => json!(invoke!(delete_object)),
        _ => return Err(Status::not_found("Unknown store tool")),
    };
    Ok(response)
}
