use crate::{
    Storage, catalog, internal, launch, oauth, remote, rpc::bridge_service_server::BridgeService,
    rpc::*,
};
use futures::{StreamExt, stream::BoxStream};
use rmcp::model::{SKILLS_EXTENSION_ID, skill_name_from_uri};
use serde_json::{Value, json};
use tonic::{Request, Response, Status};

#[derive(Clone)]
pub struct Service(pub Storage, pub oauth::Service);
pub type Messages = BoxStream<'static, Result<(String, String), Status>>;
type Feed<T> = BoxStream<'static, Result<T, Status>>;

fn invalid() -> Status {
    Status::invalid_argument("Invalid MCP parameters")
}
fn denied() -> Status {
    Status::permission_denied("BINDING_DENIED")
}
fn parse(s: &str) -> Result<Value, Status> {
    if s.is_empty() {
        return Ok(json!({}));
    }
    let v: Value = serde_json::from_str(s).map_err(|_| invalid())?;
    if !v.is_object() {
        return Err(invalid());
    }
    Ok(v)
}

fn operation(method: &str) -> Result<BridgeOperation, Status> {
    use BridgeOperation::*;
    Ok(match method {
        "server/discover" => Discover,
        "tools/list" => ListTools,
        "tools/call" => CallTool,
        "resources/list" => ListResources,
        "resources/templates/list" => ListResourceTemplates,
        "resources/read" => ReadResource,
        "subscriptions/listen" => Listen,
        "events/list" => ListEvents,
        "events/stream" => StreamEvents,
        "prompts/list" => ListPrompts,
        "prompts/get" => GetPrompt,
        "skills/list" => ListSkills,
        "skills/get" => GetSkill,
        "completion/complete" => Complete,
        "ping" => Ping,
        _ => return Err(Status::unimplemented("CAPABILITY_UNAVAILABLE")),
    })
}

fn allowed(b: &Binding, uri: &str) -> bool {
    if let Some(path) = uri.strip_prefix("skill://")
        && path.split('/').any(|segment| {
            segment.is_empty()
                || matches!(segment, "." | "..")
                || segment.contains(['%', '?', '#', '\\'])
        })
    {
        return false;
    }
    b.resource_prefixes.is_empty()
        || b.resource_prefixes
            .iter()
            .any(|prefix| match prefix.strip_prefix('=') {
                Some(exact) if !b.constraints.is_empty() => uri == exact,
                _ => uri.starts_with(prefix),
            })
}

fn readable_skill(b: &Binding) -> bool {
    // Remote resources were already readable under the original URI grant.
    b.operations
        .contains(&(BridgeOperation::ReadResource as i32))
        && (b.operations.contains(&(BridgeOperation::GetSkill as i32))
            || (b.connection_id != "artifacts" && !crate::endpoints::local(&b.connection_id)))
}

fn filter_skill(b: &Binding, skill: &mut Value) -> bool {
    let Some(uri) = skill["uri"].as_str() else {
        return false;
    };
    if skill_name_from_uri(uri).is_none() || !allowed(b, uri) {
        return false;
    }
    if let Some(files) = skill.get_mut("resources").and_then(Value::as_array_mut) {
        files.retain(|file| file["uri"].as_str().is_some_and(|uri| allowed(b, uri)));
    }
    true
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Constraint {
    method: String,
    name: String,
    arguments: Value,
    #[serde(default)]
    numbers: std::collections::BTreeMap<String, [serde_json::Number; 2]>,
    #[serde(default)]
    strings: std::collections::BTreeMap<String, [usize; 2]>,
}

fn decimal(n: &serde_json::Number) -> Option<bigdecimal::BigDecimal> {
    let text = n.as_str();
    if text.len() > 4096 {
        return None;
    }
    let value = text.parse::<bigdecimal::BigDecimal>().ok()?;
    (value.fractional_digit_count().unsigned_abs() <= 8192
        && n.as_f64()?.abs() < 9_007_199_254_740_992.0)
        .then_some(value)
}

pub(crate) fn valid_constraints(b: &Binding) -> bool {
    b.constraints.len() <= 512
        && b.constraints.iter().all(|s| {
            s.len() <= 4096
                && serde_json::from_str::<Constraint>(s).is_ok_and(|c| {
                    matches!(c.method.as_str(), "tools/call" | "events/stream")
                        && !c.name.is_empty()
                        && c.arguments.is_object()
                        && c.strings.iter().all(|(key, [min, max])| {
                            min <= max
                                && *max <= 4096
                                && crate::graph::alias(key)
                                && c.arguments.get(key).is_none()
                                && !c.numbers.contains_key(&format!("/{key}"))
                        })
                        && c.numbers.iter().all(|(key, [min, max])| {
                            decimal(min)
                                .zip(decimal(max))
                                .is_some_and(|(min, max)| min <= max)
                                && key.starts_with('/')
                                && key.split('/').skip(1).all(crate::graph::alias)
                                && c.arguments.pointer(key).is_none()
                                && c.arguments
                                    .pointer(key.rsplit_once('/').unwrap().0)
                                    .is_some_and(Value::is_object)
                        })
                })
        })
}

fn matches_constraint(c: &Constraint, method: &str, p: &Value) -> bool {
    if c.method != method || p["name"] != c.name {
        return false;
    }
    let Some(args) = p.get("arguments") else {
        return c.strings.is_empty() && c.arguments == json!({});
    };
    if c.numbers.is_empty() && c.strings.is_empty() {
        return args == &c.arguments;
    }
    let mut expected = c.arguments.clone();
    for (key, [min, max]) in &c.strings {
        let Some(text) = args.get(key).and_then(Value::as_str) else {
            return false;
        };
        if !(*min..=*max).contains(&text.len()) {
            return false;
        }
        expected[key] = Value::String(text.into());
    }
    for (path, [min, max]) in &c.numbers {
        if let Some(v) = args.pointer(path) {
            let Some((low, high)) = decimal(min).zip(decimal(max)) else {
                return false;
            };
            if !v
                .as_number()
                .and_then(decimal)
                .is_some_and(|n| (low..=high).contains(&n))
            {
                return false;
            }
            let Some((parent, key)) = path.rsplit_once('/') else {
                return false;
            };
            let Some(obj) = expected.pointer_mut(parent).and_then(Value::as_object_mut) else {
                return false;
            };
            obj.insert(key.into(), v.clone());
        }
    }
    args == &expected
}

fn visible(b: &Binding, name: &str) -> bool {
    (b.tools.is_empty() || b.tools.iter().any(|n| n == name)) && listed(b, "tools/call", name)
}

fn listed(b: &Binding, method: &str, name: &str) -> bool {
    b.constraints.is_empty()
        || b.constraints.iter().any(|s| {
            serde_json::from_str::<Constraint>(s)
                .is_ok_and(|c| c.method == method && c.name == name)
        })
}

fn store_access(b: &Binding, p: &Value) -> Result<(), Status> {
    let a = &p["arguments"];
    let name = p["name"].as_str().ok_or_else(invalid)?;
    let id = match name {
        "find_records" | "get_record" | "write_batch" | "list_related_records" | "list_objects" => {
            &a["storeId"]
        }
        "read_object" | "put_object" | "move_object" | "delete_object" => &a["key"]["storeId"],
        "get_store" | "update_store" | "delete_store" => &a["id"],
        "create_store" => return Err(denied()),
        _ => return Ok(()),
    };
    let id = id.as_str().ok_or_else(denied)?;
    if name == "read_object" {
        let key = a["key"]["key"].as_str().ok_or_else(denied)?;
        if key.split('/').any(|s| matches!(s.trim(), "" | "." | "..")) {
            return Err(denied());
        }
        return allowed(b, &catalog::object_uri(id, key))
            .then_some(())
            .ok_or_else(denied);
    }
    if name == "list_objects" {
        let prefix = match a.get("prefix") {
            Some(value) => value.as_str().ok_or_else(denied)?,
            None => "",
        };
        if prefix
            .rsplit('/')
            .skip(1)
            .any(|s| matches!(s.trim(), "" | "." | ".."))
        {
            return Err(denied());
        }
        let uri = catalog::object_uri(id, prefix);
        return b
            .resource_prefixes
            .iter()
            .any(|grant| !grant.starts_with('=') && uri.starts_with(grant))
            .then_some(())
            .ok_or_else(denied);
    }
    let root = format!("artifacts://stores/{id}/");
    if allowed(b, &root) {
        return Ok(());
    }
    let accepts = |v: &Value| {
        v.as_str()
            .is_some_and(|c| allowed(b, &format!("{root}collections/{c}/")))
    };
    let granted = match name {
        "move_object" => [&a["key"]["key"], &a["destination"]].iter().all(|key| {
            key.as_str()
                .is_some_and(|key| allowed(b, &catalog::object_uri(id, key)))
        }),
        "find_records" => accepts(&a["collection"]),
        "get_record" => accepts(&a["key"]["collection"]),
        "write_batch" => a["mutations"].as_array().is_some_and(|rows| {
            rows.iter().all(|m| {
                let Some(op) = m.get("put").or_else(|| m.get("delete")) else {
                    return false;
                };
                accepts(&op["key"]["collection"])
            })
        }),
        _ => false,
    };
    if granted { Ok(()) } else { Err(denied()) }
}

pub fn authorize(b: &Binding, method: &str, p: &Value) -> Result<(), Status> {
    if !b.operations.contains(&(operation(method)? as i32)) {
        return Err(denied());
    }
    if !b.constraints.is_empty()
        && matches!(method, "tools/call" | "events/stream")
        && !b.constraints.iter().any(|s| {
            serde_json::from_str::<Constraint>(s).is_ok_and(|c| matches_constraint(&c, method, p))
        })
    {
        return Err(denied());
    }
    match method {
        "events/stream" if b.connection_id == "artifacts" && !b.resource_prefixes.is_empty() => {
            let args = &p["arguments"];
            let id = args["storeId"].as_str().ok_or_else(denied)?;
            let mut uri = format!("artifacts://stores/{id}/");
            if let Some(collection) = args["collection"].as_str() {
                uri.push_str(&format!("collections/{collection}/"))
            }
            if !allowed(b, &uri) {
                return Err(denied());
            }
            Ok(())
        }
        "tools/call" if !visible(b, p["name"].as_str().ok_or_else(invalid)?) => Err(denied()),
        "tools/call" if b.connection_id == "artifacts" && !b.resource_prefixes.is_empty() => {
            store_access(b, p)
        }
        "resources/read" | "skills/get" => {
            let uri = p["uri"].as_str().ok_or_else(invalid)?;
            if !allowed(b, uri)
                || (method == "resources/read" && uri.starts_with("skill://") && !readable_skill(b))
            {
                return Err(denied());
            }
            if method == "skills/get" && skill_name_from_uri(uri).is_none() {
                return Err(invalid());
            }
            Ok(())
        }
        "completion/complete"
            if p["ref"]["type"] == "ref/resource"
                && !allowed(b, p["ref"]["uri"].as_str().ok_or_else(invalid)?) =>
        {
            Err(denied())
        }
        "subscriptions/listen" => {
            let n = p["notifications"].as_object().ok_or_else(invalid)?;
            if let Some(uris) = n.get("resourceSubscriptions") {
                for uri in uris.as_array().ok_or_else(invalid)? {
                    if !allowed(b, uri.as_str().ok_or_else(invalid)?) {
                        return Err(denied());
                    }
                }
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

fn filter(b: &Binding, method: &str, v: &mut Value) -> Result<(), Status> {
    match method {
        "skills/list" => {
            let skills = v
                .get_mut("skills")
                .and_then(Value::as_array_mut)
                .ok_or_else(invalid)?;
            skills.retain_mut(|skill| filter_skill(b, skill));
        }
        "skills/get" => {
            if !filter_skill(b, v.get_mut("skill").ok_or_else(invalid)?) {
                return Err(denied());
            }
        }
        "events/list" => {
            if let Some(events) = v["events"].as_array_mut() {
                events.retain(|e| {
                    e["name"]
                        .as_str()
                        .is_some_and(|name| listed(b, "events/stream", name))
                });
            }
        }
        "tools/list" => {
            if let Some(a) = v["tools"].as_array_mut() {
                a.retain(|i| i["name"].as_str().is_some_and(|n| visible(b, n)))
            }
        }
        "resources/list" | "resources/templates/list" => {
            let (key, field) = if method == "resources/list" {
                ("resources", "uri")
            } else {
                ("resourceTemplates", "uriTemplate")
            };
            if let Some(a) = v[key].as_array_mut() {
                a.retain(|i| i[field].as_str().is_some_and(|u| allowed(b, u)))
            }
        }
        "server/discover" => {
            v["effectivePermissions"] =
                json!({"operations": b.operations, "skillResources": readable_skill(b)});
            if let Some(caps) = v["capabilities"].as_object_mut() {
                for (key, ops) in [
                    ("tools", &[2, 3][..]),
                    ("resources", &[4, 5, 6]),
                    ("events", &[8, 9]),
                    ("prompts", &[10, 11]),
                    ("completions", &[12]),
                    ("subscriptions", &[7]),
                    ("skills", &[14, 15]),
                ] {
                    if !ops.iter().any(|n| b.operations.contains(n)) {
                        caps.remove(key);
                        if key == "skills"
                            && let Some(extensions) =
                                caps.get_mut("extensions").and_then(Value::as_object_mut)
                        {
                            extensions.remove(SKILLS_EXTENSION_ID);
                        }
                    }
                }
            }
        }
        _ => (),
    }
    Ok(())
}

impl Service {
    async fn route(
        &self,
        target: Option<Target>,
        method: &str,
        p: &Value,
        streaming: bool,
    ) -> Result<(String, Option<Binding>, Option<LaunchBinding>), Status> {
        operation(method)?;
        if streaming != matches!(method, "subscriptions/listen" | "events/stream") {
            return Err(invalid());
        }
        match target.and_then(|t| t.route).ok_or_else(invalid)? {
            target::Route::ConnectionId(id) => Ok((id, None, None)),
            target::Route::Binding(key) => {
                let b = launch::resolve(&self.0.db, &key, method, p).await?;
                authorize(&b, method, p)?;
                Ok((b.connection_id.clone(), Some(b), Some(key)))
            }
        }
    }
    pub async fn invoke(
        &self,
        target: Option<Target>,
        method: &str,
        p: Value,
    ) -> Result<Value, Status> {
        let (id, b, key) = self.route(target, method, &p, false).await?;
        let lease = launch::Lease(&self.0.db, key.as_ref());
        let stores = id == "artifacts" && method == "tools/call" && p["name"] == "list_stores";
        let mut result = lease
            .run(async {
                if crate::endpoints::local(&id) {
                    crate::endpoints::internal_call(
                        self,
                        &id,
                        key.as_ref().ok_or_else(denied)?,
                        method,
                        p,
                    )
                    .await
                } else if id == "artifacts" {
                    catalog::call(&self.0, method, p).await
                } else {
                    remote::call(&self.1, &id, method, p, lease).await
                }
            })
            .await?;
        if let Some(binding) = b {
            if stores
                && !binding.resource_prefixes.is_empty()
                && let Some(rows) = result["structuredContent"]["stores"].as_array_mut()
            {
                rows.retain(|row| {
                    row["id"]
                        .as_str()
                        .is_some_and(|id| allowed(&binding, &format!("artifacts://stores/{id}/")))
                });
                result["content"] =
                    json!([{"type":"text","text":result["structuredContent"].to_string()}]);
            }
            filter(&binding, method, &mut result)?;
        }
        Ok(result)
    }
    pub async fn watch_mcp(
        &self,
        target: Option<Target>,
        method: &str,
        p: Value,
    ) -> Result<Messages, Status> {
        let (id, b, key) = self.route(target, method, &p, true).await?;
        let mut messages = if crate::endpoints::local(&id) {
            if method != "events/stream" {
                return Err(invalid());
            }
            crate::endpoints::internal_events(self, &id, key.as_ref().ok_or_else(denied)?, p)
                .await?
        } else if id == "artifacts" {
            if method == "events/stream" {
                crate::events::stream(&self.0, p).await?
            } else {
                listen(&self.0, p).await?
            }
        } else {
            let lease = launch::Lease(&self.0.db, key.as_ref());
            lease
                .run(remote::stream(&self.1, &id, method, p, lease))
                .await?
        };
        let Some(key) = key else { return Ok(messages) };
        let db = self.0.db.clone();
        Ok(Box::pin(async_stream::try_stream! {
            let mut tick=tokio::time::interval(std::time::Duration::from_secs(2));
            loop{
                let next=tokio::select!{
                    _=tick.tick()=>{None},
                    item=messages.next()=>Some(item),
                };
                match next {
                    None=>{launch::Lease(&db,Some(&key)).check().await?;}
                    Some(None)=>break,
                    Some(Some(item))=>{
                        launch::Lease(&db,Some(&key)).check().await?;
                        let (name,data)=item?;
                        if name=="notifications/resources/updated" &&
                           !parse(&data)?["uri"].as_str().is_some_and(|uri|b.as_ref().is_some_and(|b|allowed(b,uri))){continue}
                        yield (name,data)
                    }
                }
            }
        }))
    }
}

pub async fn changes(
    db: &sqlx::PgPool,
) -> Result<tokio::sync::broadcast::Sender<String>, sqlx::Error> {
    let mut listener = sqlx::postgres::PgListener::connect_with(db).await?;
    listener.listen("artifact_resources").await?;
    let (tx, _) = tokio::sync::broadcast::channel(1024);
    let send = tx.clone();
    tokio::spawn(async move {
        loop {
            match listener.recv().await {
                Ok(n) => {
                    let _ = send.send(format!("artifacts://{}", n.payload()));
                }
                Err(e) => {
                    eprintln!("resource notifications: {e}");
                    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
                }
            }
        }
    });
    Ok(tx)
}

pub async fn listen(storage: &Storage, p: Value) -> Result<Messages, Status> {
    let n = &p["notifications"];
    let changes = n["resourcesListChanged"] == true;
    let uris: Vec<String> = n
        .get("resourceSubscriptions")
        .map(|v| serde_json::from_value(v.clone()))
        .transpose()
        .map_err(|_| invalid())?
        .unwrap_or_default();
    let ack =
        json!({"notifications":{"resourcesListChanged":changes,"resourceSubscriptions":uris}});
    let mut listener = storage.changes.subscribe();
    let storage = storage.clone();
    let actor = crate::access::actor();
    Ok(Box::pin(async_stream::try_stream! {
        yield ("notifications/subscriptions/acknowledged".into(),ack.to_string());
        loop{
            let path=listener.recv().await.map_err(internal)?;
            if crate::access::as_actor(actor.clone(),catalog::call(&storage,"resources/read",json!({"uri":path}))).await.is_err(){continue}
            if changes {yield ("notifications/resources/list_changed".into(),"{}".into());}
            for uri in &uris{
                if path==*uri || path.strip_prefix(uri).is_some_and(|s|s.starts_with('/')) || uri.strip_prefix(&path).is_some_and(|s|s.starts_with('/')){
                    yield ("notifications/resources/updated".into(),json!({"uri":uri}).to_string());
                }
            }
        }
    }))
}

fn page(cursor: String) -> Value {
    if cursor.is_empty() {
        json!({})
    } else {
        json!({"cursor":cursor})
    }
}

#[test]
fn required_string_grants_keep_target_and_byte_limits() {
    let mut b = Binding {
        operations: vec![3],
        constraints: vec![json!({"method":"tools/call","name":"add","arguments":{"id":"a"},"strings":{"title":[1,3]}}).to_string()],
        ..Default::default()
    };
    assert!(valid_constraints(&b));
    let call = |args: Value| json!({"name":"add","arguments":args});
    assert!(authorize(&b, "tools/call", &call(json!({"id":"a","title":"é"}))).is_ok());
    for args in [
        json!({"id":"b","title":"a"}),
        json!({"id":"a"}),
        json!({"id":"a","title":1}),
        json!({"id":"a","title":"éé"}),
        json!({"id":"a","title":"a","extra":true}),
    ] {
        assert!(authorize(&b, "tools/call", &call(args)).is_err());
    }
    b.constraints[0] = b.constraints[0].replace("title", "id");
    assert!(!valid_constraints(&b));
}

#[test]
fn exact_grants_reject_other_actions_targets_and_extra_arguments() {
    let args = json!({"action":"light.turn_on","input":{"entity_id":"light.kitchen"}});
    let b=Binding{operations:vec![3,6,9],constraints:vec![json!({"method":"tools/call","name":"execute","arguments":args,"numbers":{"/input/brightness_pct":[0,100]}}).to_string()],resource_prefixes:vec!["=smarthome://entities".into()],..Default::default()};
    assert!(valid_constraints(&b));
    let mut p = json!({"name":"execute","arguments":args});
    p["arguments"]["input"]["brightness_pct"] =
        serde_json::from_str("100.00000000000000001").unwrap();
    assert!(authorize(&b, "tools/call", &p).is_err());
    let mut unsafe_range = b.clone();
    unsafe_range.constraints[0] =
        unsafe_range.constraints[0].replace("[0,100]", "[0,9007199254740993]");
    assert!(!valid_constraints(&unsafe_range));
    p["arguments"]["input"]["brightness_pct"] = json!(101);
    assert!(authorize(&b, "tools/call", &p).is_err());
    p["arguments"]["input"]["brightness_pct"] = json!(25);
    assert!(authorize(&b, "tools/call", &p).is_ok());
    assert!(authorize(&b, "events/stream", &p).is_err());
    for (ptr, value) in [
        ("/arguments/action", "lock.unlock"),
        ("/arguments/input/entity_id", "light.bedroom"),
        ("/name", "query"),
    ] {
        let mut q = p.clone();
        *q.pointer_mut(ptr).unwrap() = json!(value);
        assert!(authorize(&b, "tools/call", &q).is_err());
    }
    p["arguments"]["input"]["targets"] = json!(["light.bedroom"]);
    assert!(authorize(&b, "tools/call", &p).is_err());
    assert!(!allowed(&b, "smarthome://entities/other"));
    let mut legacy = b;
    legacy.constraints.clear();
    assert!(!allowed(&legacy, "smarthome://entities"));
}

#[test]
fn skill_and_prompt_operations_require_explicit_per_alias_grants() {
    let mut version = json!({"bindings":[
        {"alias":"legacy","connectionId":"artifacts","operations":(1..=13).collect::<Vec<_>>()},
        {"alias":"list","connectionId":"self","operations":[1,10,14]},
        {"alias":"get","connectionId":"self","operations":[1,6,11,15],"resourcePrefixes":["skill://tasks/"]}
    ]});
    let bindings = launch::bindings(&version).unwrap();
    let [legacy, list, get] = bindings.as_slice() else {
        panic!()
    };
    let skill = json!({"uri":"skill://tasks/SKILL.md"});
    let prompt = json!({"name":"plan","arguments":{"day":"today"}});
    for (method, params) in [
        ("skills/list", &json!({})),
        ("skills/get", &skill),
        ("resources/read", &skill),
    ] {
        assert_eq!(
            authorize(legacy, method, params).unwrap_err().code(),
            tonic::Code::PermissionDenied
        );
    }
    for (method, params) in [("prompts/list", json!({})), ("skills/list", json!({}))] {
        assert!(authorize(list, method, &params).is_ok());
        assert!(authorize(get, method, &params).is_err());
    }
    for (method, params) in [
        ("prompts/get", &prompt),
        ("skills/get", &skill),
        ("resources/read", &skill),
    ] {
        assert!(authorize(get, method, params).is_ok());
        assert!(authorize(list, method, params).is_err());
    }
    assert!(
        authorize(
            get,
            "resources/read",
            &json!({"uri":"skill://tasks/references/day.md"})
        )
        .is_ok()
    );
    for uri in [
        "skill://other/SKILL.md",
        "skill://tasks/../other/SKILL.md",
        "skill://tasks/%2e%2e/other/SKILL.md",
        "skill://tasks/SKILL.md?raw",
    ] {
        for method in ["skills/get", "resources/read"] {
            assert!(authorize(get, method, &json!({"uri":uri})).is_err());
        }
    }
    for op in [0, 16, -1] {
        version["bindings"][0]["operations"] = json!([op]);
        assert!(launch::bindings(&version).is_err());
    }
}

#[test]
fn discovery_and_skill_manifests_hide_ungranted_metadata() {
    let mut binding = Binding {
        operations: vec![1, 10],
        resource_prefixes: vec!["=skill://tasks/SKILL.md".into()],
        constraints: vec![
            json!({"method":"tools/call","name":"lookup","arguments":{}}).to_string(),
        ],
        ..Default::default()
    };
    let info = json!({"capabilities":{"skills":{},"prompts":{},"extensions":{(SKILLS_EXTENSION_ID):{},"other":{}}},
        "effectivePermissions":{"operations":[15]}});
    let mut hidden = info.clone();
    filter(&binding, "server/discover", &mut hidden).unwrap();
    assert_eq!(
        hidden["capabilities"],
        json!({"prompts":{},"extensions":{"other":{}}})
    );
    assert_eq!(hidden["effectivePermissions"]["operations"], json!([1, 10]));
    binding.operations = vec![1, 14, 15];
    let mut visible = info;
    filter(&binding, "server/discover", &mut visible).unwrap();
    assert!(visible["capabilities"]["prompts"].is_null());
    assert!(visible["capabilities"]["extensions"][SKILLS_EXTENSION_ID].is_object());
    assert_eq!(visible["effectivePermissions"]["skillResources"], false);
    let root = json!({"uri":"skill://tasks/SKILL.md"});
    assert!(authorize(&binding, "skills/get", &root).is_ok());
    assert!(authorize(&binding, "resources/read", &root).is_err());
    let skill =
        json!({"uri":root["uri"],"resources":[root,{"uri":"skill://tasks/references/private.md"}]});
    let other = json!({"uri":"skill://other/SKILL.md"});
    let mut page = json!({"skills":[skill,other],"nextCursor":"opaque"});
    filter(&binding, "skills/list", &mut page).unwrap();
    assert_eq!(
        page,
        json!({"skills":[{"uri":root["uri"],"resources":[root]}],"nextCursor":"opaque"})
    );
    let mut get = json!({"skill":skill});
    filter(&binding, "skills/get", &mut get).unwrap();
    assert_eq!(page["skills"][0], get["skill"]);
    assert!(filter(&binding, "skills/get", &mut json!({"skill":other})).is_err());
}

#[test]
fn object_reads_and_listings_require_covered_canonical_paths() {
    let mut b = Binding {
        connection_id: "artifacts".into(),
        operations: vec![BridgeOperation::CallTool as i32],
        resource_prefixes: vec!["artifacts://stores/one/objects/my%20docs/".into()],
        ..Default::default()
    };
    let can = |b: &Binding, name: &str, args: &Value| {
        authorize(b, "tools/call", &json!({"name":name,"arguments":args})).is_ok()
    };
    for (id, key, allowed) in [
        ("one", "my docs/chapter #1?.txt", true),
        ("one", "my docs/sub/a", true),
        ("one", "my%20docs/sub/a", false),
        ("one", "my docs/../private", false),
        ("one", "my docs-other/file", false),
        ("two", "my docs/sub/a", false),
    ] {
        let args = json!({"key":{"storeId":id,"key":key}});
        assert_eq!(can(&b, "read_object", &args), allowed);
        assert!(!can(&b, "put_object", &args));
        assert!(!can(&b, "delete_object", &args));
        assert_eq!(
            can(&b, "list_objects", &json!({"storeId":id,"prefix":key})),
            allowed
        );
    }
    let list = json!({"storeId":"one","prefix":"my docs/"});
    let read = json!({"key":{"storeId":"one","key":"my docs/chapter #1?.txt"}});
    assert!(can(&b, "list_objects", &list));
    for args in [
        json!({"storeId":"one"}),
        json!({"storeId":"one","prefix":""}),
        json!({"storeId":"one","prefix":"my docs"}),
        json!({"storeId":"one","prefix":null}),
    ] {
        assert!(!can(&b, "list_objects", &args));
    }
    b.resource_prefixes = vec!["artifacts://stores/one/objects/".into()];
    assert!(can(&b, "list_objects", &json!({"storeId":"one"})));
    b.constraints = vec![
        json!({"method":"tools/call","name":"read_object","arguments":read}).to_string(),
        json!({"method":"tools/call","name":"list_objects","arguments":list}).to_string(),
    ];
    b.resource_prefixes = vec![
        "=artifacts://stores/one/".into(),
        "=artifacts://stores/one/objects/my%20docs/".into(),
    ];
    assert!(!can(&b, "list_objects", &list));
    assert!(!can(&b, "read_object", &read));
    b.resource_prefixes
        .push("=artifacts://stores/one/objects/my%20docs/chapter%20%231%3F.txt".into());
    assert!(can(&b, "read_object", &read));
    b.resource_prefixes
        .push("artifacts://stores/one/objects/my%20docs/".into());
    assert!(can(&b, "list_objects", &list));
}

#[test]
fn move_object_requires_both_keys_in_scope() {
    let binding = Binding {
        connection_id: "artifacts".into(),
        operations: vec![BridgeOperation::CallTool as i32],
        resource_prefixes: vec!["artifacts://stores/one/objects/my%20docs/".into()],
        ..Default::default()
    };
    for (id, key, destination, ok) in [
        ("one", "my docs/a", "my docs/b", true),
        ("two", "my docs/a", "my docs/b", false),
        ("one", "other/a", "my docs/b", false),
        ("one", "my docs/a", "other/b", false),
        ("one", "my docs/a", "my%20docs/b", false),
    ] {
        let args = json!({"key":{"storeId":id,"key":key},"destination":destination,"expectedRevision":"1"});
        let params = json!({"name":"move_object","arguments":args});
        assert_eq!(authorize(&binding, "tools/call", &params).is_ok(), ok);
    }
}

#[test]
fn store_grants_apply_to_event_and_tool_arguments() {
    let binding = Binding {
        connection_id: "artifacts".into(),
        operations: vec![3, 9],
        resource_prefixes: vec!["artifacts://stores/one/collections/todos/".into()],
        ..Default::default()
    };
    for (id, collection, ok) in [
        ("one", "todos", true),
        ("one", "other", false),
        ("two", "todos", false),
    ] {
        let args = json!({"storeId":id,"collection":collection});
        assert_eq!(
            authorize(
                &binding,
                "tools/call",
                &json!({"name":"find_records","arguments":args})
            )
            .is_ok(),
            ok
        );
        let batch = json!({"storeId":id,"mutations":[{"put":{"key":{"collection":collection}}}]});
        assert_eq!(
            authorize(
                &binding,
                "tools/call",
                &json!({"name":"write_batch","arguments":batch})
            )
            .is_ok(),
            ok
        );
        assert_eq!(
            authorize(&binding, "events/stream", &json!({"arguments":args})).is_ok(),
            ok
        );
    }
}

#[test]
fn completions_obey_resource_prefixes() {
    let binding = Binding {
        operations: vec![BridgeOperation::Complete as i32],
        resource_prefixes: vec!["example://allowed/".into()],
        ..Default::default()
    };
    for (uri, ok) in [
        ("example://allowed/{id}", true),
        ("example://other/{id}", false),
    ] {
        let p = json!({"ref":{"type":"ref/resource","uri":uri}});
        assert_eq!(authorize(&binding, "completion/complete", &p).is_ok(), ok);
    }
}
fn items(v: &Value, key: &str) -> Result<Vec<String>, Status> {
    Ok(v[key]
        .as_array()
        .ok_or_else(invalid)?
        .iter()
        .map(Value::to_string)
        .collect())
}
fn cursor(v: &Value) -> String {
    v["nextCursor"].as_str().unwrap_or_default().into()
}
fn named(name: String, args: Option<String>) -> Result<Value, Status> {
    let mut p = json!({"name":name});
    if let Some(s) = args {
        p["arguments"] = parse(&s)?
    }
    Ok(p)
}

#[tonic::async_trait]
impl BridgeService for Service {
    async fn pass(&self, r: Request<PassRequest>) -> Result<Response<PassResponse>, Status> {
        let r = r.into_inner();
        let result = self
            .invoke(r.target, &r.method, parse(&r.params_json)?)
            .await?;
        Ok(Response::new(PassResponse {
            result_json: result.to_string(),
        }))
    }
    async fn watch(
        &self,
        r: Request<WatchRequest>,
    ) -> Result<Response<Feed<WatchResponse>>, Status> {
        let r = r.into_inner();
        let s = self
            .watch_mcp(r.target, &r.method, parse(&r.params_json)?)
            .await?;
        Ok(Response::new(
            s.map(|m| {
                m.map(|(method, params_json)| WatchResponse {
                    method,
                    params_json,
                })
            })
            .boxed(),
        ))
    }
    async fn discover(
        &self,
        r: Request<DiscoverRequest>,
    ) -> Result<Response<DiscoverResponse>, Status> {
        let result = self
            .invoke(r.into_inner().target, "server/discover", json!({}))
            .await?;
        Ok(Response::new(DiscoverResponse {
            result_json: result.to_string(),
        }))
    }
    async fn list_tools(
        &self,
        r: Request<ListToolsRequest>,
    ) -> Result<Response<ListToolsResponse>, Status> {
        let r = r.into_inner();
        let v = self.invoke(r.target, "tools/list", page(r.cursor)).await?;
        Ok(Response::new(ListToolsResponse {
            tools_json: items(&v, "tools")?,
            next_cursor: cursor(&v),
        }))
    }
    async fn call_tool(
        &self,
        r: Request<CallToolRequest>,
    ) -> Result<Response<CallToolResponse>, Status> {
        let r = r.into_inner();
        let result = self
            .invoke(r.target, "tools/call", named(r.name, r.arguments_json)?)
            .await?;
        Ok(Response::new(CallToolResponse {
            result_json: result.to_string(),
        }))
    }
    async fn list_resources(
        &self,
        r: Request<ListResourcesRequest>,
    ) -> Result<Response<ListResourcesResponse>, Status> {
        let r = r.into_inner();
        let v = self
            .invoke(r.target, "resources/list", page(r.cursor))
            .await?;
        Ok(Response::new(ListResourcesResponse {
            resources_json: items(&v, "resources")?,
            next_cursor: cursor(&v),
        }))
    }
    async fn list_resource_templates(
        &self,
        r: Request<ListResourceTemplatesRequest>,
    ) -> Result<Response<ListResourceTemplatesResponse>, Status> {
        let r = r.into_inner();
        let v = self
            .invoke(r.target, "resources/templates/list", page(r.cursor))
            .await?;
        Ok(Response::new(ListResourceTemplatesResponse {
            templates_json: items(&v, "resourceTemplates")?,
            next_cursor: cursor(&v),
        }))
    }
    async fn read_resource(
        &self,
        r: Request<ReadResourceRequest>,
    ) -> Result<Response<ReadResourceResponse>, Status> {
        let r = r.into_inner();
        let v = self
            .invoke(r.target, "resources/read", json!({"uri":r.uri}))
            .await?;
        Ok(Response::new(ReadResourceResponse {
            result_json: v.to_string(),
        }))
    }
    async fn listen(
        &self,
        r: Request<ListenRequest>,
    ) -> Result<Response<Feed<ListenResponse>>, Status> {
        let r = r.into_inner();
        let p = json!({"notifications":{"toolsListChanged":r.tools_list_changed,"resourcesListChanged":r.resources_list_changed,"resourceSubscriptions":r.resource_uris}});
        let s = self.watch_mcp(r.target, "subscriptions/listen", p).await?;
        Ok(Response::new(
            s.map(|m| {
                m.map(|(method, params_json)| ListenResponse {
                    method,
                    params_json,
                })
            })
            .boxed(),
        ))
    }
    async fn list_events(
        &self,
        r: Request<ListEventsRequest>,
    ) -> Result<Response<ListEventsResponse>, Status> {
        let r = r.into_inner();
        let v = self.invoke(r.target, "events/list", page(r.cursor)).await?;
        Ok(Response::new(ListEventsResponse {
            events_json: items(&v, "events")?,
            next_cursor: cursor(&v),
        }))
    }
    async fn stream_events(
        &self,
        r: Request<StreamEventsRequest>,
    ) -> Result<Response<Feed<StreamEventsResponse>>, Status> {
        let r = r.into_inner();
        let mut p = named(r.name, r.arguments_json)?;
        if let Some(resume) = r.resume {
            p["cursor"] = match resume {
                stream_events_request::Resume::Cursor(s) => Value::String(s),
                stream_events_request::Resume::NullCursor(_) => Value::Null,
            }
        }
        if let Some(ms) = r.max_age_ms {
            p["maxAgeMs"] = ms.into()
        }
        let s = self.watch_mcp(r.target, "events/stream", p).await?;
        Ok(Response::new(
            s.map(|m| {
                m.map(|(method, params_json)| StreamEventsResponse {
                    method,
                    params_json,
                })
            })
            .boxed(),
        ))
    }
}
