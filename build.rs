use sha2::{Digest, Sha256};
use std::{fs, path::Path};

fn fingerprint(path: &Path, hash: &mut Sha256) {
    if path.is_dir() {
        let mut files: Vec<_> = fs::read_dir(path)
            .unwrap()
            .map(|e| e.unwrap().path())
            .collect();
        files.sort();
        for file in files {
            if !matches!(
                file.file_name().unwrap().to_str(),
                Some("node_modules" | "dist" | ".vite" | ".svelte-kit")
            ) {
                fingerprint(&file, hash);
            }
        }
    } else {
        hash.update(path.as_os_str().as_encoded_bytes());
        hash.update(Sha256::digest(fs::read(path).unwrap()));
    }
}

fn main() -> std::io::Result<()> {
    bundle_skills()?;
    for shell in ["solid-v0", "svelte-v0"] {
        let mut hash = Sha256::new();
        for path in [
            "builder/compile.mjs",
            "packages/dot",
            "packages/editor",
            "runtime/Cargo.toml",
            "runtime/guest/Cargo.toml",
            "runtime/Cargo.lock",
            "runtime/guest/Cargo.lock",
            "runtime/build.rs",
            "runtime/src",
            "runtime/guest/src",
            "src/endpoints",
            "src/endpoints.rs",
            "packages/geometry",
            "packages/pdf",
            "shells/bridge",
            "Dockerfile",
            &format!("shells/{shell}"),
        ] {
            println!("cargo:rerun-if-changed={path}");
            fingerprint(Path::new(path), &mut hash);
        }
        println!("cargo:rustc-env={shell}={:x}", hash.finalize());
    }
    println!("cargo:rerun-if-changed=proto");
    let mut config = tonic_prost_build::configure();
    let store = fs::read_to_string("proto/artifacts/v1/store.proto")?;
    for name in store
        .lines()
        .filter_map(|line| line.strip_prefix("message "))
        .filter_map(|line| line.split_whitespace().next())
    {
        config = config.type_attribute(
            format!(".artifacts.v1.{name}"),
            "#[derive(serde::Serialize,serde::Deserialize)] #[serde(rename_all=\"camelCase\")]",
        );
        if !matches!(name, "StoreSpec" | "Mutation" | "ListRelatedRecordsRequest") {
            config = config.message_attribute(format!(".artifacts.v1.{name}"), "#[serde(default)]");
        }
    }
    for field in [
        "StoreSpec.kind",
        "Mutation.action",
        "ListRelatedRecordsRequest.direction",
    ] {
        config = config.field_attribute(field, "#[serde(flatten)]");
    }
    config
        .type_attribute(".artifacts.v1.Binding","#[derive(serde::Serialize, serde::Deserialize)] #[serde(default, deny_unknown_fields, rename_all=\"camelCase\")]")
        .field_attribute(".artifacts.v1.Binding.constraints", "#[serde(skip_serializing_if=\"Vec::is_empty\")]")
        .field_attribute(".artifacts.v1.ObjectInfo.updated_at","#[serde(skip)]")
        .field_attribute(".artifacts.v1.ListRelatedRecordsRequest.limit","#[serde(default)]")
        .field_attribute(".artifacts.v1.ListRelatedRecordsRequest.cursor","#[serde(default)]")
        .build_client(false)
        .generate_default_stubs(true)
        .compile_protos(
            &[
                "proto/artifacts/v1/storage.proto",
                "proto/artifacts/v1/artifact.proto",
                "proto/artifacts/v1/build.proto",
                "proto/artifacts/v1/connection.proto",
                "proto/artifacts/v1/store.proto",
                "proto/artifacts/v1/bridge.proto",
            ],
            &["proto"],
        )
}

fn bundle_skills() -> std::io::Result<()> {
    use std::io::Error;
    let root = Path::new(".agents/skills");
    println!("cargo:rerun-if-changed={}", root.display());
    let mut bundles = Vec::new();
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        if !entry.file_type()?.is_dir() {
            continue;
        }
        let dir = entry.path();
        let main = dir.join("SKILL.md");
        if !main.is_file() || main.is_symlink() {
            continue;
        }
        let source = fs::read_to_string(&main)?.replace("\r\n", "\n");
        let (yaml, body) = source
            .strip_prefix("---\n")
            .and_then(|text| text.split_once("\n---\n"))
            .unwrap_or_else(|| panic!("Missing skill frontmatter: {}", main.display()));
        let meta: serde_json::Value =
            serde_yaml_ng::from_str(yaml).unwrap_or_else(|e| panic!("{}: {e}", main.display()));
        if meta["metadata"]["bundled"].as_str() != Some("true") {
            continue;
        }
        let name = dir.file_name().unwrap().to_str().unwrap();
        assert!(
            meta["name"] == name
                && (1..=64).contains(&name.len())
                && name.split('-').all(|part| !part.is_empty()
                    && part
                        .bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit()))
                && meta["description"]
                    .as_str()
                    .is_some_and(|s| !s.trim().is_empty() && s.chars().count() <= 1024)
                && !body.trim().is_empty(),
            "Invalid bundled skill: {name}"
        );
        let mut pending = vec![dir.clone()];
        let mut files = Vec::new();
        let mut bytes = 0;
        while let Some(folder) = pending.pop() {
            for item in fs::read_dir(folder)? {
                let item = item?;
                let path = item.path();
                let kind = item.file_type()?;
                let segment = item.file_name();
                let segment = segment.to_str().unwrap();
                if segment.starts_with('.')
                    || !segment
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
                {
                    return Err(Error::other(format!(
                        "Unsupported skill path: {}",
                        path.display()
                    )));
                }
                if kind.is_dir() {
                    pending.push(path);
                } else if kind.is_file() {
                    bytes += item.metadata()?.len();
                    assert!(
                        files.len() < 512 && bytes <= 16 * 1024 * 1024,
                        "Skill too large: {name}"
                    );
                    let uri = format!(
                        "skill://{}",
                        path.strip_prefix(root)
                            .unwrap()
                            .to_str()
                            .unwrap()
                            .replace('\\', "/")
                    );
                    files.push(format!(
                        "({uri:?}, include_bytes!({:?}) as &[u8])",
                        path.canonicalize()?
                    ));
                } else {
                    return Err(Error::other(format!(
                        "Expected regular skill file: {}",
                        path.display()
                    )));
                }
            }
        }
        files.sort();
        bundles.push(format!(
            "Bundle {{ frontmatter: {:?}, files: &[{}] }}",
            meta.to_string(),
            files.join(",\n")
        ));
    }
    bundles.sort();
    let out = std::env::var_os("OUT_DIR").unwrap();
    fs::write(
        Path::new(&out).join("skills.rs"),
        format!("&[{}]", bundles.join(",\n")),
    )
}
