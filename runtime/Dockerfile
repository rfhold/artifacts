FROM rust:1.98-trixie AS build
RUN apt-get update && apt-get install -y --no-install-recommends clang llvm \
    && rm -rf /var/lib/apt/lists/* \
    && rustup target add wasm32-unknown-unknown
WORKDIR /worker
COPY Cargo.toml Cargo.lock build.rs ./
COPY guest/Cargo.toml guest/Cargo.lock guest/
COPY guest/src guest/src
COPY src src
RUN cargo build --locked --release -j2

FROM debian:trixie-slim
COPY --from=build /worker/target/release/artifacts-runtime /usr/local/bin/artifacts-runtime
USER 65532:65532
ENTRYPOINT ["/usr/local/bin/artifacts-runtime"]
