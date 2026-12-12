use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use percent_encoding::{NON_ALPHANUMERIC, percent_decode_str, utf8_percent_encode};
use rmcp::model::{ReadResourceResult, ResourceContents};

const ROOTS: &[&str] = &["shells", "artifacts", "origins", "connections", "stores"];
const TEMPLATES: &[(&str, &str)] = &[
    ("Artifact", "artifacts/{id}"),
    ("Versions", "artifacts/{id}/versions"),
    ("Version", "artifacts/{id}/versions/{version}"),
    ("File", "artifacts/{id}/versions/{version}/files/{+path}"),
    ("Builds", "artifacts/{id}/builds"),
    ("Build", "builds/{id}"),
    ("Logs", "builds/{id}/logs"),
    ("Origin", "origins/{id}"),
    ("Connection", "connections/{id}"),
    ("Store", "stores/{id}"),
    ("Collection", "stores/{id}/collections/{collection}"),
    (
        "Record",
        "stores/{id}/collections/{collection}/records/{recordId}",
    ),
    ("Record by key", "stores/{store}/records/{collection}/{id}"),
    ("Objects", "stores/{id}/objects"),
    ("Object", "stores/{id}/objects/{+path}"),
];

pub(super) fn list() -> Value {
    json!({"resources":ROOTS.iter().map(|name|json!({
        "name":name,"uri":format!("artifacts://{name}"),"mimeType":"application/json"
    })).collect::<Vec<_>>()})
}

pub(super) fn templates() -> Value {
    json!({"resourceTemplates":TEMPLATES.iter().map(|(name,path)|json!({
        "name":name,"uriTemplate":format!("artifacts://{path}")
    })).collect::<Vec<_>>()})
}

fn invalid() -> Status {
    Status::invalid_argument("Invalid Artifacts resource URI")
}

fn decode(segment: &str) -> Result<String, Status> {
    for (index, byte) in segment.bytes().enumerate() {
        if byte == b'%'
            && !segment
                .as_bytes()
                .get(index + 1..index + 3)
                .is_some_and(|pair| pair.iter().all(u8::is_ascii_hexdigit))
        {
            return Err(invalid());
        }
    }
    let s = percent_decode_str(segment)
        .decode_utf8()
        .map_err(|_| invalid())?;
    if matches!(s.as_ref(), "" | "." | "..") || s.contains(['/', '\\', '\0']) {
        return Err(invalid());
    }
    Ok(s.into_owned())
}

fn encode(segment: &str) -> String {
    const SEGMENT: &percent_encoding::AsciiSet = &NON_ALPHANUMERIC
        .remove(b'-')
        .remove(b'_')
        .remove(b'.')
        .remove(b'~');
    utf8_percent_encode(segment, SEGMENT).to_string()
}

fn link_objects(list: &mut Value, id: &str) {
    if let Some(objects) = list["objects"].as_array_mut() {
        for obj in objects {
            if let (Some(key), Some(rev)) = (obj["key"]["key"].as_str(), obj["revision"].as_str()) {
                let path = key.split('/').map(encode).collect::<Vec<_>>().join("/");
                obj["uri"] = format!(
                    "artifacts://stores/{}/objects/{path}?revision={}",
                    encode(id),
                    encode(rev)
                )
                .into();
            }
        }
    }
}

fn response(content: ResourceContents) -> Output {
    Ok(json!(ReadResourceResult::new(vec![content])))
}

async fn file(storage: &Storage, uri: &str, id: &str, version: &str, path: String) -> Output {
    let result = get_artifact_version(
        storage,
        Version {
            id: id.into(),
            version: version.parse().map_err(|_| invalid())?,
        },
    )
    .await?;
    let data = &result["version"]["files"]
        .as_array()
        .and_then(|files| files.iter().find(|f| f["path"] == path))
        .ok_or_else(|| Status::not_found("File not found"))?["data"];
    let sha256 = data["sha256"]
        .as_str()
        .ok_or_else(|| Status::internal("Missing file hash"))?;
    let bytes = storage
        .get_blob(Request::new(GetBlobRequest {
            sha256: sha256.into(),
        }))
        .await?
        .into_inner()
        .data;
    let mime = data["type"].as_str().unwrap_or("application/octet-stream");
    let content = match std::str::from_utf8(&bytes) {
        Ok(text) => ResourceContents::text(text, uri),
        Err(_) => ResourceContents::blob(STANDARD.encode(&bytes), uri),
    };
    response(content.with_mime_type(mime))
}

pub(super) async fn read(storage: &Storage, uri: &str) -> Output {
    let path = uri
        .strip_prefix("artifacts://")
        .filter(|s| !s.contains('#'))
        .ok_or_else(invalid)?;
    let (path, revision) = match path.split_once('?') {
        Some((path, query)) => (
            path,
            Some(decode(
                query.strip_prefix("revision=").ok_or_else(invalid)?,
            )?),
        ),
        None => (path, None),
    };
    let parts = path.split('/').map(decode).collect::<Result<Vec<_>, _>>()?;
    let parts = parts.iter().map(String::as_str).collect::<Vec<_>>();
    if revision.is_some() && !matches!(parts.as_slice(), ["stores", _, "objects", _, ..]) {
        return Err(invalid());
    }
    let (name, args) = match parts.as_slice() {
        [root] if ROOTS.contains(root) => (format!("list_{root}"), json!({})),
        ["artifacts", id] => ("get_artifact".into(), json!({"id":id})),
        ["artifacts", id, "versions"] => ("list_artifact_versions".into(), json!({"id":id})),
        ["artifacts", id, "versions", version] => (
            "get_artifact_version".into(),
            json!({"id":id,"version":version.parse::<usize>().map_err(|_|invalid())?}),
        ),
        ["artifacts", id, "versions", version, "files", path @ ..] if !path.is_empty() => {
            return file(storage, uri, id, version, path.join("/")).await;
        }
        ["artifacts", id, "builds"] => ("list_builds".into(), json!({"artifactId":id})),
        ["builds", id] => ("get_build".into(), json!({"id":id})),
        ["builds", id, "logs"] => ("get_build_logs".into(), json!({"id":id})),
        ["origins", _] => ("list_origins".into(), json!({})),
        ["connections", id] => ("get_connection".into(), json!({"id":id})),
        ["stores", id] => ("get_store".into(), json!({"id":id})),
        ["stores", id, "collections", collection] => (
            "find_records".into(),
            json!({"storeId":id,"collection":collection}),
        ),
        ["stores", id, "collections", collection, "records", key]
        | ["stores", id, "records", collection, key] => (
            "get_record".into(),
            json!({"storeId":id,"key":{"collection":collection,"id":key}}),
        ),
        ["stores", id, "objects"] => ("list_objects".into(), json!({"storeId":id})),
        ["stores", id, "objects", path @ ..] => {
            let mut args = json!({"key":{"storeId":id,"key":path.join("/")}});
            if let Some(rev) = revision {
                args["revision"] = rev.into()
            }
            let result = stores::call(storage, "read_object", args).await?;
            let data = result["data"]
                .as_str()
                .ok_or_else(|| Status::internal("Missing object data"))?;
            let mime = result["object"]["contentType"]
                .as_str()
                .unwrap_or("application/octet-stream");
            return response(ResourceContents::blob(data, uri).with_mime_type(mime));
        }
        _ => return Err(Status::not_found("Unknown resource")),
    };
    let mut data = invoke(storage, &name, args).await?;
    match parts.as_slice() {
        ["stores", id, "objects"] => link_objects(&mut data, id),
        ["origins", id] => {
            data = data
                .as_array()
                .and_then(|rows| rows.iter().find(|row| row["id"] == *id))
                .cloned()
                .ok_or_else(|| Status::not_found("Origin not found"))?
        }
        _ => {}
    }
    response(ResourceContents::text(data.to_string(), uri).with_mime_type("application/json"))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn encoded_segments_and_pinned_objects() {
        let mut page = json!({"objects":[{"key":{"key":"folder/a b?#%"},"revision":"7"}]});
        link_objects(&mut page, "my-id");
        assert_eq!(
            page["objects"][0]["uri"],
            "artifacts://stores/my-id/objects/folder/a%20b%3F%23%25?revision=7"
        );
        assert_eq!(decode("a%20b%3F%23%25").unwrap(), "a b?#%");
        for bad in ["%2E.", "%2F", "%ff", "bad%", "%0G"] {
            assert!(decode(bad).is_err())
        }
    }
}
