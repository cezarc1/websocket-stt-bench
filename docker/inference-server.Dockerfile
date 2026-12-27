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
RUN cargo build --locked --release -p stt-inference-server

FROM debian:bookworm-20260421-slim

RUN apt-get update \
  && apt-get install -y --no-install-recommends ca-certificates curl \
  && rm -rf /var/lib/apt/lists/*

COPY --from=build /app/target/release/stt-inference-server /usr/local/bin/stt-inference-server

ENV PORT=9000
# Admin listener (epoch, witness ledger, status); never behind the Service.
ENV ADMIN_PORT=9001
EXPOSE 9000 9001
CMD ["stt-inference-server"]
