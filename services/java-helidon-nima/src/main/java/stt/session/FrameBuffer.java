package stt.session;

import io.helidon.common.buffers.BufferData;
import java.util.Arrays;
import org.jspecify.annotations.Nullable;
import stt.protocol.Protocol;

/// Frames are read straight into a batch array that becomes the POST body. Two arrays of the typical
/// batch size alternate, so a full typical batch is posted without a copy; any other size is copied once.
final class FrameBuffer {

    static final int TYPICAL_BATCH = 50;
    private static final int TYPICAL_BYTES = TYPICAL_BATCH * Protocol.FRAME_BYTES;

    @SuppressWarnings("ArrayRecordComponent") // body is handed to the HTTP client without a copy
    record Batch(byte[] body, int frames, long oldestSeq, long newestSeq, long oldestNanos, long newestNanos) {}

    private final Object lock = new Object();
    private byte[] data = new byte[TYPICAL_BYTES];
    private byte[] spare = new byte[TYPICAL_BYTES];
    private int count;
    private long seq;
    private long oldestNanos;
    private long newestNanos;

    /// Stores one frame read from {@code src} (or {@code fragment} if non-null) unless {@code cap} frames
    /// are already buffered. Returns the backlog observed before the add.
    int append(@Nullable BufferData src, byte @Nullable [] fragment, long receivedAtNanos, int cap) {
        synchronized (lock) {
            var backlog = count;
            if (backlog >= cap) {
                return backlog;
            }
            var offset = backlog * Protocol.FRAME_BYTES;
            if (offset == data.length) {
                data = Arrays.copyOf(data, Math.min(data.length * 2, cap * Protocol.FRAME_BYTES));
            }
            if (fragment != null) {
                System.arraycopy(fragment, 0, data, offset, Protocol.FRAME_BYTES);
            } else if (src != null) {
                src.read(data, offset, Protocol.FRAME_BYTES);
            }
            if (backlog == 0) {
                oldestNanos = receivedAtNanos;
            }
            newestNanos = receivedAtNanos;
            count = backlog + 1;
            seq += 1;
            return backlog;
        }
    }

    /// The returned body is valid until the next drain; callers run one flush at a time.
    @Nullable
    Batch drain() {
        synchronized (lock) {
            if (count == 0) {
                return null;
            }
            var bytes = count * Protocol.FRAME_BYTES;
            byte[] body;
            if (bytes == data.length) {
                body = data;
                data = spare;
                spare = body;
            } else {
                body = Arrays.copyOf(data, bytes);
                if (data.length != TYPICAL_BYTES) {
                    data = new byte[TYPICAL_BYTES];
                }
            }
            var batch = new Batch(body, count, seq - count + 1, seq, oldestNanos, newestNanos);
            count = 0;
            return batch;
        }
    }

    int size() {
        synchronized (lock) {
            return count;
        }
    }

    long seq() {
        synchronized (lock) {
            return seq;
        }
    }
}
