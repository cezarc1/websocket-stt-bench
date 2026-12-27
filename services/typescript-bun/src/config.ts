export const FRAME_BYTES = 640;
export const PARTIAL_CHANNEL_DEPTH = 4;

export const DEFAULT_CPU_PASSES = 4;
export const DEFAULT_MODEL_DELAY_MS = 75;
export const DEFAULT_FLUSH_INTERVAL_MS = 1000;
export const DEFAULT_FLUSH_PHASE_JITTER_MS = 0;
export const DEFAULT_INFERENCE_URL = "http://inference-server:9000";
export const DEFAULT_INFERENCE_TIMEOUT_MS = 2000;
export const DEFAULT_INFERENCE_HTTP_CLIENTS = 32;
const MAX_INFERENCE_HTTP_CLIENTS = 1024;
export const DEFAULT_PORT = 7000;

const TRAILING_SLASHES = /\/+$/;
const DIGITS = /^\d+$/;

export interface SessionConfig {
  readonly cpuPasses: number;
  readonly modelDelayMs: number;
  readonly flushIntervalMs: number;
  readonly flushPhaseJitterMs: number;
  readonly inferenceTimeoutMs: number;
}

export interface AppConfig extends SessionConfig {
  readonly inferenceUrl: string;
  readonly inferenceHttpClients: number;
  readonly port: number;
}

export const FRAME_MS = 20;

/** Backlog cap: twice the longest healthy wait, max(interval + jitter, timeout + interval); overflow closes with 1013. */
export function maxBufferedFrames(config: SessionConfig): number {
  const longestWaitMs = Math.max(
    config.flushIntervalMs + config.flushPhaseJitterMs,
    config.inferenceTimeoutMs + config.flushIntervalMs,
  );
  return 2 * Math.ceil(longestWaitMs / FRAME_MS);
}

export function loadConfig(env: Record<string, string | undefined> = process.env): AppConfig {
  return {
    cpuPasses: envInt(env, "CPU_PASSES", DEFAULT_CPU_PASSES),
    modelDelayMs: envInt(env, "MODEL_DELAY_MS", DEFAULT_MODEL_DELAY_MS),
    flushIntervalMs: Math.max(1, envInt(env, "FLUSH_INTERVAL_MS", DEFAULT_FLUSH_INTERVAL_MS)),
    flushPhaseJitterMs: envInt(env, "FLUSH_PHASE_JITTER_MS", DEFAULT_FLUSH_PHASE_JITTER_MS),
    inferenceUrl: (env.INFERENCE_URL ?? DEFAULT_INFERENCE_URL).replace(TRAILING_SLASHES, ""),
    inferenceTimeoutMs: Math.max(
      1,
      envInt(env, "INFERENCE_TIMEOUT_MS", DEFAULT_INFERENCE_TIMEOUT_MS),
    ),
    inferenceHttpClients: envInt(
      env,
      "INFERENCE_HTTP_CLIENTS",
      DEFAULT_INFERENCE_HTTP_CLIENTS,
      1,
      MAX_INFERENCE_HTTP_CLIENTS,
    ),
    port: envInt(env, "PORT", DEFAULT_PORT),
  };
}

function envInt(
  env: Record<string, string | undefined>,
  name: string,
  defaultValue: number,
  min = 0,
  max = Number.MAX_SAFE_INTEGER,
): number {
  const raw = env[name];
  if (raw === undefined || raw === "") {
    return defaultValue;
  }
  const parsed = DIGITS.test(raw) ? Number(raw) : Number.NaN;
  if (!(parsed >= min && parsed <= max)) {
    throw new Error(`${name} must be an integer in [${min}, ${max}]`);
  }
  return parsed;
}
