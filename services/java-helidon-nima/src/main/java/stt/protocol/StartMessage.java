package stt.protocol;

/** First message the client sends; must be {@code type=start}. */
public record StartMessage(String type) {

    public StartMessage {
        if (!"start".equals(type)) {
            throw new IllegalArgumentException("expected type=start, got " + type);
        }
    }
}
