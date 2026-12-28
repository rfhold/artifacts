use anyhow::{Context, Result, bail, ensure};
use rmcp::model::{
    DiscoverResult, Implementation, InitializeResult, ProtocolVersion, ServerCapabilities, Skill,
    SkillFrontmatter, SkillResource, SkillResources,
};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use tonic::Status;

type Files = BTreeMap<String, String>;

#[derive(Debug)]
pub enum Action {
    Static(Value),
    Run { handler: String, input: Value },
}

fn fields(value: &Value, allowed: &[&str]) -> Result<()> {
    for key in value.as_object().context("Expected object")?.keys() {
        ensure!(allowed.contains(&key.as_str()), "Unexpected field {key}");
    }
    Ok(())
}

fn text(value: &Value) -> Result<&str> {
    value
        .as_str()
        .filter(|s| !s.trim().is_empty() && s.len() <= 4096 && !s.contains('\0'))
        .context("Expected a nonempty string")
}

fn alias(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        && !matches!(s, "__proto__" | "prototype" | "constructor")
}

fn entries<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    value[key].as_array().map(Vec::as_slice).unwrap_or_default()
}

fn declarations<'a>(value: &'a Value, key: &str, allowed: &[&str]) -> Result<&'a [Value]> {
    let Some(items) = value.get(key) else {
        return Ok(&[]);
    };
    let items = items.as_array().context("Expected declaration array")?;
    ensure!(items.len() <= 128, "Too many {key}");
    let mut names = BTreeSet::new();
    for item in items {
        fields(item, allowed)?;
        let name = text(&item["name"])?;
        ensure!(
            name.len() <= 128 && name.split('.').all(alias) && names.insert(name),
            "Invalid or duplicate {key} name: {name}"
        );
        if let Some(description) = item.get("description") {
            text(description)?;
        }
    }
    Ok(items)
}

fn rights(manifest: &Value) -> Result<()> {
    ensure!(
        manifest.get("external").is_none_or(Value::is_boolean),
        "Invalid external flag"
    );
    if let Some(mcp) = manifest.get("mcp") {
        let mut aliases = BTreeSet::new();
        for value in mcp.as_array().context("Expected MCP aliases")? {
            let name = text(value)?;
            ensure!(
                alias(name) && aliases.insert(name),
                "Invalid or duplicate MCP alias"
            );
        }
        ensure!(aliases.len() <= 64, "Too many MCP aliases");
    }
    if let Some(stores) = manifest.get("stores") {
        let stores = stores.as_object().context("Expected named stores")?;
        ensure!(stores.len() <= 64, "Too many stores");
        for (name, store) in stores {
            fields(
                store,
                &["alias", "collection", "id", "operations", "prefix"],
            )?;
            if let Some(prefix) = store.get("prefix") {
                ensure!(
                    store["collection"] == "objects"
                        && prefix
                            .as_str()
                            .is_some_and(|s| s.len() <= 1024 && !s.contains('\0')),
                    "Invalid object prefix"
                );
            }
            let id = text(&store["id"])?;
            ensure!(
                alias(name)
                    && alias(text(&store["alias"])?)
                    && alias(text(&store["collection"])?)
                    && uuid::Uuid::parse_str(id)?.to_string() == id,
                "Invalid store {name}"
            );
            let mut operations = BTreeSet::new();
            for value in store["operations"]
                .as_array()
                .context("Expected store operations")?
            {
                let op = text(value)?;
                ensure!(
                    ((matches!(op, "get" | "find" | "create" | "update" | "delete")
                        && store.get("prefix").is_none())
                        || (matches!(op, "listObjects" | "readObject")
                            && store["collection"] == "objects"))
                        && operations.insert(op),
                    "Invalid or duplicate store operation"
                );
            }
            ensure!(!operations.is_empty(), "Empty store operations");
        }
    }
    Ok(())
}

fn bounded(value: &Value, depth: usize, budget: &mut usize) -> bool {
    if depth == 0 || *budget == 0 {
        return false;
    }
    *budget -= 1;
    match value {
        Value::Array(a) => a.iter().all(|v| bounded(v, depth - 1, budget)),
        Value::Object(o) => o.values().all(|v| bounded(v, depth - 1, budget)),
        Value::Number(n) => {
            let s = n.to_string();
            s.len() <= 64
                && n.as_f64().is_some_and(f64::is_finite)
                && s.split_once(['e', 'E'])
                    .is_none_or(|(_, e)| e.parse::<i32>().is_ok_and(|i| (-308..=308).contains(&i)))
        }
        _ => true,
    }
}

// Only traverse schema positions. No reference resolution or user-defined vocabularies.
fn schema_keywords(schema: &Value, patterns: &mut usize) -> Result<()> {
    if schema.is_boolean() {
        return Ok(());
    }
    for (key, value) in schema.as_object().context("Invalid schema")? {
        match key.as_str() {
            "properties" => {
                for sub in value.as_object().context("Invalid properties")?.values() {
                    schema_keywords(sub, patterns)?;
                }
            }
            "items" | "additionalProperties" => schema_keywords(value, patterns)?,
            "anyOf" | "oneOf" | "allOf" => {
                for sub in value.as_array().context("Invalid subschemas")? {
                    schema_keywords(sub, patterns)?;
                }
            }
            "pattern" => {
                *patterns += 1;
                ensure!(
                    *patterns <= 8 && text(value)?.len() <= 256,
                    "Pattern limit exceeded"
                );
            }
            "type" | "title" | "description" | "default" | "required" | "enum" | "const"
            | "minimum" | "maximum" | "exclusiveMinimum" | "exclusiveMaximum" | "minLength"
            | "maxLength" | "minItems" | "maxItems" | "minProperties" | "maxProperties" => (),
            _ => bail!("Unsupported schema keyword {key}"),
        }
    }
    Ok(())
}

pub(super) fn validate_event(
    manifest: &Value,
    name: &str,
    input: &Value,
) -> std::result::Result<(), tonic::Status> {
    if let Some(schema) = manifest["events"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|e| e["name"] == name)
        .and_then(|e| e.get("schema"))
        && !validator(schema).is_ok_and(|v| v.is_valid(input))
    {
        return Err(tonic::Status::invalid_argument("Invalid event data"));
    }
    Ok(())
}

fn validator(schema: &Value) -> Result<jsonschema::Validator> {
    ensure!(
        schema["type"] == "object"
            && bounded(schema, 16, &mut 512)
            && schema.to_string().len() <= 16 * 1024,
        "Expected bounded object input schema"
    );
    schema_keywords(schema, &mut 0)?;
    jsonschema::draft202012::options()
        .with_pattern_options(
            jsonschema::PatternOptions::regex()
                .size_limit(128 * 1024)
                .dfa_size_limit(256 * 1024),
        )
        .build(schema)
        .map_err(|_| anyhow::anyhow!("Invalid input schema"))
}

fn segment(s: &str) -> bool {
    !s.is_empty()
        && !matches!(s, "." | "..")
        && s.len() <= 256
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~'))
}

fn variable(s: &str) -> Option<&str> {
    s.strip_prefix('{')?.strip_suffix('}')
}

fn resource_uri(uri: &str) -> Result<()> {
    let (scheme, path) = uri.split_once("://").context("Invalid resource URI")?;
    let mut parts = path.split('/');
    let host = parts.next().unwrap_or_default();
    ensure!(
        scheme.starts_with(|c: char| c.is_ascii_lowercase())
            && scheme.bytes().all(|b| b.is_ascii_lowercase()
                || b.is_ascii_digit()
                || matches!(b, b'+' | b'-' | b'.'))
            && scheme != "skill"
            && segment(host)
            && !host.bytes().any(|b| b.is_ascii_uppercase()),
        "Invalid or reserved resource URI"
    );
    let mut variables = BTreeSet::new();
    for part in parts {
        if let Some(key) = variable(part) {
            ensure!(
                alias(key) && variables.insert(key),
                "Invalid template variable"
            );
        } else {
            ensure!(segment(part), "Invalid resource path");
        }
    }
    Ok(())
}

fn overlap(a: &str, b: &str) -> bool {
    let a = a.split('/');
    let b = b.split('/');
    a.clone().count() == b.clone().count()
        && a.zip(b)
            .all(|(x, y)| x == y || variable(x).is_some() || variable(y).is_some())
}

fn capture(template: &str, uri: &str) -> Option<Value> {
    let mut input = json!({});
    let mut parts = uri.split('/');
    for part in template.split('/') {
        let actual = parts.next()?;
        if let Some(key) = variable(part) {
            if !segment(actual) {
                return None;
            }
            input[key] = actual.into();
        } else if part != actual {
            return None;
        }
    }
    parts.next().is_none().then_some(input)
}

fn safe_path(path: &str) -> bool {
    path.len() <= 512
        && path
            .split('/')
            .all(|part| segment(part) && !part.starts_with('.'))
}

fn skill(entry: &Value, files: &Files) -> Result<Skill> {
    let name = text(&entry["name"])?;
    let path = text(&entry["path"])?;
    ensure!(
        path == format!("skills/{name}/SKILL.md"),
        "Skill path must match name"
    );
    let source = files.get(path).context("Missing skill")?;
    ensure!(!source.trim().is_empty(), "Empty skill");
    let uri = format!("skill://{name}/SKILL.md");
    let mut resources = vec![SkillResource::from_bytes(uri.clone(), source.as_bytes())];
    let mut seen = BTreeSet::new();
    for link in source.split("](references/").skip(1) {
        let (file, _) = link.split_once(')').context("Invalid skill reference")?;
        ensure!(
            safe_path(file) && file.ends_with(".md"),
            "Invalid skill reference"
        );
        if seen.insert(file) {
            let path = format!("skills/{name}/references/{file}");
            let content = files.get(&path).context("Missing skill reference")?;
            resources.push(SkillResource::from_bytes(
                format!("skill://{name}/references/{file}"),
                content.as_bytes(),
            ));
        }
    }
    let skill = Skill::new(
        uri,
        SkillFrontmatter::new(name, text(&entry["description"])?),
        SkillResources::Files(resources),
    );
    skill.validate()?;
    Ok(skill)
}

// serde_json keeps the last occurrence of an object key. For valid JSON each
// colon outside a string must correspond to one retained object member.
fn unique_keys(source: &str, manifest: &Value) -> bool {
    fn count(value: &Value) -> usize {
        match value {
            Value::Object(o) => o.len() + o.values().map(count).sum::<usize>(),
            Value::Array(a) => a.iter().map(count).sum(),
            _ => 0,
        }
    }
    let mut bytes = source.bytes();
    let mut members = 0;
    while let Some(b) = bytes.next() {
        match b {
            b':' => members += 1,
            b'"' => {
                while let Some(c) = bytes.next() {
                    match c {
                        b'"' => break,
                        b'\\' => {
                            bytes.next();
                        }
                        _ => (),
                    }
                }
            }
            _ => (),
        }
    }
    members == count(manifest)
}

pub fn validate(files: &Files) -> Result<Value> {
    let source = files
        .get("artifact.json")
        .context("Missing artifact.json")?;
    ensure!(
        source.len() <= 256 * 1024
            && files.len() <= 128
            && files.values().map(String::len).sum::<usize>() <= 1024 * 1024,
        "Endpoint catalog too large"
    );
    let manifest: Value = serde_json::from_str(source)?;
    ensure!(
        unique_keys(source, &manifest),
        "Duplicate or reserved object key"
    );
    fields(
        &manifest,
        &[
            "abi",
            "external",
            "stores",
            "mcp",
            "tools",
            "resources",
            "prompts",
            "events",
            "skills",
        ],
    )?;
    ensure!(
        manifest["abi"].as_u64() == Some(1),
        "Expected endpoint ABI 1"
    );
    rights(&manifest)?;

    let tools = declarations(
        &manifest,
        "tools",
        &["name", "description", "inputSchema", "handler"],
    )?;
    let prompts = declarations(
        &manifest,
        "prompts",
        &["name", "description", "arguments", "handler"],
    )?;
    let resources = declarations(
        &manifest,
        "resources",
        &["name", "description", "uri", "handler"],
    )?;
    declarations(&manifest, "events", &["name", "description", "schema"])?;
    for schema in manifest["events"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|e| e.get("schema"))
    {
        validator(schema)?;
    }
    let skills = declarations(&manifest, "skills", &["name", "description", "path"])?;
    let mut listed = BTreeSet::from(["artifact.json".to_owned()]);
    for item in tools.iter().chain(prompts).chain(resources) {
        let path = text(&item["handler"])?;
        ensure!(
            path.starts_with("server/") && path.ends_with(".js") && safe_path(path),
            "Invalid handler path"
        );
        if listed.insert(path.to_owned()) {
            let js = files.get(path).context("Missing handler")?;
            ensure!(
                !js.trim().is_empty() && js.len() <= 512 * 1024,
                "Invalid handler size"
            );
            ensure!(
                !js.split(|c: char| !c.is_ascii_alphanumeric() && c != '_' && c != '$')
                    .any(|token| token == "import"),
                "Imports are disabled"
            );
        }
    }
    for tool in tools {
        validator(&tool["inputSchema"])?;
    }
    for prompt in prompts {
        for arg in declarations(prompt, "arguments", &["name", "description", "required"])? {
            ensure!(
                arg.get("required").is_none_or(Value::is_boolean),
                "Invalid prompt argument"
            );
        }
    }
    let mut uris = Vec::<&str>::new();
    for item in resources {
        let uri = text(&item["uri"])?;
        resource_uri(uri)?;
        ensure!(
            !uris.iter().any(|u| overlap(u, uri)),
            "Overlapping resource URIs"
        );
        uris.push(uri);
    }
    for entry in skills {
        let skill = skill(entry, files)?;
        if let SkillResources::Files(resources) = skill.resources {
            for resource in resources {
                ensure!(resource.size <= 256 * 1024, "Skill file too large");
                listed.insert(resource.uri.replacen("skill://", "skills/", 1));
            }
        }
    }
    ensure!(
        files.keys().all(|path| listed.contains(path)),
        "Unlisted endpoint file"
    );
    Ok(manifest)
}

fn info(manifest: &Value) -> InitializeResult {
    let has = |key| !entries(manifest, key).is_empty();
    let mut capabilities = ServerCapabilities::default();
    if has("tools") {
        capabilities.tools = Some(Default::default());
    }
    if has("prompts") {
        capabilities.prompts = Some(Default::default());
    }
    if has("resources") || has("skills") {
        capabilities.resources = Some(Default::default());
    }
    if has("events") {
        capabilities.extra.insert("events".into(), json!({}));
    }
    if has("skills") {
        capabilities.extensions = ServerCapabilities::builder()
            .enable_skills()
            .build()
            .extensions;
    }
    InitializeResult::new(capabilities)
        .with_server_info(Implementation::new("artifact", env!("CARGO_PKG_VERSION")))
}

fn complete(key: &str, value: Value) -> Value {
    json!({(key):value,"resultType":"complete","ttlMs":0,"cacheScope":"private"})
}

fn public(entry: &Value) -> Value {
    let mut descriptor = json!({"name":entry["name"]});
    for key in ["description", "inputSchema", "arguments"] {
        if let Some(value) = entry.get(key) {
            descriptor[key] = value.clone();
        }
    }
    descriptor
}

fn invalid() -> Status {
    Status::invalid_argument("Invalid MCP parameters")
}

fn unavailable() -> Status {
    Status::failed_precondition("Invalid endpoint catalog")
}

fn run(entry: &Value, files: &Files, input: Value) -> Result<Action, Status> {
    let handler = entry["handler"]
        .as_str()
        .filter(|s| {
            s.starts_with("server/") && s.ends_with(".js") && safe_path(s) && files.contains_key(*s)
        })
        .ok_or_else(unavailable)?;
    Ok(Action::Run {
        handler: handler.to_owned(),
        input,
    })
}

fn prompt_input(entry: &Value, input: &Value) -> bool {
    let args = entries(entry, "arguments");
    input.as_object().is_some_and(|values| {
        values
            .iter()
            .all(|(key, v)| v.is_string() && args.iter().any(|arg| arg["name"] == *key))
            && args.iter().all(|arg| {
                arg["required"] != true
                    || arg["name"].as_str().is_some_and(|s| values.contains_key(s))
            })
    })
}

/// Resolve against the manifest and files of the same validated, authorized version.
pub fn resolve(
    manifest: &Value,
    files: &Files,
    method: &str,
    params: &Value,
) -> Result<Action, Status> {
    if (!params.is_object() && !params.is_null())
        || params.get("_meta").is_some_and(|v| !v.is_object())
        || params.get("cursor").is_some()
    {
        return Err(invalid());
    }
    let catalog = |key| entries(manifest, key);
    let requested_uri = || {
        fields(params, &["uri", "_meta"]).map_err(|_| invalid())?;
        params["uri"]
            .as_str()
            .filter(|s| s.len() <= 4096)
            .ok_or_else(invalid)
    };
    let result = match method {
        "server/discover" => json!(DiscoverResult::from_server_info(
            ProtocolVersion::KNOWN_VERSIONS.to_vec(),
            info(manifest),
        )),
        "initialize" => {
            let requested = params["protocolVersion"].as_str().ok_or_else(invalid)?;
            let version = ProtocolVersion::KNOWN_VERSIONS
                .iter()
                .find(|v| v.has_initialize() && v.as_str() == requested)
                .cloned()
                .unwrap_or(ProtocolVersion::LATEST_WITH_INITIALIZE);
            json!(info(manifest).with_protocol_version(version))
        }
        "ping" => json!({}),
        "tools/list" | "prompts/list" | "events/list" => {
            let key = method.trim_end_matches("/list");
            let list = catalog(key)
                .iter()
                .map(|entry| {
                    let mut item = public(entry);
                    if key == "events" {
                        item["inputSchema"] = json!({"type":"object","additionalProperties":false});
                    }
                    item
                })
                .collect();
            complete(key, Value::Array(list))
        }
        "tools/call" | "prompts/get" => {
            fields(params, &["name", "arguments", "_meta"]).map_err(|_| invalid())?;
            let tool = method == "tools/call";
            let name = params["name"].as_str().ok_or_else(invalid)?;
            let entry = catalog(if tool { "tools" } else { "prompts" })
                .iter()
                .find(|item| item["name"] == name)
                .ok_or_else(invalid)?;
            let empty = json!({});
            let input = params.get("arguments").unwrap_or(&empty);
            if !input.is_object()
                || !bounded(input, 32, &mut 8192)
                || input.to_string().len() > 256 * 1024
            {
                return Err(invalid());
            }
            let valid = if tool {
                validator(&entry["inputSchema"])
                    .map_err(|_| unavailable())?
                    .is_valid(input)
            } else {
                prompt_input(entry, input)
            };
            if !valid {
                return Err(invalid());
            }
            return run(entry, files, input.clone());
        }
        "resources/list" | "resources/templates/list" => {
            let templates = method == "resources/templates/list";
            let key = if templates {
                "resourceTemplates"
            } else {
                "resources"
            };
            let mut list = Vec::new();
            for entry in catalog("resources") {
                let uri = entry["uri"].as_str().ok_or_else(unavailable)?;
                if uri.contains('{') == templates {
                    let mut item = public(entry);
                    item[if templates { "uriTemplate" } else { "uri" }] = uri.into();
                    item["mimeType"] = "application/json".into();
                    list.push(item);
                }
            }
            complete(key, Value::Array(list))
        }
        "resources/read" if !requested_uri()?.starts_with("skill://") => {
            let uri = requested_uri()?;
            for entry in catalog("resources") {
                let template = entry["uri"].as_str().ok_or_else(unavailable)?;
                if let Some(input) = capture(template, uri) {
                    return run(entry, files, input);
                }
            }
            return Err(invalid());
        }
        "skills/list" | "skills/get" | "resources/read" => {
            let mut skills = Vec::new();
            for entry in catalog("skills") {
                let item = skill(entry, files).map_err(|_| unavailable())?;
                if method == "skills/list" {
                    skills.push(item);
                    continue;
                }
                let uri = requested_uri()?;
                if method == "skills/get" {
                    if item.uri == uri {
                        return Ok(Action::Static(complete("skill", json!(item))));
                    }
                } else if let SkillResources::Files(resources) = item.resources
                    && resources.iter().any(|file| file.uri == uri)
                {
                    let source = files
                        .get(&uri.replacen("skill://", "skills/", 1))
                        .ok_or_else(unavailable)?;
                    return Ok(Action::Static(complete(
                        "contents",
                        json!([{
                            "uri":uri,"text":source,"mimeType":"text/markdown"
                        }]),
                    )));
                }
            }
            if method != "skills/list" {
                return Err(invalid());
            }
            complete("skills", json!(skills))
        }
        _ => return Err(Status::unimplemented("Unknown MCP method")),
    };
    Ok(Action::Static(result))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn example() -> Value {
        json!({
            "abi": 1,
            "external": false,
            "mcp": ["remote"],
            "stores": {"tasks":{"alias":"artifacts","collection":"todos",
                "id":"00000000-0000-4000-8000-000000000001","operations":["get"]}},
            "tools": [{"name":"get_task","description":"Lookup: \"id\"",
                "handler":"server/task.js","inputSchema":{
                    "type":"object","additionalProperties":false,"required":["id"],
                    "properties":{"id":{"type":"string","pattern":"^[a-zA-Z0-9_-]{1,96}$"}}
                }}],
            "resources": [
                {"name":"tasks","uri":"todo://tasks","handler":"server/task.js"},
                {"name":"task","uri":"todo://tasks/{id}","handler":"server/task.js"}
            ],
            "prompts": [{"name":"plan","handler":"server/task.js",
                "arguments":[{"name":"day","required":true}]}],
            "events": [{"name":"task.done","description":"Task completed."}],
            "skills": [{"name":"tasks","description":"Manage tasks.","path":"skills/tasks/SKILL.md"}]
        })
    }

    fn package(manifest: Value) -> Files {
        Files::from([
            ("artifact.json".into(), manifest.to_string()),
            (
                "server/task.js".into(),
                "export default async function(ctx,input){return input}".into(),
            ),
            (
                "skills/tasks/SKILL.md".into(),
                "[Usage](references/usage.md)".into(),
            ),
            (
                "skills/tasks/references/usage.md".into(),
                "Read a task.".into(),
            ),
        ])
    }

    #[test]
    fn discovery_keeps_private_sources_and_rights_out_of_static_results() {
        use rmcp::model::{
            GetSkillResult, ListPromptsResult, ListResourceTemplatesResult, ListResourcesResult,
            ListSkillsResult, ListToolsResult, ReadResourceResult,
        };
        use serde_json::from_value;

        let files = package(example());
        let manifest = validate(&files).unwrap();
        let get = |method, params| {
            let Action::Static(result) = resolve(&manifest, &files, method, &params).unwrap()
            else {
                panic!("static operation ran a guest")
            };
            let wire = result.to_string();
            for private in [
                "handler",
                "server/task.js",
                "export default",
                "stores",
                "remote",
            ] {
                assert!(!wire.contains(private));
            }
            result
        };
        let discovered = get("server/discover", json!({}));
        assert!(discovered["capabilities"]["events"].is_object());
        assert!(discovered["capabilities"]["extensions"].is_object());
        from_value::<DiscoverResult>(discovered).unwrap();
        let init = get("initialize", json!({"protocolVersion":"2025-06-18"}));
        assert_eq!(init["protocolVersion"], "2025-06-18");
        from_value::<InitializeResult>(init).unwrap();
        assert_eq!(get("ping", Value::Null), json!({}));
        let tools = from_value::<ListToolsResult>(get("tools/list", Value::Null)).unwrap();
        assert_eq!(tools.tools[0].name, "get_task");
        let resources =
            from_value::<ListResourcesResult>(get("resources/list", json!({}))).unwrap();
        assert_eq!(resources.resources.len(), 1);
        let templates =
            from_value::<ListResourceTemplatesResult>(get("resources/templates/list", json!({})))
                .unwrap();
        assert_eq!(
            templates.resource_templates[0].uri_template,
            "todo://tasks/{id}"
        );
        let prompts = from_value::<ListPromptsResult>(get("prompts/list", json!({}))).unwrap();
        assert_eq!(prompts.prompts[0].name, "plan");
        assert_eq!(
            get("events/list", json!({}))["events"][0]["name"],
            "task.done"
        );
        let skills = from_value::<ListSkillsResult>(get("skills/list", json!({}))).unwrap();
        let skill =
            from_value::<GetSkillResult>(get("skills/get", json!({"uri":skills.skills[0].uri})))
                .unwrap();
        assert_eq!(skill.skill, skills.skills[0]);
        let usage = get(
            "resources/read",
            json!({"uri":"skill://tasks/references/usage.md"}),
        );
        assert_eq!(usage["contents"][0]["text"], "Read a task.");
        from_value::<ReadResourceResult>(usage).unwrap();
    }

    #[test]
    fn dispatch_only_passes_declared_arguments() {
        let files = package(example());
        let manifest = validate(&files).unwrap();
        for (method, params, expected) in [
            (
                "tools/call",
                json!({"name":"get_task","arguments":{"id":"t1"},"_meta":{"other":true}}),
                json!({"id":"t1"}),
            ),
            ("resources/read", json!({"uri":"todo://tasks"}), json!({})),
            (
                "resources/read",
                json!({"uri":"todo://tasks/t1"}),
                json!({"id":"t1"}),
            ),
            (
                "prompts/get",
                json!({"name":"plan","arguments":{"day":"Monday"}}),
                json!({"day":"Monday"}),
            ),
        ] {
            let Action::Run { handler, input } =
                resolve(&manifest, &files, method, &params).unwrap()
            else {
                panic!("expected a handler")
            };
            assert_eq!(handler, "server/task.js");
            assert_eq!(input, expected);
        }
        for (method, params) in [
            ("tools/call", json!({"name":"get_task"})),
            (
                "tools/call",
                json!({"name":"get_task","arguments":{"id":"t1"},"requestState":"retry"}),
            ),
            (
                "tools/call",
                json!({"name":"get_task","arguments":{"id":"t/1"}}),
            ),
            (
                "tools/call",
                json!({"name":"get_task","arguments":{"id":"t1","admin":true}}),
            ),
            (
                "tools/call",
                json!({"name":"get_task","arguments":{"id":7}}),
            ),
            ("tools/call", json!({"name":"missing"})),
            ("prompts/get", json!({"name":"plan"})),
            ("prompts/get", json!({"name":"plan","arguments":{"day":1}})),
            (
                "prompts/get",
                json!({"name":"plan","arguments":{"day":"","other":""}}),
            ),
            (
                "skills/get",
                json!({"uri":"skill://tasks/references/usage.md"}),
            ),
            ("tools/list", json!({"cursor":"unexpected"})),
            ("events/stream", json!({})),
        ] {
            assert!(
                resolve(&manifest, &files, method, &params).is_err(),
                "{method} {params}"
            );
        }
        for uri in [
            "todo://tasks/..",
            "todo://tasks/%2F",
            "todo://tasks/a/b",
            "todo://tasks/?raw",
            "skill://tasks/SKILL.md?raw",
            "skill://tasks/references/../SKILL.md",
            "skill://tasks/server/task.js",
        ] {
            assert!(
                resolve(&manifest, &files, "resources/read", &json!({"uri":uri})).is_err(),
                "{uri}"
            );
        }
    }

    #[test]
    fn rejects_ambiguous_or_unsupported_manifests() {
        assert!(
            validate(&Files::from([(
                "artifact.json".into(),
                r#"{"abi":1,"external":true,"exter\u006eal":false}"#.into()
            )]))
            .is_err()
        );
        for key in ["tools", "resources", "prompts", "events", "skills"] {
            let mut m = example();
            let repeated = m[key][0].clone();
            m[key].as_array_mut().unwrap().push(repeated);
            assert!(validate(&package(m)).is_err(), "{key}");
        }
        for (pointer, value) in [
            ("/abi", json!(2)),
            ("/external", json!("true")),
            ("/mcp", json!(["remote", "remote"])),
            ("/mcp", json!(["../remote"])),
            ("/stores/tasks/operations", json!(["admin"])),
            ("/stores/tasks/id", json!("latest")),
            ("/tools/0/name", json!("not allowed")),
            ("/tools/0/handler", json!("server/../server/task.js")),
            ("/resources/0/uri", json!("todo://tasks/fixed")),
            ("/resources/0/uri", json!("todo://tasks/{other}")),
            ("/resources/0/uri", json!("todo://tasks/{id}/{id}")),
            ("/resources/0/uri", json!("skill://tasks/SKILL.md")),
            ("/resources/0/uri", json!("todo://tasks/{+path}")),
            ("/skills/0/path", json!("server/task.js")),
        ] {
            let mut m = example();
            *m.pointer_mut(pointer).unwrap() = value;
            assert!(validate(&package(m)).is_err(), "{pointer}");
        }
        for (path, source) in [
            ("server/task.js", "export default () => import('external')"),
            ("server/private.js", "private"),
            (
                "skills/tasks/SKILL.md",
                "[Secret](references/../../server/task.js)",
            ),
            ("skills/tasks/references/secret.md", "secret"),
        ] {
            let mut files = package(example());
            files.insert(path.into(), source.into());
            assert!(validate(&files).is_err(), "{path}");
        }
    }

    #[test]
    fn rejects_unsafe_or_expensive_schemas() {
        let mut deep = json!(true);
        for _ in 0..20 {
            deep = json!({"items": deep});
        }
        for schema in [
            json!({"$ref":"https://example.com/schema"}),
            json!({"anyOf":[{"$dynamicRef":"file:///schema"}]}),
            json!({"pattern":"("}),
            json!({"pattern":"(a)\\1"}),
            json!({"pattern":"a".repeat(257)}),
            json!({"type":"invalid"}),
            json!({"enum":vec![true; 513]}),
            deep,
        ] {
            let mut m = example();
            m["tools"][0]["inputSchema"]["properties"]["id"] = schema;
            assert!(validate(&package(m)).is_err());
        }
    }
}
