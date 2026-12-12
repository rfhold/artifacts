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
    for shell in ["solid-v0", "svelte-v0"] {
        let mut hash = Sha256::new();
        for path in [
            "builder/compile.mjs",
            "packages/editor",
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
