import { describe, expect, test } from "bun:test";

import { loadConfig } from "../src/config.ts";

describe("loadConfig", () => {
  test("normalizes trailing slashes from inference URLs", () => {
    const config = loadConfig({ INFERENCE_URL: "http://inference.example:9000///" });

    expect(config.inferenceUrl).toBe("http://inference.example:9000");
  });

  test("defaults to 32 inference connections and rejects 0, junk and oversized counts", () => {
    expect(loadConfig({}).inferenceHttpClients).toBe(32);
    expect(loadConfig({ INFERENCE_HTTP_CLIENTS: "4" }).inferenceHttpClients).toBe(4);
    for (const bad of ["0", "8abc", "-1", "1025", "1e3"]) {
      expect(() => loadConfig({ INFERENCE_HTTP_CLIENTS: bad })).toThrow("INFERENCE_HTTP_CLIENTS");
    }
    expect(() => loadConfig({ CPU_PASSES: "4x" })).toThrow("CPU_PASSES");
  });
});
