FROM rust:1.95.0-bookworm AS build

WORKDIR /app

COPY rust-toolchain.toml Cargo.toml Cargo.lock deny.toml ./
# Shared stt-stub crate (workspace member; inference-server and loadgen depend on it).
COPY crates/stt-stub crates/stt-stub
COPY services/inference-server/Cargo.toml services/inference-server/Cargo.toml
COPY services/rust-axum/Cargo.toml services/rust-axum/Cargo.toml
COPY loadgen/rust/Cargo.toml loadgen/rust/Cargo.toml
COPY services/rust-sync/Cargo.toml services/rust-sync/Cargo.toml
COPY services/inference-server/src services/inference-server/src
COPY services/rust-axum/src services/rust-axum/src
COPY loadgen/rust/src loadgen/rust/src
RUN cargo fetch --locked
# Recorded in every attempt's run.json (recorder.git_sha); pass
# --build-arg STT_GIT_SHA=$(git rev-parse HEAD). Empty = "unknown".
ARG STT_GIT_SHA=""
ENV STT_GIT_SHA=${STT_GIT_SHA}
RUN cargo build --locked --release -p stt-loadgen --bins

FROM debian:bookworm-20260421-slim

RUN apt-get update \
  && apt-get install -y --no-install-recommends ca-certificates \
  && rm -rf /var/lib/apt/lists/*

COPY --from=build /app/target/release/stt-loadgen /usr/local/bin/stt-loadgen
COPY --from=build /app/target/release/stt-conformance /usr/local/bin/stt-conformance
COPY --from=build /app/target/release/stt-inferbench /usr/local/bin/stt-inferbench
# Harness v2 (docs/HARNESS_ARTIFACT_CONTRACT.md): recorder, offline judge and
# the reference gateway. The cluster runner (scripts/bench/homelab/
# cluster_attempt.py) runs stt-record and streams the attempt out with tar+gzip,
# both part of the base image.
COPY --from=build /app/target/release/stt-record /usr/local/bin/stt-record
COPY --from=build /app/target/release/stt-eval /usr/local/bin/stt-eval
COPY --from=build /app/target/release/stt-refgw /usr/local/bin/stt-refgw

ENTRYPOINT ["stt-loadgen"]
