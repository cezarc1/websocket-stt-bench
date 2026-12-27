package stt.session;

import static org.junit.jupiter.api.Assertions.assertArrayEquals;
import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertFalse;
import static org.junit.jupiter.api.Assertions.assertNotNull;
import static org.junit.jupiter.api.Assertions.assertTrue;

import com.fasterxml.jackson.databind.JsonNode;
import com.fasterxml.jackson.databind.ObjectMapper;
import io.helidon.common.buffers.BufferData;
import io.helidon.common.socket.SocketContext;
import io.helidon.websocket.WsSession;
import java.io.UncheckedIOException;
import java.net.SocketException;
import java.time.Duration;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.Collections;
import java.util.List;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.concurrent.atomic.AtomicInteger;
import org.jspecify.annotations.Nullable;
import org.junit.jupiter.api.Test;
import stt.config.Config;
import stt.inference.Inference;
import stt.inference.InferenceException;
import stt.protocol.ErrorKind;
import stt.protocol.ErrorStage;
import stt.protocol.InferResponse;
import stt.protocol.Protocol;

final class SessionTest {

    private static final Config CONFIG =
            new Config(5000, "http://stub", Duration.ofSeconds(1), 1, 4, 75L, Duration.ofSeconds(1), Duration.ZERO, 4);
    private static final ObjectMapper MAPPER = Protocol.newJsonMapper();

    private static Session newSession(Inference inference) {
        return new Session(CONFIG, inference, MAPPER);
    }

    private static void pushFrame(Session session, byte fill) {
        session.frames.append(bytes(Protocol.FRAME_BYTES, fill), null, System.nanoTime(), Session.MAX_BACKLOG_FRAMES);
    }

    @Test
    void flushBuildsPartialAndZerosOutTheBuffer() throws Exception {
        InferResponse canned = new InferResponse(1.5, 2L, 3L, 1280L, "now", 1280L);
        Session session = newSession((body, passes) -> canned);
        pushFrame(session, (byte) 0x01);

        session.tryFlush(2.5);
        String payload = session.outbox.poll(1, TimeUnit.SECONDS);

        assertNotNull(payload, "expected a partial payload to be enqueued");
        JsonNode node = MAPPER.readTree(payload);
        assertEquals(Protocol.PARTIAL_TYPE, node.get("type").asText());
        assertEquals(1L, node.get("oldest_frame_seq").asLong());
        assertEquals(1L, node.get("newest_frame_seq").asLong());
        assertEquals(1, node.get("frames").asInt());
        assertEquals(0, session.bufferedFrames());
    }

    @Test
    void secondFlushIsSkippedWhileFirstIsInflight() throws Exception {
        AtomicInteger calls = new AtomicInteger();
        CountDownLatch started = new CountDownLatch(1);
        CountDownLatch release = new CountDownLatch(1);
        Inference parkOnce = (body, passes) -> {
            calls.incrementAndGet();
            started.countDown();
            try {
                release.await();
            } catch (InterruptedException e) {
                Thread.currentThread().interrupt();
            }
            return new InferResponse(0.0, 0L, 0L, 1L, "x", 1L);
        };
        Session session = newSession(parkOnce);
        pushFrame(session, (byte) 0x01);

        Thread first = Thread.ofPlatform().start(() -> session.tryFlush(0.0));
        assertTrue(started.await(1, TimeUnit.SECONDS), "first inference must have started");

        pushFrame(session, (byte) 0x02);
        session.tryFlush(0.0);
        assertEquals(1, session.bufferedFrames(), "second frame must remain buffered while inflight");

        release.countDown();
        first.join(1000);
        assertFalse(first.isAlive(), "first flush thread must terminate after release");
        assertNotNull(session.outbox.poll(1, TimeUnit.SECONDS));
        assertEquals(1, calls.get(), "inference must be invoked exactly once across the two flushes");
    }

    @Test
    void inferenceFailureRelaysErrorMessage() throws Exception {
        Inference erroring = (body, passes) -> {
            throw new InferenceException(ErrorStage.INFERENCE_REQUEST, ErrorKind.TIMEOUT, "timed out", null, true);
        };
        Session session = newSession(erroring);
        pushFrame(session, (byte) 0x01);

        session.tryFlush(0.0);
        String payload = session.outbox.poll(1, TimeUnit.SECONDS);

        assertNotNull(payload);
        JsonNode node = MAPPER.readTree(payload);
        assertEquals(Protocol.ERROR_TYPE, node.get("type").asText());
        assertEquals(ErrorKind.TIMEOUT.wire(), node.get("kind").asText());
        assertTrue(node.get("retryable").asBoolean());
    }

    private static final class FakeWsSession implements WsSession {
        final List<String> events = Collections.synchronizedList(new ArrayList<>());
        final List<String> texts = Collections.synchronizedList(new ArrayList<>());
        volatile int closeCode;
        volatile @Nullable CountDownLatch sendEntered;
        volatile @Nullable CountDownLatch releaseSend;
        volatile @Nullable CountDownLatch blockUntilInterrupted;

        volatile boolean sendWasInterrupted;

        @Override
        public WsSession send(String text, boolean last) {
            var wedged = blockUntilInterrupted;
            if (wedged != null) {
                wedged.countDown();
                try {
                    new CountDownLatch(1).await();
                } catch (InterruptedException e) {
                    sendWasInterrupted = true;
                    events.add("send-failed");
                    throw new UncheckedIOException(new SocketException("Closed by interrupt"));
                }
            }
            var entered = sendEntered;
            var release = releaseSend;
            if (entered != null && release != null) {
                entered.countDown();
                try {
                    release.await();
                } catch (InterruptedException e) {
                    Thread.currentThread().interrupt();
                }
            }
            texts.add(text);
            events.add("text");
            return this;
        }

        @Override
        public WsSession send(BufferData bufferData, boolean last) {
            events.add("binary");
            return this;
        }

        @Override
        public WsSession ping(BufferData bufferData) {
            events.add("ping");
            return this;
        }

        @Override
        public WsSession pong(BufferData bufferData) {
            events.add("pong:" + bufferData.available());
            return this;
        }

        @Override
        public WsSession close(int code, String reason) {
            closeCode = code;
            events.add("close:" + code);
            return this;
        }

        @Override
        public WsSession terminate() {
            return this;
        }

        @Override
        public SocketContext socketContext() {
            throw new UnsupportedOperationException();
        }
    }

    private static final Inference STUB = (body, passes) -> new InferResponse(0.0, 0L, 0L, 1L, "x", 1L);

    private static final String START = "{\"type\":\"start\"}";

    private static BufferData bytes(int size, byte fill) {
        byte[] data = new byte[size];
        Arrays.fill(data, fill);
        return BufferData.create(data);
    }

    private static void awaitTextSends(FakeWsSession ws, int count) throws InterruptedException {
        long deadline = System.nanoTime() + TimeUnit.SECONDS.toNanos(10);
        while (ws.events.stream().filter("text"::equals).count() < count) {
            assertTrue(System.nanoTime() < deadline, "expected " + count + " text sends, got " + ws.events);
            Thread.sleep(5);
        }
    }

    private static Session started(FakeWsSession ws) {
        Session session = newSession(STUB);
        session.onMessage(ws, START, true);
        return session;
    }

    @Test
    void invalidFirstMessagesCloseWith1002() {
        for (String text : List.of("not-json", "{\"type\":\"stop\"}")) {
            FakeWsSession ws = new FakeWsSession();
            newSession(STUB).onMessage(ws, text, true);
            assertEquals(Protocol.CLOSE_PROTOCOL_ERROR, ws.closeCode, text);
        }
        FakeWsSession ws = new FakeWsSession();
        newSession(STUB).onMessage(ws, bytes(Protocol.FRAME_BYTES, (byte) 1), true);
        assertEquals(Protocol.CLOSE_PROTOCOL_ERROR, ws.closeCode, "binary before start");
    }

    @Test
    void unfragmentedWrongSizesCloseWith1003() {
        for (int size : new int[] {0, 10, Protocol.FRAME_BYTES - 1, Protocol.FRAME_BYTES + 1}) {
            FakeWsSession ws = new FakeWsSession();
            Session session = started(ws);
            session.onMessage(ws, bytes(size, (byte) 1), true);
            assertEquals(Protocol.CLOSE_UNSUPPORTED_DATA, ws.closeCode, "size " + size);
            assertEquals(0, session.bufferedFrames());
            session.onClose(ws, 1000, "normal");
        }
    }

    @Test
    void fragmentedStartMessageIsReassembled() {
        FakeWsSession ws = new FakeWsSession();
        Session session = newSession(STUB);
        session.onMessage(ws, START.substring(0, 5), false);
        session.onMessage(ws, START.substring(5), true);
        assertEquals(0, ws.closeCode, "fragmented start must be accepted");
        session.onMessage(ws, bytes(Protocol.FRAME_BYTES, (byte) 1), true);
        assertEquals(1, session.bufferedFrames());
        session.onClose(ws, 1000, "normal");
    }

    @Test
    void fragmentedFrameIsReassembledInOrderAndCopied() {
        FakeWsSession ws = new FakeWsSession();
        Session session = started(ws);
        byte[] first = new byte[300];
        byte[] second = new byte[Protocol.FRAME_BYTES - 300];
        Arrays.fill(first, (byte) 1);
        Arrays.fill(second, (byte) 2);
        session.onMessage(ws, BufferData.create(first), false);
        session.onMessage(ws, BufferData.create(second), true);
        // Mutating the caller's buffers afterwards must not change the buffered frame (no aliasing).
        Arrays.fill(first, (byte) 9);
        Arrays.fill(second, (byte) 9);

        assertEquals(0, ws.closeCode);
        assertEquals(1, session.bufferedFrames());
        byte[] expected = new byte[Protocol.FRAME_BYTES];
        Arrays.fill(expected, 0, 300, (byte) 1);
        Arrays.fill(expected, 300, Protocol.FRAME_BYTES, (byte) 2);
        var batch = session.frames.drain();
        assertNotNull(batch);
        assertArrayEquals(expected, batch.body());
        assertEquals(1L, batch.oldestSeq());
        session.onClose(ws, 1000, "normal");
    }

    @Test
    void fragmentedMessagesOfWrongTotalSizeCloseWith1003() {
        // Two 640-byte fragments are one 1280-byte message, not two frames.
        FakeWsSession tooBig = new FakeWsSession();
        Session big = started(tooBig);
        big.onMessage(tooBig, bytes(Protocol.FRAME_BYTES, (byte) 1), false);
        big.onMessage(tooBig, bytes(Protocol.FRAME_BYTES, (byte) 1), true);
        assertEquals(Protocol.CLOSE_UNSUPPORTED_DATA, tooBig.closeCode);
        assertEquals(0, big.bufferedFrames());

        FakeWsSession tooSmall = new FakeWsSession();
        Session small = started(tooSmall);
        small.onMessage(tooSmall, bytes(320, (byte) 1), false);
        small.onMessage(tooSmall, bytes(319, (byte) 1), true);
        assertEquals(Protocol.CLOSE_UNSUPPORTED_DATA, tooSmall.closeCode);
        assertEquals(0, small.bufferedFrames());
    }

    @Test
    void pingIsAnsweredWithPong() {
        FakeWsSession ws = new FakeWsSession();
        Session session = started(ws);
        session.onPing(ws, bytes(3, (byte) 7));
        assertEquals(List.of("pong:3"), ws.events);
        session.onClose(ws, 1000, "normal");
    }

    @Test
    void closeWaitsForInProgressSendAndNothingIsSentAfter() throws Exception {
        FakeWsSession ws = new FakeWsSession();
        CountDownLatch entered = new CountDownLatch(1);
        CountDownLatch release = new CountDownLatch(1);
        ws.sendEntered = entered;
        ws.releaseSend = release;
        Session session = started(ws);
        session.outbox.put("{\"a\":1}");
        assertTrue(entered.await(1, TimeUnit.SECONDS), "writer must be mid-send");
        session.outbox.offer("{\"b\":2}");

        // Helidon calls onClose on the receive thread, then writes its own close frame.
        Thread receiver = Thread.ofPlatform().start(() -> {
            session.onClose(ws, 1000, "normal");
            ws.close(1000, "normal");
        });
        receiver.join(200);
        assertTrue(receiver.isAlive(), "onClose must wait for the in-progress send");

        ws.sendEntered = null;
        release.countDown();
        receiver.join(1000);
        assertFalse(receiver.isAlive());
        Thread.sleep(50);
        assertEquals(List.of("text", "close:1000"), ws.events, "no frame may follow or interleave the close");
    }

    /// Interrupting a writer wedged in `send()` must let the close complete with no partial after it.
    @Test
    void clientCloseCompletesWhenWriterIsWedgedInSend() throws Exception {
        FakeWsSession ws = new FakeWsSession();
        CountDownLatch wedged = new CountDownLatch(1);
        ws.blockUntilInterrupted = wedged;
        Session session = started(ws);
        session.outbox.put("{\"a\":1}");
        assertTrue(wedged.await(1, TimeUnit.SECONDS), "writer must be wedged in send");
        session.outbox.offer("{\"b\":2}");

        long t0 = System.nanoTime();
        Thread receiver = Thread.ofPlatform().start(() -> {
            session.onClose(ws, 1000, "normal");
            ws.close(1000, "normal");
        });
        receiver.join(Session.SEND_LOCK_WAIT_MS * 4);
        long elapsedMs = TimeUnit.NANOSECONDS.toMillis(System.nanoTime() - t0);
        assertFalse(receiver.isAlive(), "onClose must not hang on a wedged writer");
        assertTrue(ws.sendWasInterrupted, "the wedged send must have been interrupted");
        assertTrue(elapsedMs >= Session.SEND_LOCK_WAIT_MS - 50, "interrupt only after the bounded wait");
        Thread.sleep(50);
        assertEquals(List.of("send-failed", "close:1000"), ws.events);
    }

    @Test
    void protocolErrorCloseCompletesWhenWriterIsWedgedInSend() throws Exception {
        FakeWsSession ws = new FakeWsSession();
        CountDownLatch wedged = new CountDownLatch(1);
        ws.blockUntilInterrupted = wedged;
        Session session = started(ws);
        session.outbox.put("{\"a\":1}");
        assertTrue(wedged.await(1, TimeUnit.SECONDS), "writer must be wedged in send");

        Thread receiver = Thread.ofPlatform().start(() -> session.onMessage(ws, bytes(10, (byte) 1), true));
        receiver.join(Session.SEND_LOCK_WAIT_MS * 4);
        assertFalse(receiver.isAlive(), "closeWith must not hang on a wedged writer");
        assertEquals(Protocol.CLOSE_UNSUPPORTED_DATA, ws.closeCode);
        assertEquals(List.of("send-failed", "close:1003"), ws.events);
    }

    @Test
    void unexpectedFailureBecomesErrorFrameAndFlushingContinues() throws Exception {
        AtomicInteger calls = new AtomicInteger();
        Inference flaky = (body, passes) -> {
            if (calls.incrementAndGet() == 1) {
                throw new IllegalStateException("boom");
            }
            return new InferResponse(0.0, 0L, 0L, 1L, "x", 1L);
        };
        Session session = newSession(flaky);
        pushFrame(session, (byte) 0x01);
        pushFrame(session, (byte) 0x02);

        session.tryFlush(0.0);
        String error = session.outbox.poll(1, TimeUnit.SECONDS);
        assertNotNull(error, "unexpected failure must still produce an error frame");
        JsonNode node = MAPPER.readTree(error);
        assertEquals(Protocol.ERROR_TYPE, node.get("type").asText());
        assertEquals(
                ErrorStage.INFERENCE_RESPONSE_PARSE.wire(), node.get("stage").asText());
        assertEquals(ErrorKind.PARSE_ERROR.wire(), node.get("kind").asText());
        assertTrue(node.get("message").asText().contains("IllegalStateException"));
        assertEquals(1L, node.get("oldest_frame_seq").asLong());
        assertEquals(2L, node.get("newest_frame_seq").asLong());
        assertEquals(2, node.get("frames").asInt());

        pushFrame(session, (byte) 0x03);
        session.tryFlush(0.0);
        JsonNode next = MAPPER.readTree(session.outbox.poll(1, TimeUnit.SECONDS));
        assertEquals(Protocol.PARTIAL_TYPE, next.get("type").asText());
        assertEquals(3L, next.get("oldest_frame_seq").asLong(), "next flush continues the seq range");
    }

    @Test
    void backlogOverCapClosesWithTryAgainLater() {
        FakeWsSession ws = new FakeWsSession();
        Session session = started(ws);
        for (int i = 0; i < Session.MAX_BACKLOG_FRAMES; i++) {
            session.onMessage(ws, bytes(Protocol.FRAME_BYTES, (byte) 1), true);
        }
        assertEquals(0, ws.closeCode, "a backlog at the cap must not close");
        assertEquals(Session.MAX_BACKLOG_FRAMES, session.bufferedFrames());

        session.onMessage(ws, bytes(Protocol.FRAME_BYTES, (byte) 1), true);
        assertEquals(Protocol.CLOSE_TRY_AGAIN_LATER, ws.closeCode);
        assertEquals(Session.MAX_BACKLOG_FRAMES, session.bufferedFrames(), "overflow frame is not buffered");
        assertEquals(Session.MAX_BACKLOG_FRAMES, session.frames.seq(), "seq stays contiguous with what was buffered");
    }

    @Test
    void passingLoadBacklogNeverTripsTheCap() throws Exception {
        FakeWsSession ws = new FakeWsSession();
        Session session = started(ws);
        for (int round = 0; round < 3; round++) {
            for (int i = 0; i < 150; i++) {
                session.onMessage(ws, bytes(Protocol.FRAME_BYTES, (byte) 1), true);
            }
            session.tryFlush(0.0);
            // The writer thread drains the outbox; wait on the socket instead of polling the outbox.
            awaitTextSends(ws, round + 1);
        }
        assertEquals(0, ws.closeCode);
        session.onClose(ws, 1000, "normal");
    }

    @Test
    void lateFlushKeepsEveryFrameInOrder() {
        Session session = newSession(STUB);
        int n = FrameBuffer.TYPICAL_BATCH * 2 + 7;
        for (int i = 0; i < n; i++) {
            pushFrame(session, (byte) i);
        }
        var batch = session.frames.drain();
        assertNotNull(batch);
        assertEquals(n, batch.frames());
        assertEquals(n * Protocol.FRAME_BYTES, batch.body().length);
        assertEquals(1L, batch.oldestSeq());
        assertEquals(n, batch.newestSeq());
        for (int i = 0; i < n; i++) {
            assertEquals((byte) i, batch.body()[i * Protocol.FRAME_BYTES + Protocol.FRAME_BYTES - 1]);
        }
        pushFrame(session, (byte) 1);
        var next = session.frames.drain();
        assertNotNull(next);
        assertEquals(n + 1, next.oldestSeq());
    }

    @Test
    void stuckFlushClosesButAProcessStallDoesNot() throws Exception {
        CountDownLatch release = new CountDownLatch(1);
        Inference blocking = (body, passes) -> {
            try {
                release.await();
            } catch (InterruptedException e) {
                Thread.currentThread().interrupt();
            }
            return new InferResponse(0.0, 0L, 0L, 1L, "x", 1L);
        };
        FakeWsSession ws = new FakeWsSession();
        Session session = newSession(blocking);
        session.onMessage(ws, START, true);
        pushFrame(session, (byte) 1);
        Thread flush = Thread.ofPlatform().start(() -> session.tryFlush(0.0));
        while (session.bufferedFrames() != 0) {
            Thread.sleep(1);
        }
        long tick = TimeUnit.MILLISECONDS.toNanos(20);
        long now = 0;
        // A 7 s gap (process stall) followed by a burst read of the socket backlog must not close.
        session.appendAt(ws, bytes(Protocol.FRAME_BYTES, (byte) 1), null, now);
        now += TimeUnit.SECONDS.toNanos(7);
        for (int i = 0; i < 100; i++) {
            session.appendAt(ws, bytes(Protocol.FRAME_BYTES, (byte) 1), null, now);
        }
        assertEquals(0, ws.closeCode, "a stall must not close the session");
        // 6 s of steady frames with the flush still stuck must close.
        for (int i = 0; i < 6 * 50 + 2 && ws.closeCode == 0; i++) {
            now += tick;
            session.appendAt(ws, bytes(Protocol.FRAME_BYTES, (byte) 1), null, now);
        }
        assertEquals(Protocol.CLOSE_TRY_AGAIN_LATER, ws.closeCode);
        release.countDown();
        flush.join(1000);
    }

    private static final long INTERVAL_NANOS = CONFIG.flushInterval().toNanos();

    /// Records when each inference call starts and returns; the call numbered `failing` throws.
    private static final class TimedInference implements Inference {
        final List<Long> starts = Collections.synchronizedList(new ArrayList<>());
        final List<Long> ends = Collections.synchronizedList(new ArrayList<>());
        private final long firstCallMillis;
        private final int failing;

        TimedInference(long firstCallMillis, int failing) {
            this.firstCallMillis = firstCallMillis;
            this.failing = failing;
        }

        @Override
        public InferResponse infer(byte[] body, int cpuPasses) {
            var call = starts.size() + 1;
            starts.add(System.nanoTime());
            try {
                Thread.sleep(call == 1 ? firstCallMillis : 50);
            } catch (InterruptedException e) {
                Thread.currentThread().interrupt();
            }
            ends.add(System.nanoTime());
            if (call == failing) {
                throw new InferenceException(ErrorStage.INFERENCE_REQUEST, ErrorKind.TIMEOUT, "timed out", null, true);
            }
            return new InferResponse(0.0, 0L, 0L, 1L, "x", 1L);
        }

        void awaitCalls(int count) throws InterruptedException {
            long deadline = System.nanoTime() + TimeUnit.SECONDS.toNanos(10);
            while (starts.size() < count) {
                assertTrue(
                        System.nanoTime() < deadline, "expected " + count + " inference calls, got " + starts.size());
                Thread.sleep(5);
            }
        }
    }

    /// Streams frames into the session every 20 ms (the protocol cadence) until stopped.
    private static Thread feed(Session session, FakeWsSession ws, AtomicBoolean stop) {
        return Thread.ofPlatform().start(() -> {
            while (!stop.get()) {
                session.onMessage(ws, bytes(Protocol.FRAME_BYTES, (byte) 1), true);
                try {
                    Thread.sleep(20);
                } catch (InterruptedException e) {
                    return;
                }
            }
        });
    }

    private static List<JsonNode> sent(FakeWsSession ws) throws Exception {
        var nodes = new ArrayList<JsonNode>();
        for (var text : List.copyOf(ws.texts)) {
            nodes.add(MAPPER.readTree(text));
        }
        return nodes;
    }

    /// A failed call may still be running on the inference server: even when the session is behind
    /// schedule, the next request waits until one flush interval after the failed one started.
    @Test
    void failedCallDelaysNextRequestUntilOneIntervalAfterItStarted() throws Exception {
        // Call 1 overruns two ticks so call 2 starts behind schedule; call 2 fails after 50 ms.
        var inference = new TimedInference(2300, 2);
        FakeWsSession ws = new FakeWsSession();
        Session session = newSession(inference);
        session.onMessage(ws, START, true);
        var stop = new AtomicBoolean();
        var feeder = feed(session, ws, stop);
        try {
            inference.awaitCalls(3);
            awaitTextSends(ws, 3);
        } finally {
            stop.set(true);
            feeder.join(1000);
            session.onClose(ws, 1000, "normal");
        }

        long secondStart = inference.starts.get(1);
        long secondGap = secondStart - inference.ends.get(0);
        assertTrue(secondGap < TimeUnit.MILLISECONDS.toNanos(200), "call 2 must start right after slow call 1");
        long thirdAfterFailure = inference.starts.get(2) - secondStart;
        assertTrue(
                thirdAfterFailure >= INTERVAL_NANOS - TimeUnit.MILLISECONDS.toNanos(5),
                "call 3 started " + TimeUnit.NANOSECONDS.toMillis(thirdAfterFailure) + " ms after the failed call");
        assertTrue(
                thirdAfterFailure < INTERVAL_NANOS + TimeUnit.MILLISECONDS.toNanos(300),
                "call 3 must follow as soon as the interval has passed");

        var messages = sent(ws).subList(0, 3);
        assertEquals(
                List.of(Protocol.PARTIAL_TYPE, Protocol.ERROR_TYPE, Protocol.PARTIAL_TYPE),
                messages.stream().map(m -> m.get("type").asText()).toList());
        assertEquals(
                1,
                sent(ws).stream()
                        .filter(m -> Protocol.ERROR_TYPE.equals(m.get("type").asText()))
                        .count());
        for (int i = 1; i < 3; i++) {
            assertEquals(
                    messages.get(i - 1).get("newest_frame_seq").asLong() + 1,
                    messages.get(i).get("oldest_frame_seq").asLong(),
                    "frames must be contiguous across batches");
        }
        assertTrue(
                messages.get(2).get("frames").asInt() >= 30,
                "frames buffered during the wait go out in the next batch, got "
                        + messages.get(2).get("frames"));
        assertEquals(0, ws.closeCode, "the wait must not trip the backlog rule");
    }

    /// The wait applies only after failures: a slow successful call is followed at once.
    @Test
    void slowSuccessfulCallIsFollowedImmediately() throws Exception {
        var inference = new TimedInference(TimeUnit.NANOSECONDS.toMillis(INTERVAL_NANOS) * 13 / 10, 0);
        FakeWsSession ws = new FakeWsSession();
        Session session = newSession(inference);
        session.onMessage(ws, START, true);
        var stop = new AtomicBoolean();
        var feeder = feed(session, ws, stop);
        try {
            inference.awaitCalls(2);
        } finally {
            stop.set(true);
            feeder.join(1000);
            session.onClose(ws, 1000, "normal");
        }
        long gap = inference.starts.get(1) - inference.ends.get(0);
        assertTrue(
                gap < TimeUnit.MILLISECONDS.toNanos(200),
                "call 2 started " + TimeUnit.NANOSECONDS.toMillis(gap) + " ms after slow call 1 returned");
    }

    /// Closing the session during the post-failure wait stops the flush thread promptly.
    @Test
    void closeDuringPostFailureWaitStopsFlushThreadPromptly() throws Exception {
        var inference = new TimedInference(50, 1);
        FakeWsSession ws = new FakeWsSession();
        Session session = newSession(inference);
        session.onMessage(ws, START, true);
        session.onMessage(ws, bytes(Protocol.FRAME_BYTES, (byte) 1), true);
        inference.awaitCalls(1);
        awaitTextSends(ws, 1);
        var flush = session.flushThread;
        assertNotNull(flush);
        assertTrue(flush.isAlive(), "flush thread must be waiting out the interval");

        long closedAt = System.nanoTime();
        session.onClose(ws, 1000, "normal");
        flush.join(500);
        assertFalse(flush.isAlive(), "flush thread must stop on close");
        assertTrue(System.nanoTime() - closedAt < TimeUnit.MILLISECONDS.toNanos(500));
        assertTrue(inference.starts.size() == 1, "no request after the failed one, got " + inference.starts.size());
    }

    /// Flushes on schedule keep the cadence even when inference sleeps on the flush thread.
    @Test
    void onScheduleFlushesStartOneIntervalApart() throws Exception {
        var inference = new TimedInference(50, 0);
        FakeWsSession ws = new FakeWsSession();
        Session session = newSession(inference);
        session.onMessage(ws, START, true);
        var stop = new AtomicBoolean();
        var feeder = feed(session, ws, stop);
        try {
            inference.awaitCalls(4);
        } finally {
            stop.set(true);
            feeder.join(1000);
            session.onClose(ws, 1000, "normal");
        }
        for (int i = 1; i < 4; i++) {
            long gap = inference.starts.get(i) - inference.starts.get(i - 1);
            assertTrue(
                    gap >= INTERVAL_NANOS * 9 / 10,
                    "flush " + (i + 1) + " started " + TimeUnit.NANOSECONDS.toMillis(gap)
                            + " ms after the previous one");
        }
    }

    /// The post-failure wait is counted from when the failed call started, not when it ended.
    @Test
    void postFailureWaitIsAnchoredAtTheFailedCallsStart() throws Exception {
        var inference = new TimedInference(450, 1);
        FakeWsSession ws = new FakeWsSession();
        Session session = newSession(inference);
        session.onMessage(ws, START, true);
        var stop = new AtomicBoolean();
        var feeder = feed(session, ws, stop);
        try {
            inference.awaitCalls(2);
        } finally {
            stop.set(true);
            feeder.join(1000);
            session.onClose(ws, 1000, "normal");
        }
        long sinceFailedStart = inference.starts.get(1) - inference.starts.get(0);
        assertTrue(
                sinceFailedStart >= INTERVAL_NANOS - TimeUnit.MILLISECONDS.toNanos(5)
                        && sinceFailedStart < INTERVAL_NANOS + TimeUnit.MILLISECONDS.toNanos(250),
                "next request started " + TimeUnit.NANOSECONDS.toMillis(sinceFailedStart)
                        + " ms after the failed call started (it ran 450 ms)");
    }

    /// With few frames buffered, only the stuck-in-flight rule can close: it fires once the flush has
    /// been in flight for more than BACKLOG_LIMIT while frames kept arriving (gaps under STALL_GAP).
    @Test
    void stuckFlushClosesThroughTheTimeRuleNotTheFrameCap() throws Exception {
        CountDownLatch release = new CountDownLatch(1);
        Inference blocking = (body, passes) -> {
            try {
                release.await();
            } catch (InterruptedException e) {
                Thread.currentThread().interrupt();
            }
            return new InferResponse(0.0, 0L, 0L, 1L, "x", 1L);
        };
        FakeWsSession ws = new FakeWsSession();
        Session session = newSession(blocking);
        session.onMessage(ws, START, true);
        pushFrame(session, (byte) 1);
        Thread flush = Thread.ofPlatform().start(() -> session.tryFlush(0.0));
        try {
            while (session.bufferedFrames() != 0) {
                Thread.sleep(1);
            }
            long step = Session.STALL_GAP_NANOS - TimeUnit.MILLISECONDS.toNanos(100);
            long now = 0;
            session.appendAt(ws, bytes(Protocol.FRAME_BYTES, (byte) 1), null, now);
            int frames = 1;
            while (ws.closeCode == 0 && frames < 100) {
                now += step;
                session.appendAt(ws, bytes(Protocol.FRAME_BYTES, (byte) 1), null, now);
                frames++;
                if (now <= Session.BACKLOG_LIMIT_NANOS) {
                    assertEquals(0, ws.closeCode, "must not close before the limit, at " + now + " ns");
                }
            }
            assertEquals(Protocol.CLOSE_TRY_AGAIN_LATER, ws.closeCode);
            assertTrue(now > Session.BACKLOG_LIMIT_NANOS && now <= Session.BACKLOG_LIMIT_NANOS + step);
            assertTrue(
                    session.bufferedFrames() < Session.MAX_BACKLOG_FRAMES / 10,
                    "frame cap cannot have fired with " + session.bufferedFrames() + " frames buffered");
        } finally {
            release.countDown();
            flush.join(1000);
        }
    }
}
