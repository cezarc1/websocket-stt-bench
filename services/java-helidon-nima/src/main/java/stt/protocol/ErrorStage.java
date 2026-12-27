package stt.protocol;

import com.fasterxml.jackson.annotation.JsonValue;

public enum ErrorStage {
    INFERENCE_REQUEST("inference_request"),
    INFERENCE_RESPONSE_PARSE("inference_response_parse");

    private final String wire;

    ErrorStage(String wire) {
        this.wire = wire;
    }

    @JsonValue
    public String wire() {
        return wire;
    }
}
