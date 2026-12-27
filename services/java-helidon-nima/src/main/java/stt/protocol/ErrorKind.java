package stt.protocol;

import com.fasterxml.jackson.annotation.JsonValue;

public enum ErrorKind {
    TIMEOUT("timeout"),
    HTTP_5XX("http_5xx"),
    HTTP_429("http_429"),
    CONNECTION_RESET("connection_reset"),
    PARSE_ERROR("parse_error");

    private final String wire;

    ErrorKind(String wire) {
        this.wire = wire;
    }

    @JsonValue
    public String wire() {
        return wire;
    }
}
