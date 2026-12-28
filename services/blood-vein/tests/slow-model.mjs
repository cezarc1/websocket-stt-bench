// Run via just blood-conformance with a private simulator and a 1.5 s model delay.
import assert from "node:assert/strict";

const [url, admin] = process.argv.slice(2);
const ws = new WebSocket(url);
const next = (event) => new Promise((resolve) => ws.addEventListener(event, resolve, { once: true }));

async function waitForInference() {
  while (true) {
    const status = await (await fetch(admin + "/admin/status")).json();
    if (status.inflight === 1) return;
    await Bun.sleep(20);
  }
}

await next("open");
ws.send('{"type":"start"}');
ws.send(new Uint8Array(640).fill(1));
await waitForInference();
ws.send(new Uint8Array(640).fill(2));
for (const seq of [1, 2]) {
  const msg = JSON.parse((await next("message")).data);
  assert.equal(msg.oldest_frame_seq, seq);
  assert.equal(msg.newest_frame_seq, seq);
  assert.equal(msg.inflight_model_jobs, 1);
}

// Compare arrival and completion on the simulator's own clock. Two ordered
// partials alone wouldn't tell us if the gateway had submitted overlapping jobs.
// Offsets from crates/stt-stub/src/ledger.rs (header followed by 48-byte records).
const ledger = Buffer.from(await (await fetch(admin + "/admin/ledger")).arrayBuffer());
assert.equal(ledger.toString("ascii", 0, 8), "STTLED01");
assert.equal(ledger.readBigUInt64LE(8), 2n);
const first = 40;
const second = first + 48;
const done = ledger.readBigUInt64LE(first) + BigInt(ledger.readUInt32LE(first + 20));
assert.ok(ledger.readUInt32LE(first + 20) > 1_000_000, "model must span a flush tick");
assert.ok(ledger.readBigUInt64LE(second) >= done, "overlapping inference requests");

ws.send(new Uint8Array(640).fill(3));
await waitForInference();
const closing = next("close");
const start = performance.now();
ws.close(1000);
assert.equal((await closing).code, 1000);
assert.ok(performance.now() - start < 1000, "close waited for inference");
console.log("Slow model OK. No overlapping requests, prompt close during inference.");
