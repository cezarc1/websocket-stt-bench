# Rust + `mio`

One thread handles WebSocket connections and a second sends audio to the inference server. Both run their own event loops. See the [benchmark notes](BENCHMARK.md) for results.

## How audio moves through it

Every client socket is read into one [shared 64 KB buffer](src/server.rs). We [check and unmask each audio frame there](src/framing.rs), then copy it into that client's batch. `tungstenite` handles everything else: the handshake, text, pings, closes, split messages and anything malformed.

When the batch is ready, the buffer itself goes to the inference thread and comes back with the result, so nothing is copied or allocated per batch. The buffer keeps [free space in front of the audio](src/audio.rs) for the HTTP head, so the request goes out in one write. If the connection resets, the retry sends the same buffer again.

At 10K connections that's 320 MB/s of copying, down from 960 MB/s when each batch was copied twice more.

Client sockets are read with [a direct system call](src/socket.rs), the only `unsafe` code here. In a process with two threads, glibc's `recv` runs a locked instruction on every call, and that was 6.7% of the CPU samples at 11,000 connections.

If all 2,048 inference connections are busy, a batch fails right away with an error. It doesn't wait for one to free up.
