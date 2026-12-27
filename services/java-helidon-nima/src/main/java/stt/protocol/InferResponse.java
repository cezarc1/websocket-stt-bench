package stt.protocol;

import com.fasterxml.jackson.annotation.JsonProperty;

public record InferResponse(
        double rms,
        @JsonProperty("zero_crossings") long zeroCrossings,
        long checksum,
        long samples,
        String transcript,
        @JsonProperty("audio_bytes") long audioBytes) {}
