use super::{Value, escape};
use std::collections::BTreeMap;
use std::fmt::Write;

pub(super) const STYLE: &str = concat!(
    include_str!("../grant.css"),
    r#"
* { box-sizing:border-box }
body { margin:0 }
main { max-width:46rem; margin:auto; padding:clamp(1rem,4vw,2.5rem) 1rem 3rem }
h1,h2,h3,h4,p { margin:0 0 .65rem }
h1 { font-size:1rem; color:#a9bfce; border-bottom:1px solid #344653; padding-bottom:.8rem }
h2 { font-size:1.65rem }
h3 { margin-top:1.5rem }
h4 { font-size:1.15rem }
article,details { margin-bottom:1rem; padding:clamp(.85rem,3vw,1.35rem); background:#17232e; border:1px solid #344653; border-radius:.8rem }
details { background:#32291f; color:#ffd39a; border-color:#705333 }
details article { color:#e5edf4; margin:1rem 0 0 }
summary { cursor:pointer; font-weight:650; padding:.65rem 0 }
dl,dd { margin:0 }
dt { margin-top:.8rem; font-weight:650; font-size:.9rem; color:#a9bfce }
ul { display:flex; flex-wrap:wrap; gap:.4rem; padding:0; margin:.3rem 0 0; list-style:none }
li { background:#1b403f; color:#93eee0; padding:.25rem .6rem; border-radius:.45rem; max-width:100% }
bdi { white-space:pre-wrap }
"#
);

fn text(value: &Value) -> String {
    escape(value.as_str().unwrap_or("Not specified"))
}

fn items(value: &Value) -> &[Value] {
    value.as_array().map(Vec::as_slice).unwrap_or_default()
}

fn list(html: &mut String, label: &str, values: &[Value], empty: &str) {
    write!(html, "<dt>{label}</dt><dd>").unwrap();
    if values.is_empty() {
        html.push_str(empty);
    } else {
        html.push_str("<ul role=\"list\">");
        for value in values {
            let mut name = text(value);
            if let Some(action) = name
                .strip_prefix("BRIDGE_OPERATION_")
                .filter(|_| label == "Actions")
            {
                name = action.replace('_', " ").to_ascii_lowercase();
                if let Some(first) = name.get_mut(..1) {
                    first.make_ascii_uppercase();
                }
            }
            write!(html, "<li><bdi>{name}</bdi></li>").unwrap();
        }
        html.push_str("</ul>");
    }
    html.push_str("</dd>");
}

pub(super) fn permissions(manifest: &Value) -> String {
    let mut html = String::new();
    if let Some(files) = manifest["server"].as_object() {
        html.push_str("<article><h4>Server handlers</h4><p>Server code can use the grants below as you. Authorized MCP clients can invoke externally published handlers. Changes to these files require review unless you trust future versions from this owner.</p><details><summary>Files and SHA-256 digests</summary>");
        for (path, digest) in files {
            write!(
                html,
                "<p><bdi>{}</bdi> <code>{}</code></p>",
                escape(path),
                text(digest)
            )
            .unwrap();
        }
        html.push_str("</details></article>");
    }
    let mut stores = BTreeMap::new();
    for (name, pin) in manifest["imports"].as_object().into_iter().flatten() {
        write!(
            html,
            "<article><h4>Import: <bdi>{}</bdi></h4>Artifact ID: <bdi>{}</bdi></article>",
            escape(name),
            text(&pin["artifactId"])
        )
        .unwrap();
        for (slot, requirement) in pin["requirements"].as_object().into_iter().flatten() {
            stores.insert(
                format!("dep.{name}.{slot}"),
                (name, slot, &pin["bindings"][slot], requirement),
            );
        }
    }
    let bindings = manifest["bindings"].as_object();
    if bindings.is_none_or(|b| b.is_empty()) {
        html.push_str("<p>No connection permissions requested.</p>");
    }
    for (alias, binding) in bindings.into_iter().flatten() {
        let grant = &binding["grant"];
        let target = &manifest["destinations"][alias];
        write!(
            html,
            "<article><h4><bdi>{}</bdi></h4><dl><dt>Stated purpose</dt><dd><bdi>{}</bdi></dd>
            <dt>Connection</dt><dd><bdi>{}</bdi></dd>",
            escape(alias),
            text(&binding["purpose"]),
            text(&grant["connectionId"])
        )
        .unwrap();
        if !target.is_null() {
            write!(html, "<dt>Destination</dt><dd><bdi>{}</bdi></dd><dt>Authentication</dt><dd><bdi>{}</bdi></dd>",
                text(&target["endpoint"]), text(&target["auth"])).unwrap();
            list(
                &mut html,
                "Requested scopes",
                items(&target["requestedScopes"]),
                "None specified",
            );
        }
        let actions = items(&binding["operations"]);
        list(&mut html, "Actions", actions, "None");
        if let Some((name, slot, store, requirement)) = stores.get(alias) {
            write!(
                html,
                "<dt>Store for import <bdi>{}.{}</bdi></dt><dd><bdi>{}</bdi> (<bdi>{}</bdi>)</dd>",
                escape(name),
                escape(slot),
                text(store),
                text(&requirement["kind"])
            )
            .unwrap();
            list(
                &mut html,
                "Store actions",
                items(&requirement["access"]),
                "None",
            );
            if requirement["kind"] == "relational" {
                list(
                    &mut html,
                    "Collections",
                    items(&requirement["collections"]),
                    "None",
                );
                html.push_str("<dt>Limit</dt><dd>Only records for this artifact. Writes require this artifact’s ID prefix.</dd>");
            } else {
                html.push_str(
                    "<dt>Limit</dt><dd>Only object keys under this artifact’s ID prefix.</dd>",
                );
            }
        } else {
            let tools = items(&grant["tools"]);
            if !tools.is_empty()
                || actions.iter().any(|op| {
                    op == "BRIDGE_OPERATION_CALL_TOOL" || op == "BRIDGE_OPERATION_LIST_TOOLS"
                })
            {
                list(
                    &mut html,
                    "Tools",
                    tools,
                    "<strong>All available tools</strong>",
                );
            }
            list(
                &mut html,
                "Resource URI prefixes",
                items(&grant["resourcePrefixes"]),
                "<strong>No prefix restriction</strong>",
            );
            if actions.iter().any(|op| {
                op == "BRIDGE_OPERATION_LIST_SKILLS" || op == "BRIDGE_OPERATION_GET_SKILL"
            }) {
                html.push_str("<dt>Skills</dt><dd>URI restrictions also apply to skill manifests and references. Reading file contents requires Read resource.</dd>");
            }
        }
        if items(&manifest["publicAccess"]).iter().any(|v| v == alias) {
            html.push_str("<dt>Public access</dt><dd><strong>Public visitors can use this store grant.</strong></dd>");
        }
        if !items(&grant["constraints"]).is_empty() {
            list(
                &mut html,
                "Allowed tool and event arguments",
                &items(&grant["constraints"])
                    .iter()
                    .map(|s| {
                        let rule = serde_json::from_str::<Value>(s.as_str().unwrap_or_default())
                            .unwrap_or_default();
                        Value::String(rule.to_string())
                    })
                    .collect::<Vec<_>>(),
                "None",
            );
        }
        html.push_str("</dl></article>");
    }
    html
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn shows_broad_and_restricted_grants_without_injecting_markup() {
        let mut manifest = crate::access::manifest(&json!({
            "bindings":[
                {"alias":"remote","connectionId":"00000000-0000-0000-0000-000000000001","operations":[3,10,11,14,15]},
                {"alias":"local","connectionId":"artifacts","operations":[3],"tools":["get_record"],"resourcePrefixes":["artifacts://stores/test/"]}
            ],
            "imports":{"widget":{"artifactId":"library","version":1,"bindings":{"data":"store-id"},
                "requirements":{"data":{"kind":"relational","collections":["notes<private>"],"access":["read"]}}}},
            "access":{"publicAccess":["local"],"purposes":{"remote":"</dd><script>","local":"Look up data","dep.widget.data":"Read notes"}}
        }));
        manifest["destinations"] = json!({"remote":{"endpoint":"https://example.org/?a&b","auth":"dcr","requestedScopes":["read<all>"]}});
        let html = permissions(&manifest);
        for expected in [
            "Call tool",
            "List skills",
            "Get skill",
            "List prompts",
            "Get prompt",
            "skill manifests and references",
            "get_record",
            "artifacts://stores/test/",
            "Public visitors",
            "library",
            "store-id",
            "notes&lt;private&gt;",
            "Read notes",
            "&lt;/dd&gt;&lt;script&gt;",
            "https://example.org/?a&amp;b",
            "dcr",
            "read&lt;all&gt;",
        ] {
            assert!(html.contains(expected), "Missing {expected}");
        }
        assert_eq!(html.matches("All available tools").count(), 1);
        assert_eq!(html.matches("No prefix restriction").count(), 1);
        assert!(!html.contains("<script>"));
    }
}
