import { afterAll, describe, expect, test } from "bun:test";
import { constants, createServer, type ServerHttp2Stream } from "node:http2";
import { createServer as createTcpServer, connect, type AddressInfo, type Socket } from "node:net";

import { createInferenceRunner, InferenceError } from "../src/inference.ts";

const STREAM_LIMIT = 20;
const prediction = (bytes: number) => ({
  rms: 1.5,
  zero_crossings: 2,
  checksum: 3,
  samples: bytes / 2,
  transcript: "now",
  audio_bytes: bytes,
});

let active = 0;
let maxActive = 0;
let arrived = 0;
let lastPath = "";
const sessions = new Set<unknown>();
type Handler = (stream: ServerHttp2Stream, body: Buffer, passes: string) => void;
let handler: Handler = (stream, body) => {
  setTimeout(() => {
    stream.respond({ ":status": 200 });
    stream.end(JSON.stringify(prediction(body.byteLength)));
  }, 5);
};

const server = createServer({ settings: { maxConcurrentStreams: STREAM_LIMIT } });
server.on("stream", (stream: ServerHttp2Stream, headers) => {
  sessions.add(stream.session);
  arrived += 1;
  lastPath = String(headers[":path"]);
  active += 1;
  maxActive = Math.max(maxActive, active);
  stream.on("close", () => {
    active -= 1;
  });
  const chunks: Buffer[] = [];
  stream.on("data", (chunk: Buffer) => chunks.push(chunk));
  stream.on("end", () =>
    handler(stream, Buffer.concat(chunks), String(headers["x-cpu-passes"] ?? "")),
  );
});
await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
const url = `http://127.0.0.1:${(server.address() as AddressInfo).port}`;

afterAll(() => {
  server.close();
});

const ok = respond(200, JSON.stringify(prediction(640)));
const hold: Handler = () => {};
const frame = () => new Uint8Array(640);
const kindOf = (p: Promise<unknown>) =>
  p.then(
    () => "ok",
    (error: InferenceError) => error.kind,
  );

const REFUSING_PEER = `
const h2 = require("node:http2");
let streams = 0;
const srv = h2.createServer();
srv.on("session", (session) => session.on("error", () => {}));
srv.on("stream", (st) => {
  streams += 1;
  st.on("error", () => {});
  st.close(h2.constants.NGHTTP2_REFUSED_STREAM);
});
srv.listen(0, "127.0.0.1", () => console.log(srv.address().port));
process.on("SIGTERM", () => { process.stdout.write(String(streams)); process.exit(0); });
`;

/** A TCP relay to the test server whose connections can be cut without any HTTP/2 goodbye. */
async function relay(silent = false) {
  const sockets = new Set<Socket>();
  const state = { silent };
  const tcp = createTcpServer((client) => {
    sockets.add(client);
    client.on("error", () => {});
    if (state.silent) {
      return;
    }
    const upstream = connect((server.address() as AddressInfo).port, "127.0.0.1");
    sockets.add(upstream);
    upstream.on("error", () => {});
    client.pipe(upstream).pipe(client);
  });
  await new Promise<void>((resolve) => tcp.listen(0, "127.0.0.1", resolve));
  return {
    url: `http://127.0.0.1:${(tcp.address() as AddressInfo).port}`,
    state,
    cut: () => {
      for (const socket of sockets) {
        socket.destroy();
      }
      sockets.clear();
    },
    close: () => tcp.close(),
  };
}

/** Polls instead of sleeping a fixed time, so a loaded CI machine only makes it slower. */
async function until(condition: () => boolean): Promise<void> {
  while (!condition()) {
    // biome-ignore lint/performance/noAwaitInLoops: polling
    await Bun.sleep(5); // oxlint-disable-line no-await-in-loop
  }
}

function respond(status: number, body: string): Handler {
  return (stream) => {
    if (stream.closed) {
      return;
    }
    stream.respond({ ":status": status });
    stream.end(body);
  };
}

describe("h2c inference client", () => {
  test("multiplexes many 32 KB POSTs over a fixed set of sessions within the peer's stream limit", async () => {
    const run = createInferenceRunner(url, 2000, 2);
    const backing = new Uint8Array(64_000).fill(7);
    const body = backing.subarray(640, 640 + 32_000);
    // Warm up so the peer's SETTINGS (stream limit) have arrived before the burst.
    await Promise.all([run(body, 4), run(body, 4)]);
    sessions.clear();
    maxActive = 0;

    for (let round = 0; round < 3; round += 1) {
      // biome-ignore lint/performance/noAwaitInLoops: rounds reuse the same sessions
      const results = await Promise.all(Array.from({ length: 300 }, () => run(body, 4))); // oxlint-disable-line no-await-in-loop
      expect(results.every((r) => r.audio_bytes === 32_000)).toBe(true);
    }

    expect(sessions.size).toBe(2);
    expect(maxActive).toBeLessThanOrEqual(2 * STREAM_LIMIT);
  });

  test("sends the cpu passes header", async () => {
    let seen = "";
    handler = (stream, body, passes) => {
      seen = passes;
      respond(200, JSON.stringify(prediction(body.byteLength)))(stream, body, passes);
    };
    await createInferenceRunner(url, 2000, 1)(new Uint8Array(640), 7);
    expect(seen).toBe("7");
  });

  test.each([
    [503, "http_5xx", true],
    [429, "http_429", true],
  ])("maps status %d to %s", async (status, kind, retryable) => {
    handler = respond(status, "busy");
    await expect(createInferenceRunner(url, 2000, 1)(new Uint8Array(640), 4)).rejects.toMatchObject(
      {
        constructor: InferenceError,
        stage: "inference_request",
        kind,
        inferenceStatus: status,
        retryable,
      },
    );
  });

  test.each([
    ["malformed JSON", "{"],
    ["missing fields", JSON.stringify({ transcript: "missing numeric fields" })],
    ["an extra field", JSON.stringify({ ...prediction(640), extra: 1 })],
    ["a negative count", JSON.stringify({ ...prediction(640), checksum: -1 })],
  ])("reports %s as a parse error with null inference_status", async (_label, body) => {
    handler = respond(200, body);
    await expect(createInferenceRunner(url, 2000, 1)(new Uint8Array(640), 4)).rejects.toMatchObject(
      {
        constructor: InferenceError,
        stage: "inference_response_parse",
        kind: "parse_error",
        inferenceStatus: null,
        retryable: false,
      },
    );
  });

  test("times out a response that misses the deadline, then serves the next request", async () => {
    handler = (stream, body) => {
      stream.respond({ ":status": 200 });
      stream.write('{"rms":');
      setTimeout(() => {
        if (!stream.closed) {
          stream.end(JSON.stringify(prediction(body.byteLength)).slice(7));
        }
      }, 200);
    };
    const run = createInferenceRunner(url, 50, 1);
    await expect(run(new Uint8Array(640), 4)).rejects.toMatchObject({
      constructor: InferenceError,
      stage: "inference_request",
      kind: "timeout",
      retryable: true,
    });

    handler = respond(200, JSON.stringify(prediction(640)));
    expect((await run(new Uint8Array(640), 4)).audio_bytes).toBe(640);
  });

  test("reports a dropped session as connection_reset and reconnects for the next request", async () => {
    handler = (stream) => stream.session?.destroy();
    const run = createInferenceRunner(url, 2000, 1);
    await expect(run(new Uint8Array(640), 4)).rejects.toMatchObject({
      constructor: InferenceError,
      stage: "inference_request",
      kind: "connection_reset",
      retryable: true,
    });

    handler = respond(200, JSON.stringify(prediction(640)));
    expect((await run(new Uint8Array(640), 4)).audio_bytes).toBe(640);
  });

  test("reports a refused connection as connection_reset", async () => {
    await expect(
      createInferenceRunner("http://127.0.0.1:9", 2000, 1)(new Uint8Array(640), 4),
    ).rejects.toMatchObject({ constructor: InferenceError, kind: "connection_reset" });
  });

  test("a TCP cut with streams in flight settles them all at once and the next batch reconnects", async () => {
    const link = await relay();
    // A timeout far beyond the test's own limit: only the cut can settle these calls.
    const run = createInferenceRunner(link.url, 60_000, 1);
    handler = ok;
    await run(frame(), 4);
    handler = hold;
    const before = arrived;
    const inFlight = Array.from({ length: STREAM_LIMIT }, () => kindOf(run(frame(), 4)));
    await until(() => arrived - before === STREAM_LIMIT);

    link.cut();
    expect(await Promise.all(inFlight)).toEqual(Array(STREAM_LIMIT).fill("connection_reset"));

    handler = ok;
    expect(await Promise.all(Array.from({ length: 150 }, () => kindOf(run(frame(), 4))))).toEqual(
      Array(150).fill("ok"),
    );
    link.close();
  });

  test("a peer that vanishes mid-response is a prompt connection_reset", async () => {
    const link = await relay();
    handler = (stream) => {
      stream.respond({ ":status": 200 });
      stream.write('{"rms":');
      setTimeout(link.cut, 10);
    };
    expect(await kindOf(createInferenceRunner(link.url, 60_000, 1)(frame(), 4))).toBe(
      "connection_reset",
    );
    link.close();
  });

  test.each([
    ["CANCEL", constants.NGHTTP2_CANCEL],
    ["INTERNAL_ERROR", constants.NGHTTP2_INTERNAL_ERROR],
  ])("a body cut off by RST_STREAM %s after a 200 is connection_reset", async (_name, code) => {
    handler = (stream) => {
      stream.respond({ ":status": 200, "content-length": "90" });
      stream.write('{"rms":');
      setTimeout(() => stream.close(code), 10);
    };
    await expect(createInferenceRunner(url, 2000, 1)(frame(), 4)).rejects.toMatchObject({
      constructor: InferenceError,
      stage: "inference_request",
      kind: "connection_reset",
      retryable: true,
    });
  });

  test("GOAWAY with streams in flight resets them without resending, then reconnects", async () => {
    let held: ServerHttp2Stream[] = [];
    handler = (stream) => {
      held.push(stream);
      if (held.length === 3) {
        stream.session?.goaway(constants.NGHTTP2_NO_ERROR, held[2]?.id);
      }
    };
    const run = createInferenceRunner(url, 2000, 1);
    const before = arrived;
    expect(await Promise.all([1, 2, 3].map(() => kindOf(run(frame(), 4))))).toEqual(
      Array(3).fill("connection_reset"),
    );
    expect(arrived - before).toBe(3);
    held = [];
    handler = ok;
    expect(await kindOf(run(frame(), 4))).toBe("ok");
  });

  // Bun's own HTTP/2 server sends REFUSED_STREAM as code 0, so this needs nghttp2 (Node).
  test.skipIf(Bun.which("node") === null)(
    "a peer that always refuses streams gets at most two resends",
    async () => {
      const peer = Bun.spawn(["node", "-e", REFUSING_PEER], { stdout: "pipe" });
      const reader = peer.stdout.getReader();
      const port = new TextDecoder().decode((await reader.read()).value).trim();
      const run = createInferenceRunner(`http://127.0.0.1:${port}`, 60_000, 1);
      expect(await kindOf(run(frame(), 4))).toBe("connection_reset");
      peer.kill();
      expect(Number(new TextDecoder().decode((await reader.read()).value))).toBe(3);
    },
  );

  test("a silent peer is drained at the SETTINGS deadline, its call times out, and a replacement serves the next", async () => {
    const link = await relay(true);
    const run = createInferenceRunner(link.url, 400, 1);
    expect(await kindOf(run(frame(), 4))).toBe("timeout");
    link.state.silent = false;
    handler = ok;
    expect(await kindOf(run(frame(), 4))).toBe("ok");
    link.cut();
    link.close();
  });

  test("a busy event loop during the handshake resets nothing", async () => {
    handler = ok;
    const run = createInferenceRunner(url, 2000, 4);
    const calls = Array.from({ length: 40 }, () => kindOf(run(frame(), 4)));
    const end = performance.now() + 1100; // past the 1 s SETTINGS deadline
    while (performance.now() < end) {
      // spin: SETTINGS and the deadline become ready on the same loop turn
    }
    expect(await Promise.all(calls)).toEqual(Array(40).fill("ok"));
  });

  test("a slow peer yields timeouts only for the calls it misses, never resets", async () => {
    // passes=1 is answered after 150 ms, passes=2 never; the client times out at 300 ms.
    handler = (stream, body, passes) => {
      if (passes === "1") {
        setTimeout(() => respond(200, JSON.stringify(prediction(640)))(stream, body, passes), 150);
      }
    };
    const run = createInferenceRunner(url, 300, 1);
    const calls: Array<Promise<string>> = [];
    for (let batch = 0; batch < 3; batch += 1) {
      for (let i = 0; i < 6; i += 1) {
        calls.push(kindOf(run(frame(), 1 + (i % 2))));
      }
      // biome-ignore lint/performance/noAwaitInLoops: batches are spaced like flush bursts
      await Bun.sleep(100); // oxlint-disable-line no-await-in-loop
    }
    const kinds = await Promise.all(calls);
    expect(kinds).toEqual(kinds.map((_, i) => (i % 2 === 0 ? "ok" : "timeout")));
  });

  test("a black-holed connection is drained: stuck calls time out, new calls use a replacement", async () => {
    handler = ok;
    const run = createInferenceRunner(url, 300, 1);
    await run(frame(), 4);
    handler = hold;
    const stuck = [1, 2, 3].map(() => kindOf(run(frame(), 4)));
    await Bun.sleep(50);
    const late = kindOf(run(frame(), 4));
    expect(await Promise.all(stuck)).toEqual(["timeout", "timeout", "timeout"]);
    handler = ok;
    expect(await kindOf(run(frame(), 4))).toBe("ok");
    expect(await late).toBe("timeout");
  });

  test.skipIf(Bun.which("node") === null)(
    "a call that times out while a resend is pending is not sent or queued again",
    async () => {
      const peer = Bun.spawn(["node", "-e", REFUSING_PEER], { stdout: "pipe" });
      const reader = peer.stdout.getReader();
      const port = new TextDecoder().decode((await reader.read()).value).trim();
      const run = createInferenceRunner(`http://127.0.0.1:${port}`, 60_000, 1);
      expect(await kindOf(run(frame(), 4))).toBe("connection_reset"); // connected, 3 streams
      const fast = createInferenceRunner(`http://127.0.0.1:${port}`, 8, 1);
      expect(await kindOf(fast(frame(), 4))).toBe("timeout");
      await Bun.sleep(100);
      expect(fast.queued()).toBe(0);
      peer.kill();
      // 3 streams for the first call; the timed-out one got at most its first send and one resend.
      expect(Number(new TextDecoder().decode((await reader.read()).value))).toBeLessThanOrEqual(5);
    },
  );

  test("timed-out waiters leave the queue and every call reports timeout", async () => {
    handler = ok;
    const run = createInferenceRunner(url, 50, 1);
    await run(frame(), 4);
    handler = hold;
    const calls = Array.from({ length: STREAM_LIMIT + 30 }, () => kindOf(run(frame(), 4)));
    expect(run.queued()).toBe(30);
    expect(await Promise.all(calls)).toEqual(Array(STREAM_LIMIT + 30).fill("timeout"));
    expect(run.queued()).toBe(0);
  });

  test("keeps a path prefix from the inference URL", async () => {
    handler = ok;
    await createInferenceRunner(`${url}/v1`, 2000, 1)(frame(), 4);
    expect(lastPath).toBe("/v1/infer");
  });
});
