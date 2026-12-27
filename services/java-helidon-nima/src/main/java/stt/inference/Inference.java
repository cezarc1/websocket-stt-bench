package stt.inference;

import stt.protocol.InferResponse;

@FunctionalInterface
public interface Inference {

    InferResponse infer(byte[] body, int cpuPasses);
}
