# syntax=docker/dockerfile:1.7
# Development only: incremental Linux debug builds, no credentials or host mounts.
FROM rust:1.94.0-bookworm AS builder
ENV RUSTUP_TOOLCHAIN=1.94.0
WORKDIR /workspace
COPY Cargo.toml Cargo.lock rust-toolchain.toml ./
COPY tools ./tools
COPY backend ./backend
COPY proto ./proto
COPY dev/fixtures/task-source ./dev/fixtures/task-source
COPY dev/fixtures/task-quality ./dev/fixtures/task-quality
RUN rustc --edition=2024 tools/bootstrap/src/bin/image-build.rs -o /usr/local/bin/image-build
ARG COMPONENT
RUN --mount=type=secret,id=local-build-ca \
    --mount=type=cache,id=ayni-live-registry,target=/usr/local/cargo/registry \
    --mount=type=cache,id=ayni-live-git,target=/usr/local/cargo/git \
    --mount=type=cache,id=ayni-live-target,target=/workspace/target \
    if [ -f /run/secrets/local-build-ca ]; then \
      cat /etc/ssl/certs/ca-certificates.crt /run/secrets/local-build-ca > /tmp/ayni-ca-bundle && \
      export SSL_CERT_FILE=/tmp/ayni-ca-bundle CARGO_HTTP_CAINFO=/tmp/ayni-ca-bundle; \
    fi && /usr/local/bin/image-build live && rm -f /tmp/ayni-ca-bundle
FROM debian:bookworm-slim AS runtime
RUN apt-get update && apt-get install --no-install-recommends --yes ca-certificates git \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --system --uid 10001 --no-create-home orchestrator
USER 10001
COPY --from=builder /output/ /usr/local/bin/
# Direct entrypoints preserve the session-worker arguments used by supervisors.
FROM runtime AS control-plane
ENTRYPOINT ["/usr/local/bin/ayni-orchestrator-control-plane"]
FROM runtime AS conversation-supervisor
ENTRYPOINT ["/usr/local/bin/ayni-orchestrator-conversation-supervisor"]
