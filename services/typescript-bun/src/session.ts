import {
  DEFAULT_CPU_PASSES,
  DEFAULT_FLUSH_INTERVAL_MS,
  DEFAULT_FLUSH_PHASE_JITTER_MS,
  DEFAULT_INFERENCE_TIMEOUT_MS,
  DEFAULT_MODEL_DELAY_MS,
  FRAME_MS,
  PARTIAL_CHANNEL_DEPTH,
  type SessionConfig,
  maxBufferedFrames,
} from "./config.ts";
import { inferenceFailure, type InferenceRunner } from "./inference.ts";
import { BoundedOutbox } from "./outbox.ts";
import {
  CLOSE_PROTOCOL_ERROR,
  CLOSE_TRY_AGAIN_LATER,
  CLOSE_UNSUPPORTED_DATA,
  FRAME_BYTES,
  REASON_BACKLOG_EXCEEDED,
  REASON_BAD_FRAME_SIZE,
  REASON_NEED_START,
  REASON_TEXT_AFTER_START,
  buildErrorMessage,
  buildPartialMessage,
  parseStartMessage,
  toBytes,
} from "./protocol.ts";

export interface SocketLike {
  send(message: string): number;
  close(code?: number, reason?: string): void;
  getBufferedAmount?(): number;
}

export interface SttSessionOptions extends Partial<SessionConfig> {
  inference: InferenceRunner;
  timers?: boolean;
}

type TimerHandle = ReturnType<typeof setTimeout>;

interface Batch {
  readonly oldestSeq: number;
  readonly newestSeq: number;
  readonly frames: number;
  readonly oldestReceivedAtMs: number;
  readonly newestReceivedAtMs: number;
  readonly body: Uint8Array;
}

export class SttSession {
  private readonly socket: SocketLike;
  private readonly inference: InferenceRunner;
  private readonly config: SessionConfig;
  private readonly outbox: BoundedOutbox;
  private readonly timers: boolean;
  private readonly maxBufferedFrames: number;
  private readonly batchBytes: number;
  private pcm: Uint8Array;
  private buffered = 0;
  private oldestReceivedAtMs = 0;
  private newestReceivedAtMs = 0;
  private seq = 0;
  private started = false;
  private closed = false;
  private timer: TimerHandle | null = null;
  private nextDueMs = 0;
  private inflight: Promise<void> | null = null;

  public constructor(socket: SocketLike, options: SttSessionOptions) {
    this.socket = socket;
    this.inference = options.inference;
    this.config = {
      cpuPasses: options.cpuPasses ?? DEFAULT_CPU_PASSES,
      modelDelayMs: options.modelDelayMs ?? DEFAULT_MODEL_DELAY_MS,
      flushIntervalMs: Math.max(1, options.flushIntervalMs ?? DEFAULT_FLUSH_INTERVAL_MS),
      flushPhaseJitterMs: options.flushPhaseJitterMs ?? DEFAULT_FLUSH_PHASE_JITTER_MS,
      inferenceTimeoutMs: options.inferenceTimeoutMs ?? DEFAULT_INFERENCE_TIMEOUT_MS,
    };
    this.maxBufferedFrames = maxBufferedFrames(this.config);
    this.batchBytes = Math.ceil(this.config.flushIntervalMs / FRAME_MS) * FRAME_BYTES;
    this.pcm = new Uint8Array(this.batchBytes);
    this.outbox = new BoundedOutbox(socket, PARTIAL_CHANNEL_DEPTH);
    this.timers = options.timers ?? true;
  }

  public handleMessage(message: string | ArrayBuffer | Uint8Array): void {
    if (this.closed) {
      return;
    }

    if (!this.started) {
      if (typeof message !== "string" || !parseStartMessage(message).success) {
        this.closeWith(CLOSE_PROTOCOL_ERROR, REASON_NEED_START);
        return;
      }
      this.started = true;
      if (this.timers) {
        this.startFlushLoop();
      }
      return;
    }

    const bytes = toBytes(message);
    if (bytes === null) {
      this.closeWith(CLOSE_PROTOCOL_ERROR, REASON_TEXT_AFTER_START);
      return;
    }
    if (bytes.byteLength !== FRAME_BYTES) {
      this.closeWith(CLOSE_UNSUPPORTED_DATA, REASON_BAD_FRAME_SIZE);
      return;
    }

    if (this.buffered >= this.maxBufferedFrames) {
      this.closeWith(CLOSE_TRY_AGAIN_LATER, REASON_BACKLOG_EXCEEDED);
      return;
    }
    const offset = this.buffered * FRAME_BYTES;
    if (offset === this.pcm.byteLength) {
      const grown = new Uint8Array(offset * 2);
      grown.set(this.pcm);
      this.pcm = grown;
    }
    this.pcm.set(bytes, offset);
    this.seq += 1;
    this.buffered += 1;
    this.newestReceivedAtMs = performance.now();
    if (this.buffered === 1) {
      this.oldestReceivedAtMs = this.newestReceivedAtMs;
    }
  }

  public drain(): void {
    this.outbox.drain();
  }

  public close(): void {
    this.closed = true;
    if (this.timer !== null) {
      clearTimeout(this.timer);
      this.timer = null;
    }
    this.outbox.close();
  }

  public maxBufferedFramesForTest(): number {
    return this.maxBufferedFrames;
  }

  public bufferedFramesForTest(): number {
    return this.buffered;
  }

  private closeWith(code: number, reason: string): void {
    this.close();
    this.socket.close(code, reason);
  }

  private startFlushLoop(): void {
    this.nextDueMs =
      performance.now() +
      this.config.flushIntervalMs +
      Math.random() * this.config.flushPhaseJitterMs;
    this.scheduleNextFlush();
  }

  private scheduleNextFlush(): void {
    if (this.closed) {
      return;
    }
    this.timer = setTimeout(
      () => {
        const nowMs = performance.now();
        const flushLatenessMs = Math.max(0, nowMs - this.nextDueMs);
        this.nextDueMs += this.config.flushIntervalMs;
        this.scheduleNextFlush();
        void this.flush(flushLatenessMs);
      },
      Math.max(0, this.nextDueMs - performance.now()),
    );
  }

  public flush(flushLatenessMs: number): Promise<void> {
    if (this.inflight !== null || this.buffered === 0 || this.closed) {
      return Promise.resolve();
    }

    const batch: Batch = {
      oldestSeq: this.seq - this.buffered + 1,
      newestSeq: this.seq,
      frames: this.buffered,
      oldestReceivedAtMs: this.oldestReceivedAtMs,
      newestReceivedAtMs: this.newestReceivedAtMs,
      body: this.pcm.subarray(0, this.buffered * FRAME_BYTES),
    };
    // The body stays with the request; the next batch gets a fresh buffer.
    this.pcm = new Uint8Array(this.batchBytes);
    this.buffered = 0;
    const task = this.processBatch(batch, flushLatenessMs).finally(() => {
      if (this.inflight === task) {
        this.inflight = null;
      }
    });
    this.inflight = task;
    return task;
  }

  private async processBatch(batch: Batch, flushLatenessMs: number): Promise<void> {
    const { body } = batch;
    const startedAtMs = performance.now();

    try {
      const prediction = await this.inference(body, this.config.cpuPasses);
      if (!this.closed) {
        await this.outbox.enqueue(
          buildPartialMessage({
            oldestFrameSeq: batch.oldestSeq,
            newestFrameSeq: batch.newestSeq,
            frames: batch.frames,
            prediction,
            cpuPasses: this.config.cpuPasses,
            modelDelayMs: this.config.modelDelayMs,
            flushLatenessMs,
          }),
        );
      }
    } catch (error) {
      if (this.closed) {
        return;
      }
      const details = inferenceFailure(error);
      const nowMs = performance.now();
      await this.outbox.enqueue(
        buildErrorMessage({
          stage: details.stage,
          kind: details.kind,
          message: details.message,
          oldestFrameSeq: batch.oldestSeq,
          newestFrameSeq: batch.newestSeq,
          frames: batch.frames,
          audioBytes: body.byteLength,
          oldestAgeMs: nowMs - batch.oldestReceivedAtMs,
          newestAgeMs: nowMs - batch.newestReceivedAtMs,
          flushLatenessMs,
          inferenceElapsedMs: nowMs - startedAtMs,
          inflightGatewayBatches: 1,
          gatewayBufferFrames: this.buffered,
          inferenceStatus: details.inferenceStatus,
          retryable: details.retryable,
        }),
      );
    }
  }
}
