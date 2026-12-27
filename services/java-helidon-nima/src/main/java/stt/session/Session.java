package stt.session;

import com.fasterxml.jackson.core.JsonProcessingException;
import com.fasterxml.jackson.databind.ObjectMapper;
import com.fasterxml.jackson.databind.ObjectWriter;
import io.helidon.common.buffers.BufferData;
import io.helidon.websocket.WsListener;
import io.helidon.websocket.WsSession;
import java.util.concurrent.ArrayBlockingQueue;
import java.util.concurrent.BlockingQueue;
import java.util.concurrent.ThreadFactory;
import java.util.concurrent.ThreadLocalRandom;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.concurrent.atomic.AtomicLong;
import java.util.concurrent.locks.LockSupport;
import java.util.concurrent.locks.ReentrantLock;
import java.util.logging.Level;
import java.util.logging.Logger;
import org.jspecify.annotations.Nullable;
import stt.config.Config;
import stt.inference.Inference;
import stt.protocol.ErrorMessage;
import stt.protocol.OutboundMessage;
import stt.protocol.PartialMessage;
import stt.protocol.Protocol;
import stt.protocol.StartMessage;

/// One per WebSocket connection: receive callbacks, a writer vthread draining [#outbox], and a flush
/// vthread that runs inference inline. The inflight slot is released only after [#outbox] accepts the
/// payload, so a slow client shows up as oldest-frame latency rather than queued inference work.
///
/// Helidon's `WsSession` send path is not thread-safe and Helidon writes close frames from the receive
/// thread, so every outbound frame goes through [#sendLock] and nothing is written after [#closed]
/// flips. Helidon has no write timeout, so close paths wait at most [#SEND_LOCK_WAIT_MS] then interrupt
/// the workers. Fragmented messages arrive piecewise; size and start checks run on the reassembled message.
public final class Session implements WsListener {

    private static final Logger LOG = Logger.getLogger(Session.class.getName());
    static final int MAX_START_CHARS = 1024;
    // Hard memory cap: 10 s of audio. The time rule below normally closes first.
    static final int MAX_BACKLOG_FRAMES = 300;
    // Close with 1013 once a flush has been in flight this long while the reader kept running;
    // reader gaps of STALL_GAP or more (a process stall) do not count.
    static final long BACKLOG_LIMIT_NANOS = TimeUnit.SECONDS.toNanos(6);
    static final long STALL_GAP_NANOS = TimeUnit.SECONDS.toNanos(1);
    static final long SEND_LOCK_WAIT_MS = 1000;

    private static final ThreadFactory WRITER_THREADS =
            Thread.ofVirtual().name("stt-writer-", 0).factory();
    private static final ThreadFactory FLUSH_THREADS =
            Thread.ofVirtual().name("stt-flush-", 0).factory();

    private final Config config;
    private final ObjectMapper jsonMapper;
    private final ObjectWriter partialWriter;
    private final ObjectWriter errorWriter;

    private final AtomicBoolean inflight = new AtomicBoolean(false);
    // A failed call may still be running on the inference server, so the next request waits until
    // one flush interval after the failed one started. Frames keep buffering meanwhile.
    private volatile long resumeAtNanos = System.nanoTime();
    private final AtomicLong flushes = new AtomicLong();
    private final ReentrantLock sendLock = new ReentrantLock();
    final BlockingQueue<String> outbox;

    private final AtomicBoolean closed = new AtomicBoolean(false);
    // Fields marked receive-thread-only rely on Helidon serializing per-connection callbacks.
    private boolean started;
    private @Nullable StringBuilder pendingText;
    private byte @Nullable [] pendingFrame;
    private int pendingFrameBytes;
    private long lastAppendNanos;
    private long stuckNanos;
    private long seenFlushes;

    final FrameBuffer frames = new FrameBuffer();
    private final BatchProcessor batchProcessor;

    volatile @Nullable Thread flushThread;
    private volatile @Nullable Thread writerThread;

    public Session(Config config, Inference inference, ObjectMapper jsonMapper) {
        this.config = config;
        this.jsonMapper = jsonMapper;
        this.partialWriter = jsonMapper.writerFor(PartialMessage.class);
        this.errorWriter = jsonMapper.writerFor(ErrorMessage.class);
        this.outbox = new ArrayBlockingQueue<>(config.partialChannelDepth());
        this.batchProcessor = new BatchProcessor(config, inference, frames);
    }

    @Override
    public void onMessage(WsSession session, String text, boolean last) {
        if (closed.get()) {
            return;
        }
        if (started) {
            closeWith(session, Protocol.CLOSE_PROTOCOL_ERROR, Protocol.REASON_TEXT_AFTER_START);
            return;
        }
        var message = assembleStart(session, text, last);
        if (message == null) {
            return;
        }
        try {
            jsonMapper.readValue(message, StartMessage.class);
        } catch (Exception _) {
            closeWith(session, Protocol.CLOSE_PROTOCOL_ERROR, Protocol.REASON_NEED_START);
            return;
        }
        started = true;
        writerThread = start(WRITER_THREADS, () -> writeLoop(session));
        flushThread = start(FLUSH_THREADS, this::flushLoop);
    }

    private @Nullable String assembleStart(WsSession session, String text, boolean last) {
        if (pendingText == null && last) {
            return text;
        }
        var pending = pendingText == null ? new StringBuilder() : pendingText;
        pending.append(text);
        if (pending.length() > MAX_START_CHARS) {
            pendingText = null;
            closeWith(session, Protocol.CLOSE_PROTOCOL_ERROR, Protocol.REASON_NEED_START);
            return null;
        }
        if (!last) {
            pendingText = pending;
            return null;
        }
        pendingText = null;
        return pending.toString();
    }

    @Override
    public void onMessage(WsSession session, BufferData frame, boolean last) {
        if (closed.get()) {
            return;
        }
        if (!started) {
            closeWith(session, Protocol.CLOSE_PROTOCOL_ERROR, Protocol.REASON_NEED_START);
            return;
        }
        var available = frame.available();
        var pending = pendingFrame;
        if (pending == null) {
            if (last) {
                if (available != Protocol.FRAME_BYTES) {
                    closeWith(session, Protocol.CLOSE_UNSUPPORTED_DATA, Protocol.REASON_BAD_FRAME_SIZE);
                    return;
                }
                append(session, frame, null);
                return;
            }
            pending = new byte[Protocol.FRAME_BYTES];
            pendingFrame = pending;
            pendingFrameBytes = 0;
        }
        appendFragment(session, frame, last, available, pending);
    }

    private void appendFragment(WsSession session, BufferData frame, boolean last, int available, byte[] pending) {
        if (available > Protocol.FRAME_BYTES - pendingFrameBytes) {
            pendingFrame = null;
            closeWith(session, Protocol.CLOSE_UNSUPPORTED_DATA, Protocol.REASON_BAD_FRAME_SIZE);
            return;
        }
        frame.read(pending, pendingFrameBytes, available);
        pendingFrameBytes += available;
        if (!last) {
            return;
        }
        pendingFrame = null;
        if (pendingFrameBytes != Protocol.FRAME_BYTES) {
            closeWith(session, Protocol.CLOSE_UNSUPPORTED_DATA, Protocol.REASON_BAD_FRAME_SIZE);
            return;
        }
        append(session, null, pending);
    }

    private void append(WsSession session, @Nullable BufferData frame, byte @Nullable [] fragment) {
        appendAt(session, frame, fragment, System.nanoTime());
    }

    void appendAt(WsSession session, @Nullable BufferData frame, byte @Nullable [] fragment, long now) {
        var backlog = frames.append(frame, fragment, now, MAX_BACKLOG_FRAMES);
        var gap = now - lastAppendNanos;
        lastAppendNanos = now;
        var gen = flushes.get();
        if (!inflight.get() || gen != seenFlushes) {
            seenFlushes = gen;
            stuckNanos = 0;
        } else if (gap < STALL_GAP_NANOS) {
            stuckNanos += gap;
        }
        if (backlog >= MAX_BACKLOG_FRAMES || stuckNanos > BACKLOG_LIMIT_NANOS) {
            LOG.warning(() -> "closing session: " + backlog + " unflushed frames, flush stuck "
                    + TimeUnit.NANOSECONDS.toMillis(stuckNanos) + " ms");
            closeWith(session, Protocol.CLOSE_TRY_AGAIN_LATER, Protocol.REASON_BACKLOG);
        }
    }

    /** RFC 6455 requires a pong; Helidon's default listener does not send one. */
    @Override
    public void onPing(WsSession session, BufferData buffer) {
        // Bounded wait: a wedged writer must not hang the receive thread. The pong is dropped instead.
        if (!tryLockSend()) {
            LOG.warning("dropping pong; writer still holds the send lock");
            return;
        }
        try {
            if (!closed.get()) {
                session.pong(buffer);
            }
        } finally {
            sendLock.unlock();
        }
    }

    @Override
    public void onClose(WsSession session, int status, String reason) {
        shutdown();
    }

    @Override
    public void onError(WsSession session, Throwable t) {
        shutdown();
    }

    private void closeWith(WsSession session, int code, String reason) {
        if (!closed.compareAndSet(false, true)) {
            return;
        }
        if (!lockForClose()) {
            // Writing a close frame now would interleave with the wedged writer.
            LOG.severe("close frame not sent; writer still wedged in send() after interrupt");
            return;
        }
        try {
            session.close(code, reason);
            interruptWorkers();
        } finally {
            sendLock.unlock();
        }
    }

    /// Acquires [#sendLock], waiting at most [#SEND_LOCK_WAIT_MS]; if a writer is wedged in `send()`,
    /// interrupts the workers and waits once more. Returns false only if the lock is still held.
    private boolean lockForClose() {
        if (tryLockSend()) {
            return true;
        }
        LOG.warning("writer held the send lock for " + SEND_LOCK_WAIT_MS + " ms; interrupting workers");
        interruptWorkers();
        return tryLockSend();
    }

    private boolean tryLockSend() {
        try {
            return sendLock.tryLock(SEND_LOCK_WAIT_MS, TimeUnit.MILLISECONDS);
        } catch (InterruptedException e) {
            Thread.currentThread().interrupt();
            return false;
        }
    }

    private void writeLoop(WsSession session) {
        while (!closed.get()) {
            String payload;
            try {
                payload = outbox.take();
            } catch (InterruptedException e) {
                Thread.currentThread().interrupt();
                return;
            }
            if (!send(session, payload)) {
                return;
            }
        }
    }

    private boolean send(WsSession session, String payload) {
        sendLock.lock();
        try {
            if (closed.get()) {
                return false;
            }
            session.send(payload, true);
            return true;
        } catch (RuntimeException e) {
            // sendLock is reentrant, so shutdown() re-acquires it on this thread without waiting.
            shutdown();
            return false;
        } finally {
            sendLock.unlock();
        }
    }

    private void flushLoop() {
        var intervalNanos = config.flushInterval().toNanos();
        var jitterRangeNanos = config.flushPhaseJitter().toNanos();
        var expectedNanos = System.nanoTime()
                + intervalNanos
                + (jitterRangeNanos == 0L
                        ? 0L
                        : (long) (ThreadLocalRandom.current().nextDouble() * jitterRangeNanos));

        while (!closed.get()) {
            // parkNanos may return early; never flush before the tick or the post-failure deadline.
            var now = System.nanoTime();
            var delay = Math.max(expectedNanos - now, resumeAtNanos - now);
            if (delay > 0) {
                LockSupport.parkNanos(delay);
                continue;
            }
            var flushLatenessMs = Math.max(0L, System.nanoTime() - expectedNanos) / 1_000_000.0;
            expectedNanos += intervalNanos;
            tryFlush(flushLatenessMs);
        }
    }

    void tryFlush(double flushLatenessMs) {
        if (!inflight.compareAndSet(false, true)) {
            return;
        }
        try {
            flushes.incrementAndGet();
            var batch = frames.drain();
            if (batch != null) {
                var startedNanos = System.nanoTime();
                var message = batchProcessor.process(batch, flushLatenessMs);
                if (message instanceof ErrorMessage) {
                    resumeAtNanos = startedNanos + config.flushInterval().toNanos();
                }
                enqueue(message);
            }
        } finally {
            inflight.set(false);
        }
    }

    private void enqueue(OutboundMessage message) {
        String payload;
        try {
            payload = switch (message) {
                case PartialMessage p -> partialWriter.writeValueAsString(p);
                case ErrorMessage e -> errorWriter.writeValueAsString(e);
            };
        } catch (JsonProcessingException e) {
            LOG.log(Level.WARNING, "drop outbound message; jackson marshal failure", e);
            return;
        }
        try {
            outbox.put(payload);
        } catch (InterruptedException e) {
            Thread.currentThread().interrupt();
        }
    }

    int bufferedFrames() {
        return frames.size();
    }

    /// Marks the session closed and waits out any in-flight writer send, so a close frame never
    /// interleaves with or is followed by a partial. A writer wedged in `send()` is interrupted.
    private void shutdown() {
        if (!closed.compareAndSet(false, true)) {
            return;
        }
        if (!lockForClose()) {
            LOG.severe("shutdown proceeding while writer is still wedged in send() after interrupt");
            return;
        }
        try {
            interruptWorkers();
        } finally {
            sendLock.unlock();
        }
    }

    private void interruptWorkers() {
        var f = flushThread;
        if (f != null) {
            f.interrupt();
        }
        var w = writerThread;
        if (w != null) {
            w.interrupt();
        }
    }

    private static Thread start(ThreadFactory factory, Runnable task) {
        var thread = factory.newThread(task);
        thread.start();
        return thread;
    }
}
