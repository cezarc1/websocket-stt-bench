// Run via just blood-conformance. The simulator answers after 1.5 s, so every
// session below has a request open at the same time.
import assert from "node:assert/strict";

const [url, admin] = process.argv.slice(2);
const START = '{"type":"start"}';
const frame = (n) => new Uint8Array(640).fill(n);

function open(id) {
  const ws = new WebSocket(url);
  const s = { ws, id, partials: [], code: null };
  ws.addEventListener("message", (e) => s.partials.push(JSON.parse(e.data)));
  s.closed = new Promise((r) => ws.addEventListener("close", (e) => r((s.code = e.code))));
  s.opened = new Promise((r, x) => {
    ws.addEventListener("open", () => r(s));
    ws.addEventListener("error", () => x(new Error(`session ${id} failed to connect`)));
  });
  return s;
}
async function openMany(n) {
  const all = [];
  for (let i = 0; i < n; i += 50) {
    const batch = Array.from({ length: Math.min(50, n - i) }, (_, k) => open(i + k));
    all.push(...(await Promise.all(batch.map((s) => s.opened))));
  }
  return all;
}
async function until(what, ok, ms = 8000) {
  const end = performance.now() + ms;
  while (!(await ok())) {
    if (performance.now() > end) throw new Error(`timed out: ${what}`);
    await Bun.sleep(20);
  }
}
const inflight = async () => (await (await fetch(admin + "/admin/status")).json()).inflight;
const failures = [];
async function check(name, run) {
  try {
    await run();
    console.log(`${name} ... ok`);
  } catch (e) {
    failures.push(name);
    console.log(`${name} ... FAILED: ${e.message}`);
  }
}

// The simulator allows 200 streams per HTTP/2 connection. A busy server has to
// wait or use another connection, not drop the client.
await check("600 requests open at once", async () => {
  const all = await openMany(600);
  for (const s of all) { s.ws.send(START); s.ws.send(frame(s.id % 251)); }
  await until("a partial for every session", () => all.every((s) => s.partials.length || s.code !== null));
  const lost = all.filter((s) => s.code !== null);
  assert.equal(lost.length, 0, `${lost.length} sessions closed, first code ${lost[0]?.code}`);
  for (const s of all) s.ws.close(1000);
  await Promise.all(all.map((s) => s.closed));
});

// One client leaving must not disturb requests that belong to the others.
await check("180 clients leave during inference", async () => {
  const stay = await openMany(10);
  for (let round = 0; round < 3; round++) {
    const leave = await openMany(180);
    for (const s of [...stay, ...leave]) {
      if (s.partials.length === 0 && round === 0 || !stay.includes(s)) s.ws.send(START);
      s.ws.send(frame(s.id % 251));
    }
    await until("requests open", async () => (await inflight()) >= 150);
    for (const s of leave) s.ws.close(1000);
    const want = round + 1;
    await until("partials for the rest", () => stay.every((s) => s.partials.length >= want || s.code !== null));
    const lost = stay.filter((s) => s.code !== null);
    assert.equal(lost.length, 0, `round ${want}: ${lost.length} of 10 lost, code ${lost[0]?.code}`);
  }
  for (const s of stay) s.ws.close(1000);
});

// Closing a socket with unread audio makes the kernel send RST, which can
// destroy the close frame before the client reads it.
await check("close code survives a client that keeps sending", async () => {
  for (let i = 0; i < 40; i++) {
    const s = await open(i).opened;
    s.ws.send(START);
    s.ws.send(new Uint8Array(641));
    for (let k = 0; k < 400 && s.code === null; k++) {
      s.ws.send(frame(1));
      if (k % 20 === 0) await Bun.sleep(1);
    }
    assert.equal(await s.closed, 1003, `attempt ${i}`);
  }
});

// Missing one flush leaves over 2 s of audio for the next request. It is well
// inside the 10 s a session may queue, so it has to be answered.
await check("a 3 s backlog is sent as one request", async () => {
  const s = await open(7).opened;
  s.ws.send(START);
  s.ws.send(frame(7));
  await until("the first request", async () => (await inflight()) >= 1);
  for (let k = 0; k < 150; k++) s.ws.send(frame(k));
  await until("two partials", () => s.partials.length >= 2 || s.code !== null);
  assert.equal(s.code, null, `closed with ${s.code}`);
  assert.deepEqual([s.partials[1].oldest_frame_seq, s.partials[1].newest_frame_seq], [2, 151]);
  s.ws.close(1000);
});

if (failures.length) process.exit(1);
