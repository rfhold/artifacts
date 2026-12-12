use base64::{Engine, engine::general_purpose::STANDARD};
use rmcp::{ErrorData, model::*};
use std::sync::OnceLock;

struct Bundle {
    frontmatter: &'static str,
    files: &'static [(&'static str, &'static [u8])],
}

static BUNDLES: &[Bundle] = include!(concat!(env!("OUT_DIR"), "/skills.rs"));

pub(super) fn catalog() -> &'static [Skill] {
    static CATALOG: OnceLock<Vec<Skill>> = OnceLock::new();
    CATALOG.get_or_init(|| {
        BUNDLES
            .iter()
            .map(|bundle| {
                let frontmatter: SkillFrontmatter = serde_json::from_str(bundle.frontmatter)
                    .expect("build validated skill frontmatter");
                let resources = bundle
                    .files
                    .iter()
                    .map(|&(uri, bytes)| SkillResource::from_bytes(uri, bytes))
                    .collect();
                Skill::new(
                    format!("skill://{}/SKILL.md", frontmatter.name),
                    frontmatter,
                    SkillResources::Files(resources),
                )
            })
            .collect()
    })
}

pub(super) fn read(uri: &str) -> Result<ReadResourceResult, ErrorData> {
    let &(_, bytes) = BUNDLES
        .iter()
        .flat_map(|b| b.files)
        .find(|(key, _)| *key == uri)
        .ok_or_else(|| ErrorData::invalid_params("Unknown skill file", None))?;
    let mime = mime_guess::from_path(uri).first_or_octet_stream();
    let content = match std::str::from_utf8(bytes) {
        Ok(text) => ResourceContents::text(text, uri),
        Err(_) => ResourceContents::blob(STANDARD.encode(bytes), uri),
    };
    Ok(ReadResourceResult::new(vec![
        content.with_mime_type(mime.to_string()),
    ]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifests_match_served_bytes_and_exclude_local_skills() {
        validate_skills(catalog()).unwrap();
        assert!(catalog().iter().any(|s| s.name() == "authoring-artifacts"));
        for skill in catalog() {
            assert_eq!(skill.frontmatter.extra["metadata"]["bundled"], "true");
            let SkillResources::Files(files) = &skill.resources else {
                panic!()
            };
            for file in files {
                let response = serde_json::to_value(read(&file.uri).unwrap()).unwrap();
                let item = &response["contents"][0];
                assert_eq!(item["uri"], file.uri);
                let bytes = match item["text"].as_str() {
                    Some(text) => text.as_bytes().to_vec(),
                    None => STANDARD.decode(item["blob"].as_str().unwrap()).unwrap(),
                };
                file.verify(&bytes).unwrap();
                if file.uri == skill.uri {
                    assert_eq!(item["mimeType"], "text/markdown");
                    for link in item["text"]
                        .as_str()
                        .unwrap()
                        .split("](references/")
                        .skip(1)
                    {
                        let path = link.split_once(')').unwrap().0;
                        let uri = format!("skill://{}/references/{path}", skill.name());
                        assert!(files.iter().any(|f| f.uri == uri), "{uri}");
                    }
                }
            }
        }
        for uri in [
            "skill://reviewing-changes/SKILL.md",
            "skill://authoring-artifacts/../reviewing-changes/SKILL.md",
            "skill://authoring-artifacts/%2e%2e/Cargo.toml",
            "skill://authoring-artifacts/SKILL.md?raw",
        ] {
            assert!(read(uri).is_err());
        }
    }
}
