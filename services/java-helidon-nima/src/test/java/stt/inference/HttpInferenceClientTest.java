package stt.inference;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertTrue;

import com.sun.net.httpserver.HttpServer;
import java.net.InetAddress;
import java.net.InetSocketAddress;
import java.nio.charset.StandardCharsets;
import java.time.Duration;
import java.util.concurrent.Executors;
import java.util.concurrent.atomic.AtomicInteger;
import org.junit.jupiter.api.Test;
import stt.protocol.Protocol;

final class HttpInferenceClientTest {

    private static final String IDLE_MONITOR_ERROR = "Exception in socket monitor thread.";

    private static final byte[] RESPONSE = """
            {"rms":1.0,"zero_crossings":2,"checksum":3,"samples":320,"transcript":"x","audio_bytes":640}""".getBytes(StandardCharsets.UTF_8);

    /// Reusing a pooled connection during Helidon's idle-monitor last read fails a request the server
    /// already received and is still serving; re-sending it would put two requests in flight at once.
    @Test
    void requestFailedByIdleMonitorRaceIsNotResent() throws Exception {
        var arrived = new AtomicInteger();
        var inflight = new AtomicInteger();
        var peak = new AtomicInteger();
        var server = HttpServer.create(new InetSocketAddress(InetAddress.getLoopbackAddress(), 0), 0);
        server.setExecutor(Executors.newVirtualThreadPerTaskExecutor());
        server.createContext("/infer", exchange -> {
            try (exchange) {
                exchange.getRequestBody().readAllBytes();
                arrived.incrementAndGet();
                peak.accumulateAndGet(inflight.incrementAndGet(), Math::max);
                Thread.sleep(150);
                inflight.decrementAndGet();
                exchange.sendResponseHeaders(200, RESPONSE.length);
                exchange.getResponseBody().write(RESPONSE);
            } catch (InterruptedException e) {
                Thread.currentThread().interrupt();
            }
        });
        server.start();
        try {
            var client = new HttpInferenceClient(
                    "http://127.0.0.1:" + server.getAddress().getPort(),
                    Duration.ofMillis(300),
                    1,
                    Protocol.newJsonMapper());
            var body = new byte[Protocol.FRAME_BYTES];
            var calls = 3;
            var raceFailures = 0;
            for (var i = 0; i < calls; i++) {
                try {
                    client.infer(body, 1);
                } catch (InferenceException e) {
                    if (String.valueOf(e.getMessage()).contains(IDLE_MONITOR_ERROR)) {
                        raceFailures++;
                    }
                }
                Thread.sleep(240);
            }
            assertTrue(raceFailures >= 1, "at least one call must have hit the idle-monitor race");
            assertEquals(calls, arrived.get());
            assertEquals(1, peak.get());
        } finally {
            server.stop(0);
        }
    }
}
