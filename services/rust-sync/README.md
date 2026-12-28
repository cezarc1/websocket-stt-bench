# Rust + `mio`

One thread handles WebSocket connections and a second sends audio to the inference server. Both run their own event loops. See the [benchmark notes](BENCHMARK.md) for results.

## To do

- [ ] Try skipping the two full-batch copies. Verify correctness with `just conformance rust-sync`, then compare CPU time per frame at the same load and sustained connections on one vCPU.

We [copy each 640-byte frame into a batch](src/session.rs#L154). Once the batch is ready, we [copy it for the inference thread](src/server.rs#L160) and [copy it again into the HTTP request](src/inference/slot.rs#L85).

At 10K connections that's 1,920 bytes copied per frame, or 960 MB/s. Skipping the last two copies would save 640 MB/s of copying. We haven't measured the effect on CPU time, memory bandwidth or capacity.
