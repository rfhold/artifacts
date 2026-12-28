#[path = "src/engine.rs"]
mod engine;

use std::{env, fs, path::PathBuf, process::Command};

fn main() {
    for path in [
        "src/engine.rs",
        "guest/Cargo.toml",
        "guest/Cargo.lock",
        "guest/src",
    ] {
        println!("cargo:rerun-if-changed={path}");
    }
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let mut cargo = Command::new(env::var_os("CARGO").unwrap());
    cargo
        .env_remove("CARGO_ENCODED_RUSTFLAGS")
        .args([
            "build",
            "--manifest-path",
            "guest/Cargo.toml",
            "--locked",
            "--release",
        ])
        .args(["--target", "wasm32-unknown-unknown", "--target-dir"])
        .arg(out.join("guest"));
    if cfg!(feature = "compare-boa") {
        cargo
            .env("RUSTFLAGS", r#"--cfg getrandom_backend="custom""#)
            .args(["--no-default-features", "--features", "compare-boa"]);
    }
    assert!(cargo.status().unwrap().success(), "guest build failed");
    let wasm =
        fs::read(out.join("guest/wasm32-unknown-unknown/release/artifacts_guest.wasm")).unwrap();
    let target = env::var("TARGET").unwrap();
    println!("cargo:rustc-env=WORKER_TARGET={target}");
    let module = engine::engine(&target)
        .unwrap()
        .precompile_module(&wasm)
        .unwrap();
    fs::write(out.join("guest.cwasm"), module).unwrap();
}
