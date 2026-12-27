package stt.protocol;

import com.fasterxml.jackson.annotation.JsonProperty;
import com.fasterxml.jackson.annotation.JsonPropertyOrder;
import org.jspecify.annotations.Nullable;

@JsonPropertyOrder({
    "type",
    "stage",
    "kind",
    "message",
    "oldest_frame_seq",
    "newest_frame_seq",
    "frames",
    "audio_bytes",
    "oldest_age_ms",
    "newest_age_ms",
    "flush_lateness_ms",
    "inference_elapsed_ms",
    "inflight_gateway_batches",
    "gateway_buffer_frames",
    "inference_status",
    "retryable"
})
public record ErrorMessage(
        String type,
        ErrorStage stage,
        ErrorKind kind,
        String message,
        @JsonProperty("oldest_frame_seq") long oldestFrameSeq,
        @JsonProperty("newest_frame_seq") long newestFrameSeq,
        int frames,
        @JsonProperty("audio_bytes") long audioBytes,
        @JsonProperty("oldest_age_ms") double oldestAgeMs,
        @JsonProperty("newest_age_ms") double newestAgeMs,
        @JsonProperty("flush_lateness_ms") double flushLatenessMs,
        @JsonProperty("inference_elapsed_ms") @Nullable Double inferenceElapsedMs,
        @JsonProperty("inflight_gateway_batches") int inflightGatewayBatches,
        @JsonProperty("gateway_buffer_frames") int gatewayBufferFrames,
        @JsonProperty("inference_status") @Nullable Integer inferenceStatus,
        boolean retryable)
        implements OutboundMessage {

    public static ErrorMessage of(
            ErrorStage stage,
            ErrorKind kind,
            String message,
            long oldestSeq,
            long newestSeq,
            int frames,
            long audioBytes,
            double oldestAgeMs,
            double newestAgeMs,
            double flushLatenessMs,
            double inferenceElapsedMs,
            int gatewayBufferFrames,
            @Nullable Integer inferenceStatus,
            boolean retryable) {
        return new ErrorMessage(
                Protocol.ERROR_TYPE,
                stage,
                kind,
                message,
                oldestSeq,
                newestSeq,
                frames,
                audioBytes,
                oldestAgeMs,
                newestAgeMs,
                flushLatenessMs,
                inferenceElapsedMs,
                1,
                gatewayBufferFrames,
                inferenceStatus,
                retryable);
    }
}
