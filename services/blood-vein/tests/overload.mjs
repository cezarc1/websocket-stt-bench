// Run via just blood-conformance with one model connection, so 100 streams, and
// a 1.5 s model delay. 400 talking clients need six times what that can serve.
import assert from "node:assert/strict";

const [url] = process.argv.slice(2);
const SESSIONS = 400;
const sessions = await Promise.all(
  Array.from({ length: SESSIONS }, async () => {
    const ws = new WebSocket(url);
    const s = { ws, partials: 0, code: null };
    ws.addEventListener("message", () => s.partials++);
    ws.addEventListener("close", (e) => (s.code = e.code));
    await new Promise((r, x) => { ws.addEventListener("open", r); ws.addEventListener("error", x); });
    ws.send('{"type":"start"}');
    return s;
  }),
);
const end = performance.now() + 14_000;
while (performance.now() < end) {
  for (const s of sessions) if (s.code === null) s.ws.send(new Uint8Array(640));
  await Bun.sleep(100);
}
const dropped = sessions.filter((s) => s.code !== null).length;
const counts = sessions.map((s) => s.partials);
const [low, high] = [Math.min(...counts), Math.max(...counts)];
console.log(`overload: ${low} to ${high} partials per client`);
// Everyone waits longer. Nobody is starved so that others can keep their pace.
assert.equal(dropped, 0, `${dropped} clients dropped`);
assert.ok(low >= 1 && high - low <= 2, "streams were not shared fairly");
process.exit(0);
