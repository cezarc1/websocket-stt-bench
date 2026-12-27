package stt.session;

import java.util.logging.Level;
import java.util.logging.Logger;
import stt.config.Config;
import stt.inference.Inference;
import stt.inference.InferenceException;
import stt.protocol.ErrorKind;
import stt.protocol.ErrorMessage;
import stt.protocol.ErrorStage;
import stt.protocol.OutboundMessage;
import stt.protocol.PartialMessage;

final class BatchProcessor {

    private static final Logger LOG = Logger.getLogger(BatchProcessor.class.getName());

    private final Config config;
    private final Inference inference;
    private final FrameBuffer frames;

    BatchProcessor(Config config, Inference inference, FrameBuffer frames) {
        this.config = config;
        this.inference = inference;
        this.frames = frames;
    }

    private record FlushContext(FrameBuffer.Batch batch, double flushLatenessMs, long startedAtNanos) {}

    OutboundMessage process(FrameBuffer.Batch batch, double flushLatenessMs) {
        var ctx = new FlushContext(batch, flushLatenessMs, System.nanoTime());
        OutboundMessage message;
        try {
            var prediction = inference.infer(batch.body(), config.cpuPasses());
            message = PartialMessage.of(
                    prediction,
                    batch.oldestSeq(),
                    batch.newestSeq(),
                    batch.frames(),
                    config.cpuPasses(),
                    config.modelDelayMs(),
                    flushLatenessMs);
        } catch (InferenceException err) {
            message = buildError(ctx, err);
        } catch (RuntimeException err) {
            // Report any other failure as parse_error for this batch; an uncaught throw would kill
            // the flush vthread and wedge the session.
            LOG.log(Level.WARNING, "unexpected flush failure", err);
            message = buildError(
                    ctx,
                    new InferenceException(
                            ErrorStage.INFERENCE_RESPONSE_PARSE,
                            ErrorKind.PARSE_ERROR,
                            err.getClass().getSimpleName() + ": " + err.getMessage(),
                            null,
                            false,
                            err));
        }
        return message;
    }

    private ErrorMessage buildError(FlushContext ctx, InferenceException err) {
        var batch = ctx.batch();
        var nowNanos = System.nanoTime();
        return ErrorMessage.of(
                err.stage(),
                err.kind(),
                err.getMessage() == null ? "" : err.getMessage(),
                batch.oldestSeq(),
                batch.newestSeq(),
                batch.frames(),
                batch.body().length,
                elapsedMs(nowNanos, batch.oldestNanos()),
                elapsedMs(nowNanos, batch.newestNanos()),
                ctx.flushLatenessMs(),
                elapsedMs(nowNanos, ctx.startedAtNanos()),
                frames.size(),
                err.status(),
                err.retryable());
    }

    private static double elapsedMs(long nowNanos, long earlierNanos) {
        return Math.max(0L, nowNanos - earlierNanos) / 1_000_000.0;
    }
}
