# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## What this repo is

A comparative benchmark of streaming speech-to-text gateways ("servers under test" in the README) implementing one shared WebSocket protocol. There are thirteen gateway directories under `services/` and fourteen rows in the results, because the Python gateway is built for two interpreters:

- Hand-written event loops: `rust-sync` (two `mio` threads, no async runtime), `ocaml-oxcaml-epoll`, `ocaml-epoll` (the same source on stock OCaml 5.4), `cpp23-uwebsockets`.
- Async runtimes: `rust-axum` (Axum + Tokio), `ocaml-oxcaml` and `ocaml-websocket-async` (OCaml Async), `python-fastapi` (FastAPI on Granian; CPython 3.15.2t free-threading plus a 3.15.2 GIL build of the same code), `typescript-bun`.
- Goroutines, virtual threads and actors: `go-nethttp`, `java-helidon-nima`, `scala-pekko`, `elixir-phoenix` (Phoenix + Bandit, `WebSock` adapter, no channels).
- `services/inference-server/` — shared deterministic compute (Rust + Axum). Every gateway POSTs batched PCM here over HTTP instead of computing inline.
- `loadgen/rust/` — the single Rust load generator, recorder (`stt-record`), offline judge (`stt-eval`) and conformance suite that drive all of them.

Results are in `README.md` (short) and `docs/RESULTS.md` (full); `docs/README.md` indexes the rest, including the research log.

The deterministic STT stub (FNV-1a checksum, RMS, zero crossings, plus a transcript word indexed by checksum) is now centralized: it lives in the shared `crates/stt-stub` crate (`stt_stub::compute_stub`), which the inference server runs and the loadgen/conformance harness reuses to recompute the expected output of every partial; it is the single source of truth for numeric outputs. A Python reimplementation in `services/python-fastapi/app/stub.py::compute_stub` exists *only* for cross-language parity tests under `services/python-fastapi/tests/`; nothing on the runtime path calls it. Numeric divergence between the inference server and that reference impl is a bug.

`AGENTS.md` is the canonical contributor guide; this file covers architecture decisions and gotchas that aren't obvious from the tree.

## Adding a new runtime/language

Adding (or re-measuring) a gateway is a codified, reproducible procedure — do not improvise it. Follow **`docs/RUNTIME_PLAYBOOK.md`** (the agent-executable program: plan → implement to the black-box protocol → `just conformance` → `/simplify` → CI image → cluster deploy → 1-vCPU then 2-vCPU divide-and-conquer ceiling → succinct README + regenerated graph → PR), or invoke the **`add-runtime`** skill (`.claude/skills/add-runtime/`). Capacity sweeps use the tracked harness `scripts/bench/{run_point,ladder,eval_slo}` — the comparability contract (pod shape, timings, SLO gates, confirmed-vs-borderline bracketing) is fixed there and must not be tuned per-runtime. Agents stay autonomous except at the playbook's `[ASK]` gates (plan approval, protocol ambiguity, push/CI/cluster/PR). The Agent Build Log (autonomy/debuggability) is a required deliverable, co-equal with perf/LOC.

## Shared protocol contract

Every service must implement identical behavior at `/ws/stt`:

1. Client sends JSON `{"type":"start"}`.
2. Client streams 16 kHz mono PCM, 20 ms / **640 bytes** per binary frame.
3. Server buffers frames per-connection, flushes every **1000 ms**.
4. The gateway POSTs the concatenated PCM body to the inference server's `/infer` (HTTP/2, `x-cpu-passes` header). The inference server runs the CPU stub (`CPU_PASSES=4` default) and sleeps `MODEL_DELAY_MS` (default 75 ms) to simulate model inference, then returns a JSON envelope including `transcript`, `audio_bytes`, and the four numeric stats. The gateway forwards those fields plus its own timing/sequencing context as a `partial` JSON.
5. The `partial` payload **must** include `oldest_frame_seq`, `newest_frame_seq`, `flush_lateness_ms`, and `inflight_model_jobs` — the load generator depends on these to compute per-frame latency curves.
6. Invalid first messages close with WebSocket code `1002`. Invalid binary frame sizes close with code `1003`. Normal client close should finish promptly and must not require a final drained partial.

When changing the protocol, update every gateway under `services/`, `loadgen/rust/src/protocol.rs`, `loadgen/rust/src/main.rs`, and `loadgen/rust/src/bin/stt-conformance.rs` together.

The runtime-specific marshalling choices are intentional:

- Python uses Pydantic models in `services/python-fastapi/app/protocol.py` (`StartMessage`, `InferResponse`, `PartialMessage`).
- Elixir uses `SttGateway.Protocol.StartMessage` and `SttGateway.Protocol.PartialMessage` structs/helpers with built-in `JSON`.
- Rust uses serde structs in `services/rust-axum/src/protocol.rs` and shared serde models in the loadgen crate.

## Critical invariant: one in-flight inference request per connection

Each gateway bounds itself to **at most one in-flight inference request per WebSocket** so back-pressure shows up as growing oldest-frame latency rather than unbounded task spawning. Skipping this changes what the benchmark measures.

- Rust: the session task holds at most one `inflight` request future, and a tick that finds it set is skipped (`services/rust-axum/src/session.rs::run_session`).
- Python: `SttSession.inflight` guards `_flush_loop` before scheduling `_process_batch` in `services/python-fastapi/app/session.py`.
- Elixir: `busy?` flag in `SttGatewayWeb.SttWebSocket.State` guards `do_flush/3` before starting the compute task.

If you add a new code path that spawns inference work per flush, preserve this guard.

## Versions are pinned, hard

`versions.lock.toml` is the source of truth. `scripts/doctor.sh` enforces exact versions of `just`, `uv`, Rust, Elixir/OTP, and the cargo plugins, and checks that the container-only Python pins agree across `versions.lock.toml`, the pyproject and the image builds.

- The repo ships its own pinned `uv` into `.tools/bin/` via `scripts/ensure-uv.sh` — always invoke uv as `.tools/bin/uv`, never the system one.
- Python is CPython `3.15.2t` (free-threading, image `python-fastapi-ft315`, chart key `pythonFt315`) and `3.15.2` (GIL, image `python-fastapi-gil315`, chart key `pythonGil315`), built from one lock (`services/python-fastapi/{pyproject.toml,uv.lock}`) on the manylinux digest in `[containers.python]` of `versions.lock.toml`. Each image bakes `PY_VERSION_EXPECTED` + `PY_GIL_DISABLED_EXPECTED`, and the app aborts startup unless the interpreter matches both exactly (`services/python-fastapi/app/runtime.py::assert_runtime`). Don't relax that check.
- Python is container-only: there is no local CPython 3.15.2 (the pinned uv only offers 3.15 pre-releases on macOS), so `just python-check` and `just py-lock` run in Docker via `scripts/python-docker.sh`. The separate `analysis/` tooling still runs on a local CPython 3.14.4 (`analysis/pyproject.toml`, root `.python-version`).
- Rust uses edition 2024, `rust-version = "1.95.0"`, exact-version `=` constraints in `Cargo.toml`.
- Cargo workspace lives at the repo root and contains `loadgen/rust`, `services/rust-axum`, and `services/inference-server`.

When bumping a dependency, update `versions.lock.toml`, the relevant lockfile (`uv.lock`, `Cargo.lock`, `mix.lock`), and any version constants embedded in code (e.g. `AXUM_VERSION` / `TOKIO_VERSION` / `REQWEST_VERSION` in `services/rust-axum/src/config.rs`).

## Commands

Always prefer the focused per-language gate while iterating, then `just check` before claiming done.

- `just doctor` — verify toolchain matches `versions.lock.toml`, install pinned uv into `.tools/bin/`.
- `just check` — full gate: doctor + python-check + analysis-check + every other language check.
- `just python-check` — `ruff format --check`, `ruff check`, `ty check`, `pytest` inside the Dockerfile `test` stage, for both 3.15.2t and 3.15.2.
- `just elixir-check` — `mix format --check-formatted`, `mix credo --strict`, `mix dialyzer`, `mix test`.
- `just rust-check` — `cargo fmt --check`, `cargo clippy --workspace --all-targets --all-features --locked -- -D warnings`, `cargo nextest run --workspace --all-features --locked`, `cargo deny check`.
- `just rust-tools` — install pinned `cargo-nextest` and `cargo-deny`. Required before first `rust-check`.
- `just py-lock` — regenerate `services/python-fastapi/uv.lock` with the pinned uv inside the 3.15.2t image (`toolchain` stage).
- `just compose-build` / `just compose-single` / `just compose-multi` — build images, run the `single` (1 CPU / 1 GB) or `multi` (4 CPU / 1 GB) profile.
- `just conformance <server> [<server> ...]` — build and start only the named servers and run black-box protocol conformance from the loadgen image. With no name it lists the servers.
- `just conformance-all` — the same for every server. Slow (a cold build compiles OxCaml, 20-30 min); only needed after changing something every server shares.
- `just bench-ladder SERVICE ws://HOST:PORT/ws/stt` — runs the 50→2000 session ladder (15 s warmup, 90 s measure, 3 repeats), writes paired `*.summary.json` and `*.samples.csv` files.
- `just analyze-results results/initial results/initial/analysis` — analyzes paired raw sample CSV and summary JSON files into CSV, Markdown, and PNG outputs.

Run a single Rust test: `cargo nextest run -p stt-loadgen payload_is_one_pcm_frame --locked`. Run a single Elixir test: `cd services/elixir-phoenix && mix test test/runtime_versions_test.exs`. Run analyzer tests with `just analysis-test`.

## Compose layout

`docker-compose.yml` defines a `single` and a `multi` profile, with one `<gateway>-single` and one `<gateway>-multi` service per gateway (`ocaml-epoll` has only `-single`).

Python ships two free-threaded (CPython 3.15.2t) flavors per profile, plus a `python-fastapi-stock-gil-{single,multi}` CPython 3.15.2 GIL build on port `8003`:
- **stock** = one asyncio loop; free-threading still benefits the in-process `ThreadPoolExecutor` sized by `WORKER_THREADS`.
- **mt** = Granian multi-loop, controlled by `GRANIAN_RUNTIME_THREADS`. This is the headline free-threaded configuration.

Host ports for the `single` profile: `rust-axum` 3001, `rust-sync` 10001, `cpp23-uwebsockets` 1501, `go-nethttp` 6001, `typescript-bun` 7001, `java-helidon-nima` 5001, `scala-pekko` 2501, `elixir-phoenix` 4001, Python stock 8001 / mt 8002 / GIL 8003, `ocaml-oxcaml` 9001, `ocaml-websocket-async` 9101, `ocaml-oxcaml-epoll` 9201, `ocaml-epoll` 9301. The `loadgen` profile mounts `./results` and runs the load generator container; for local benches against host services use `just bench-ladder SERVICE ws://127.0.0.1:<port>/ws/stt`.

## Reliable load-test workflow

Use this sequence when asked to run benchmarks or validate load-test behavior:

1. Run `just check` unless the user explicitly asks for a quick run only.
2. Run `docker compose --profile single --profile multi --profile loadgen build inference-server loadgen <gateway>-<profile>` so the images you will measure are built from the current checkout.
3. Run `just conformance <gateway>` for each server you will measure, before collecting benchmark numbers.
4. Start exactly one profile with `docker compose --profile single up -d --no-build ...` or `docker compose --profile multi up -d --no-build ...`.
5. Run loadgen inside the Compose network with service DNS names, not host ports. Example: `ws://rust-axum-single:3000/ws/stt`.
6. Write every summary through `tee` and every raw sample CSV through `--samples-out` into `results/initial/` or another named subdirectory.
7. Tear down the active profile with `docker compose --profile <profile> down`.
8. Verify `docker ps` has no leftover `websocket-stt-bench-*` containers.

Do not run `single` and `multi` at the same time. They bind the same host ports. Start one, measure it, tear it down, then start the other.

The standard smoke point is:

- Rust and Elixir: `--sessions 50 --warmup-secs 5 --measure-secs 15 --repeat 1`.
- Python: start with `--sessions 10 --warmup-secs 3 --measure-secs 10 --repeat 1`. The first exploratory 50-session Python runs either saturated badly or stalled before producing JSON, so do not treat Python 50-session smoke as reliable until the server/loadgen behavior is revisited.

Name result files with all workload parameters: `<service>-<sessions>s-<warmup>w-<measure>m-r<repeat>.summary.json` and `<service>-<sessions>s-<warmup>w-<measure>m-r<repeat>.samples.csv`. Examples:

- `results/initial/rust-axum-single-50s-5w-15m-r1.summary.json`
- `results/initial/rust-axum-single-50s-5w-15m-r1.samples.csv`
- `results/initial/python-fastapi-mt-multi-10s-3w-10m-r1.summary.json`

Loadgen applies a 5 s connect timeout, 5 s send timeout, 5 s close grace, and 15 s whole-session grace by default. Output JSON includes `.timeouts.connect`, `.timeouts.send`, `.timeouts.close`, and `.timeouts.session`. If a loadgen run still does not return after the measured window plus the close/session grace, stop only the loadgen container with `docker rm -f <container>`, delete any empty JSON file, and report that point as failed to complete or saturated. Do not silently rerun at a different concurrency without saying why.

For summaries, report at least `sessions`, `partials`, `protocol_errors`, p99 newest-frame latency, p99 oldest-frame latency, and p99 flush lateness. This command gives a compact table:

```sh
for f in results/initial/*.summary.json results/initial/*.json; do
  [ -e "$f" ] || continue
  printf '%s ' "$(basename "$f")"
  jq -r '[.sessions,.partials,.protocol_errors,.timeouts.connect,.timeouts.send,.timeouts.close,.timeouts.session,.newest_frame_to_partial_latency.p99_ms,.oldest_frame_to_partial_latency.p99_ms,.flush_lateness.p99_ms] | @tsv' "$f"
done
```

## Load generator output

`loadgen/rust/src/main.rs` keeps a per-session `Vec<Instant>` indexed by sequence number, then on each typed `PartialMessage` looks up both `oldest_frame_seq` and `newest_frame_seq` to record two HDR histograms. This is why the server protocol must always emit both seq numbers — single-seq partials would break the oldest-frame latency curve. Output JSON contains P50/P95/P99/P999/max for `newest_frame_to_partial_latency`, `oldest_frame_to_partial_latency`, and `flush_lateness`, plus aggregate `protocol_errors` and timeout counters. When `--samples-out` is set, raw measured partial rows are also written to CSV and should be treated as the analysis source of truth.

## Conventions you'll likely trip over

- **Don't commit** `.tools/`, `target/`, `.venv/`, `_build/`, `deps/`, `results/` outputs, logs, dumps, `__pycache__/` (`.gitignore` covers them).
- Rust: snake_case modules/functions/fields, `cargo clippy -- -D warnings` is treated as the formatter for logic.
- Python: Ruff with 100-char line length, `target-version = "py315"` (ruff 0.15.12 supports it but prints a preview-support warning), lint set defaults + `I,UP,B,SIM,ASYNC,RUF,PERF,C4,PIE,RET,LOG,G,FA` (`services/python-fastapi/pyproject.toml`). Type-check with `ty`, not mypy.
- Elixir: `SttGateway.*` namespace; Credo runs in `--strict` mode; Dialyzer is part of the gate, so add `@spec` for new public functions.
