import { connect, constants, type ClientHttp2Session, type ClientHttp2Stream } from "node:http2";

import {
  errorMessage,
  parsePrediction,
  type ErrorKind,
  type ErrorStage,
  type Prediction,
} from "./protocol.ts";

export type InferenceRunner = (body: Uint8Array, cpuPasses: number) => Promise<Prediction>;

export interface InferenceErrorDetails {
  readonly stage: ErrorStage;
  readonly kind: ErrorKind;
  readonly message: string;
  readonly inferenceStatus: number | null;
  readonly retryable: boolean;
}

export class InferenceError extends Error implements InferenceErrorDetails {
  public readonly stage: ErrorStage;
  public readonly kind: ErrorKind;
  public readonly inferenceStatus: number | null;
  public readonly retryable: boolean;

  public constructor(details: InferenceErrorDetails) {
    super(details.message);
    this.name = "InferenceError";
    this.stage = details.stage;
    this.kind = details.kind;
    this.inferenceStatus = details.inferenceStatus;
    this.retryable = details.retryable;
  }
}

// Until the peer's SETTINGS arrive, stay under the RFC 9113 recommended minimum.
const DEFAULT_STREAM_LIMIT = 100;
const MAX_RESENDS = 2;
const RESEND_DELAY_MS = 10;
const DRAIN_AFTER_SILENT_TIMEOUTS = 3;

// The pool owns every stream: a stream counts against its connection from request() until its
// own close event or until the connection is retired, whichever comes first. Bun does not close
// streams when the TCP connection drops, so retire() settles them itself. Only real session loss
// retires a connection with calls on it; a suspect one is drained (no new calls, a replacement
// takes its slot, its calls finish or time out on their own) and retired once empty.
interface Conn {
  readonly session: ClientHttp2Session;
  readonly index: number;
  readonly calls: Set<Call>;
  timer: ReturnType<typeof setTimeout>;
  limit: number;
  ready: boolean;
  heardAt: number;
  silentTimeouts: number;
  draining: boolean;
  dead: boolean;
}

/** A fixed set of h2c (prior-knowledge) connections; streams over the peer's limit wait in a FIFO. */
export function createInferenceRunner(
  baseUrl: string,
  timeoutMs: number,
  clients: number,
): InferenceRunner & { queued(): number } {
  const pool = new Pool(new URL(`${baseUrl}/infer`), timeoutMs, clients);
  const run: InferenceRunner = (body, cpuPasses) =>
    new Promise<Prediction>((resolve, reject) => {
      pool.submit(new Call(pool, body, cpuPasses, resolve, reject));
    });
  return Object.assign(run, { queued: () => pool.waiting.size });
}

class Pool {
  public readonly waiting = new Set<Call>();
  public readonly path: string;
  private readonly origin: string;
  private readonly conns: Array<Conn | null>;
  private next = 0;

  public constructor(
    url: URL,
    public readonly timeoutMs: number,
    clients: number,
  ) {
    this.origin = url.origin;
    this.path = url.pathname + url.search;
    this.conns = Array.from({ length: clients }, () => null);
  }

  public submit(call: Call): void {
    const conn = this.pick();
    if (conn === null) {
      this.waiting.add(call);
    } else {
      call.start(conn);
    }
  }

  public dispatch(): void {
    for (const call of this.waiting) {
      const conn = this.pick();
      if (conn === null) {
        return;
      }
      this.waiting.delete(call);
      call.start(conn);
    }
  }

  public retire(conn: Conn, message: string, lastStreamId = -1): void {
    if (conn.dead) {
      return;
    }
    conn.dead = true;
    clearTimeout(conn.timer);
    if (this.conns[conn.index] === conn) {
      this.conns[conn.index] = null;
    }
    const calls = [...conn.calls];
    conn.calls.clear();
    conn.session.destroy();
    for (const call of calls) {
      call.lost(message, lastStreamId);
    }
    this.dispatch();
  }

  public drain(conn: Conn): void {
    if (conn.dead || conn.draining) {
      return;
    }
    conn.draining = true;
    if (this.conns[conn.index] === conn) {
      this.conns[conn.index] = null;
    }
    clearTimeout(conn.timer);
    conn.timer = setTimeout(
      () => this.retire(conn, "inference connection drained"),
      this.timeoutMs,
    );
    this.release(conn);
    this.dispatch();
  }

  public release(conn: Conn): void {
    if (conn.draining && conn.calls.size === 0) {
      this.retire(conn, "inference connection drained");
    }
  }

  private pick(): Conn | null {
    for (let i = 0; i < this.conns.length; i += 1) {
      const index = (this.next + i) % this.conns.length;
      const conn = this.conns[index] ?? this.open(index);
      if (conn.calls.size < conn.limit) {
        this.next = index + 1;
        return conn;
      }
    }
    return null;
  }

  private open(index: number): Conn {
    const session = connect(this.origin);
    const conn: Conn = {
      session,
      index,
      calls: new Set(),
      // SETTINGS already in the socket buffer get one I/O turn to win against a late timer.
      timer: setTimeout(
        () => setImmediate(() => conn.ready || this.drain(conn)),
        this.timeoutMs / 2,
      ),
      limit: DEFAULT_STREAM_LIMIT,
      ready: false,
      heardAt: 0,
      silentTimeouts: 0,
      draining: false,
      dead: false,
    };
    session.on("remoteSettings", (settings) => {
      conn.ready = true;
      if (!conn.draining) {
        clearTimeout(conn.timer);
      }
      conn.limit = settings.maxConcurrentStreams ?? DEFAULT_STREAM_LIMIT;
      this.dispatch();
    });
    session.on("error", (error) => this.retire(conn, errorMessage(error)));
    session.on("close", () => this.retire(conn, "inference connection closed"));
    session.on("goaway", (_code: number, lastStreamId: number) =>
      this.retire(conn, "inference connection received GOAWAY", lastStreamId),
    );
    this.conns[index] = conn;
    return conn;
  }
}

class Call {
  private conn: Conn | null = null;
  private stream: ClientHttp2Stream | null = null;
  private resends = 0;
  private sentAt = 0;
  private settled = false;
  private readonly timer: ReturnType<typeof setTimeout>;

  public constructor(
    private readonly pool: Pool,
    private readonly body: Uint8Array,
    private readonly cpuPasses: number,
    private readonly resolve: (prediction: Prediction) => void,
    private readonly reject: (error: InferenceError) => void,
  ) {
    this.timer = setTimeout(() => this.timeout(), pool.timeoutMs);
  }

  public start(conn: Conn): void {
    if (this.settled) {
      return;
    }
    let request: ClientHttp2Stream;
    try {
      request = conn.session.request({
        ":method": "POST",
        ":path": this.pool.path,
        "x-cpu-passes": String(this.cpuPasses),
        "content-length": String(this.body.byteLength),
      });
    } catch (error) {
      // Never sent, so safe to resend.
      this.pool.retire(conn, errorMessage(error));
      this.resend(errorMessage(error));
      return;
    }
    conn.calls.add(this);
    this.conn = conn;
    this.stream = request;
    this.sentAt = performance.now();
    const heard = (): void => {
      conn.heardAt = performance.now();
      conn.silentTimeouts = 0;
    };
    let status = 0;
    let expected = -1;
    let received = 0;
    const chunks: Buffer[] = [];
    request.on("response", (headers) => {
      heard();
      status = Number(headers[":status"]);
      expected = Number(headers["content-length"] ?? -1);
    });
    request.on("data", (chunk: Buffer) => {
      heard();
      chunks.push(chunk);
      received += chunk.byteLength;
    });
    // Outcomes are decided on close, which also follows every stream error.
    request.on("error", () => {});
    request.on("close", () => {
      if (this.stream !== request) {
        return;
      }
      conn.calls.delete(this);
      this.conn = null;
      this.stream = null;
      const rstCode = request.rstCode ?? 0;
      if (this.settled) {
        // Timed out earlier; the stream only stops counting now.
      } else if (rstCode === constants.NGHTTP2_REFUSED_STREAM) {
        this.resend("inference stream refused");
      } else if (status === 0 || rstCode !== 0 || (expected >= 0 && received !== expected)) {
        this.settle(connectionReset("inference stream closed before a complete response"));
      } else {
        try {
          this.settle(null, parseResponse(status, Buffer.concat(chunks).toString()));
        } catch (error) {
          this.settle(error as InferenceError);
        }
      }
      this.pool.release(conn);
      this.pool.dispatch();
    });
    request.end(this.body);
  }

  /** The connection is gone: streams it never processed (above GOAWAY's last id) are resent. */
  public lost(message: string, lastStreamId: number): void {
    const id = this.stream?.id ?? 0;
    this.conn = null;
    this.stream = null;
    if (this.settled) {
      return;
    }
    if (lastStreamId >= 0 && id > lastStreamId) {
      this.resend(message);
    } else {
      this.settle(connectionReset(message));
    }
  }

  private resend(message: string): void {
    if (this.settled) {
      return;
    }
    if (this.resends >= MAX_RESENDS) {
      this.settle(connectionReset(message));
      return;
    }
    this.resends += 1;
    setTimeout(() => this.settled || this.pool.submit(this), RESEND_DELAY_MS);
  }

  private timeout(): void {
    this.pool.waiting.delete(this);
    const conn = this.conn;
    if (this.stream !== null && !this.stream.closed) {
      this.stream.close(constants.NGHTTP2_CANCEL);
    }
    this.settle(
      new InferenceError({
        stage: "inference_request",
        kind: "timeout",
        message: "The operation timed out.",
        inferenceStatus: null,
        retryable: true,
      }),
    );
    // Drain (never reset) a connection that has been silent since before its last N timeouts.
    if (conn !== null && conn.heardAt < this.sentAt) {
      conn.silentTimeouts += 1;
      if (conn.silentTimeouts >= DRAIN_AFTER_SILENT_TIMEOUTS) {
        this.pool.drain(conn);
      }
    }
  }

  private settle(error: InferenceError | null, prediction?: Prediction): void {
    if (this.settled) {
      return;
    }
    this.settled = true;
    clearTimeout(this.timer);
    if (error === null) {
      this.resolve(prediction as Prediction);
    } else {
      this.reject(error);
    }
  }
}

function parseResponse(status: number, text: string): Prediction {
  if (status < 200 || status >= 300) {
    throw new InferenceError({
      stage: "inference_request",
      kind: classifyStatus(status),
      message: `inference returned status ${status}`,
      inferenceStatus: status,
      retryable: status === 429 || status >= 500,
    });
  }
  try {
    return parsePrediction(JSON.parse(text));
  } catch (error) {
    throw new InferenceError({
      stage: "inference_response_parse",
      kind: "parse_error",
      message: errorMessage(error),
      inferenceStatus: null,
      retryable: false,
    });
  }
}

export function inferenceFailure(error: unknown): InferenceError {
  return error instanceof InferenceError ? error : connectionReset(errorMessage(error));
}

function connectionReset(message: string): InferenceError {
  return new InferenceError({
    stage: "inference_request",
    kind: "connection_reset",
    message,
    inferenceStatus: null,
    retryable: true,
  });
}

function classifyStatus(status: number): ErrorKind {
  if (status === 429) {
    return "http_429";
  }
  return "http_5xx";
}
