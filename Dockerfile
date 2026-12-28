FROM ghcr.io/pgmq/pg18-pgmq@sha256:b13bdbe173273d10001549ac711e8fff81e503b5987c96066e055471f21b2440 AS pgmq
FROM ghcr.io/cloudnative-pg/postgresql:18-system-trixie@sha256:c3c5892ccc22ed7767e3ba27dedfe6befe460d4b2a8aaa4b0371c1041b2dc701 AS cnpg
COPY --from=pgmq /usr/share/postgresql/18/extension/pgmq* /usr/share/postgresql/18/extension/
USER 26:102
RUN set -e; for cmd in check-wal-archive wal-archive wal-restore backup restore backup-list backup-delete; do barman-cloud-$cmd --version; done
ARG REVISION
LABEL org.opencontainers.image.revision=$REVISION
USER 65532:65532

FROM postgres:18-alpine AS postgres
COPY --from=pgmq /usr/share/postgresql/18/extension/pgmq* /usr/local/share/postgresql/extension/

FROM dxflrs/garage:v2.2.0 AS garage
FROM alpine:3.23 AS bootstrap
COPY --from=garage /garage /bin/garage
COPY garage-init.sh /
ENTRYPOINT ["sh", "/garage-init.sh"]

FROM node:24-trixie-slim@sha256:dba4ec110a0d6a2f5c030319586a231e634325e344b80577e25f9cbf303aa6f7 AS node
RUN npm install -g pnpm@11.29.1

FROM node AS solid-v0
WORKDIR /shells/solid-v0
COPY packages/dot /packages/dot
COPY packages/editor /packages/editor
COPY packages/geometry /packages/geometry
COPY packages/pdf /packages/pdf
COPY shells/solid-v0/ .
RUN pnpm install --frozen-lockfile && pnpm build

FROM node AS svelte-v0
WORKDIR /shells/svelte-v0
COPY packages/dot /packages/dot
COPY packages/editor /packages/editor
COPY packages/geometry /packages/geometry
COPY packages/pdf /packages/pdf
COPY shells/svelte-v0/ .
RUN pnpm install --frozen-lockfile && pnpm build

FROM node AS web
WORKDIR /web
COPY shells/bridge/save.mjs /shells/bridge/save.mjs
COPY packages/editor /packages/editor
COPY web/package.json web/pnpm-lock.yaml web/pnpm-workspace.yaml ./
RUN pnpm install --frozen-lockfile
COPY web/ .
RUN pnpm build

FROM rust:1.98-trixie AS server
RUN apt-get update && apt-get install -y --no-install-recommends protobuf-compiler libprotobuf-dev
WORKDIR /app
COPY Cargo.toml Cargo.lock build.rs Dockerfile ./
COPY .agents/skills .agents/skills
COPY proto proto
COPY packages/dot packages/dot
COPY packages/editor packages/editor
COPY packages/geometry packages/geometry
COPY packages/pdf packages/pdf
COPY shells shells
COPY builder builder
COPY runtime runtime
COPY src src
RUN --mount=type=cache,id=artifacts-server-registry,target=/usr/local/cargo/registry,sharing=locked \
    --mount=type=cache,id=artifacts-server-target,target=/app/target,sharing=locked \
    cargo build --locked && cp target/debug/artifacts /artifacts

FROM rust:1.98-trixie AS javascript
RUN apt-get update && apt-get install -y --no-install-recommends clang llvm \
    && rustup target add wasm32-unknown-unknown
WORKDIR /worker
COPY runtime/ .
RUN --mount=type=cache,id=artifacts-js-registry,target=/usr/local/cargo/registry,sharing=locked \
    --mount=type=cache,id=artifacts-js-target,target=/worker/target,sharing=locked \
    cargo build --locked --release -j2 && cp target/release/artifacts-runtime /artifacts-runtime

FROM node AS builder
WORKDIR /app
COPY --from=javascript /artifacts-runtime .
COPY --from=server /artifacts .
COPY --from=solid-v0 /shells/solid-v0 /opt/shells/solid-v0
COPY --from=svelte-v0 /shells/svelte-v0 /opt/shells/svelte-v0
COPY shells/bridge /opt/shells/bridge
COPY builder /opt/builder
COPY migrations migrations
ENTRYPOINT ["./artifacts", "builder"]

FROM builder AS worker-runtime
COPY --from=server /etc/ssl/certs/ca-certificates.crt /etc/ssl/certs/ca-certificates.crt
RUN apt-get update && apt-get install -y --no-install-recommends libcap2-bin \
    && rm -rf /var/lib/apt/lists/* \
    && setcap cap_chown,cap_setuid,cap_setgid,cap_dac_override=ep /app/artifacts
ARG REVISION
LABEL org.opencontainers.image.revision=$REVISION
USER 65532:65532

FROM debian:trixie-slim AS web-server
WORKDIR /app
COPY --from=javascript /artifacts-runtime .
RUN install -d -o 65534 -g 65534 -m 700 /var/lib/artifacts
COPY --from=server /etc/ssl/certs/ca-certificates.crt /etc/ssl/certs/ca-certificates.crt
COPY --from=server /artifacts .
COPY --from=web /web/dist dist
COPY --from=solid-v0 /shells/solid-v0/dist shells/solid-v0
COPY --from=svelte-v0 /shells/svelte-v0/dist shells/svelte-v0
COPY migrations migrations
USER 65534:65534
ENTRYPOINT ["./artifacts"]

FROM web-server AS runtime
ARG REVISION
LABEL org.opencontainers.image.revision=$REVISION
USER 65532:65532
