import * as v from "valibot";

import { FRAME_BYTES } from "./config.ts";

export { FRAME_BYTES };

export const CLOSE_PROTOCOL_ERROR = 1002;
export const CLOSE_UNSUPPORTED_DATA = 1003;
export const CLOSE_INTERNAL_ERROR = 1011;
export const CLOSE_TRY_AGAIN_LATER = 1013;
export const REASON_NEED_START = "first message must be start";
export const REASON_TEXT_AFTER_START = "expected binary PCM frames after start";
export const REASON_BAD_FRAME_SIZE = "expected 640 byte PCM frame";
export const REASON_SEND_DROPPED = "outbound message dropped";
export const REASON_BACKLOG_EXCEEDED = "gateway overloaded: frame backlog limit exceeded";

export type ErrorStage = "inference_request" | "inference_response_parse";

export type ErrorKind = "timeout" | "http_5xx" | "http_429" | "connection_reset" | "parse_error";

const StartMessageSchema = v.strictObject({
  type: v.literal("start"),
});

export interface Prediction {
  readonly rms: number;
  readonly zero_crossings: number;
  readonly checksum: number;
  readonly samples: number;
  readonly transcript: string;
  readonly audio_bytes: number;
}

export interface ParseResult {
  readonly success: boolean;
}

export interface PartialBuildInput {
  readonly oldestFrameSeq: number;
  readonly newestFrameSeq: number;
  readonly frames: number;
  readonly prediction: Prediction;
  readonly cpuPasses: number;
  readonly modelDelayMs: number;
  readonly flushLatenessMs: number;
}

export interface ErrorBuildInput {
  readonly stage: ErrorStage;
  readonly kind: ErrorKind;
  readonly message: string;
  readonly oldestFrameSeq: number;
  readonly newestFrameSeq: number;
  readonly frames: number;
  readonly audioBytes: number;
  readonly oldestAgeMs: number;
  readonly newestAgeMs: number;
  readonly flushLatenessMs: number;
  readonly inferenceElapsedMs: number | null;
  readonly inflightGatewayBatches: number;
  readonly gatewayBufferFrames: number;
  readonly inferenceStatus: number | null;
  readonly retryable: boolean;
}

export function parseStartMessage(text: string): ParseResult {
  let payload: unknown;
  try {
    payload = JSON.parse(text);
  } catch {
    return { success: false };
  }

  return { success: v.safeParse(StartMessageSchema, payload).success };
}

function isCount(value: unknown, min: number): boolean {
  return Number.isSafeInteger(value) && (value as number) >= min;
}

/** Exactly the six Prediction fields, typed and in range; anything else throws. */
export function parsePrediction(payload: unknown): Prediction {
  const p = payload as Record<string, unknown> | null;
  if (
    typeof p !== "object" ||
    p === null ||
    Object.keys(p).length !== 6 ||
    !Number.isFinite(p.rms) ||
    !isCount(p.zero_crossings, 0) ||
    !isCount(p.checksum, 0) ||
    !isCount(p.samples, 1) ||
    typeof p.transcript !== "string" ||
    !isCount(p.audio_bytes, 1)
  ) {
    throw new TypeError("inference response does not match the prediction schema");
  }
  return p as unknown as Prediction;
}

export function isPcmFrame(message: unknown): boolean {
  return toBytes(message)?.byteLength === FRAME_BYTES;
}

export function toBytes(message: unknown): Uint8Array | null {
  if (typeof message === "string") {
    return null;
  }
  if (message instanceof Uint8Array) {
    return message;
  }
  if (message instanceof ArrayBuffer) {
    return new Uint8Array(message);
  }
  return null;
}

export function buildPartialMessage(input: PartialBuildInput): string {
  return JSON.stringify({
    type: "partial",
    oldest_frame_seq: input.oldestFrameSeq,
    newest_frame_seq: input.newestFrameSeq,
    frames: input.frames,
    rms: input.prediction.rms,
    zero_crossings: input.prediction.zero_crossings,
    checksum: input.prediction.checksum,
    samples: input.prediction.samples,
    transcript: input.prediction.transcript,
    audio_bytes: input.prediction.audio_bytes,
    cpu_passes: input.cpuPasses,
    model_delay_ms: input.modelDelayMs,
    flush_lateness_ms: roundMillis(input.flushLatenessMs),
    inflight_model_jobs: 0,
  });
}

export function buildErrorMessage(input: ErrorBuildInput): string {
  return JSON.stringify({
    type: "error",
    stage: input.stage,
    kind: input.kind,
    message: input.message,
    oldest_frame_seq: input.oldestFrameSeq,
    newest_frame_seq: input.newestFrameSeq,
    frames: input.frames,
    audio_bytes: input.audioBytes,
    oldest_age_ms: roundMillis(input.oldestAgeMs),
    newest_age_ms: roundMillis(input.newestAgeMs),
    flush_lateness_ms: roundMillis(input.flushLatenessMs),
    inference_elapsed_ms:
      input.inferenceElapsedMs === null ? null : roundMillis(input.inferenceElapsedMs),
    inflight_gateway_batches: input.inflightGatewayBatches,
    gateway_buffer_frames: input.gatewayBufferFrames,
    inference_status: input.inferenceStatus,
    retryable: input.retryable,
  });
}

export function roundMillis(value: number): number {
  return Math.round(value * 1000) / 1000;
}

export function errorMessage(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}
