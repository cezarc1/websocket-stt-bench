package stt.inference;

import com.fasterxml.jackson.databind.ObjectMapper;
import io.helidon.http.HeaderName;
import io.helidon.http.HeaderNames;
import io.helidon.http.Status;
import io.helidon.webclient.api.HttpClientResponse;
import io.helidon.webclient.api.WebClient;
import java.io.IOException;
import java.net.SocketException;
import java.net.SocketTimeoutException;
import java.time.Duration;
import java.util.ArrayList;
import java.util.List;
import java.util.Locale;
import java.util.Objects;
import java.util.concurrent.Semaphore;
import java.util.concurrent.TimeoutException;
import java.util.concurrent.atomic.AtomicLong;
import java.util.stream.Stream;
import stt.protocol.ErrorKind;
import stt.protocol.ErrorStage;
import stt.protocol.InferResponse;

/// Posts batched PCM to the inference server over HTTP/1.1 with keep-alive. Holds `clientCount`
/// Helidon WebClients, each with its own connection pool and capped at
/// [#MAX_REQUESTS_PER_CLIENT] concurrent requests; HTTP/1.1 carries one request per connection, so
/// each client has at most that many connections in use. Calls rotate across clients, skipping a
/// client with no free slot.
public final class HttpInferenceClient implements Inference {

    public static final String CPU_PASSES_HEADER = "x-cpu-passes";
    private static final HeaderName CPU_PASSES = HeaderNames.create(CPU_PASSES_HEADER);
    private static final String INFER_PATH = "/infer";
    static final int MAX_REQUESTS_PER_CLIENT = 200;

    private final List<WebClient> clients;
    private final List<Semaphore> slots;
    private final ObjectMapper jsonMapper;
    private final AtomicLong next = new AtomicLong();

    public HttpInferenceClient(String baseUrl, Duration timeout, int clientCount, ObjectMapper jsonMapper) {
        var n = Math.max(1, clientCount);
        this.clients = new ArrayList<>(n);
        this.slots = new ArrayList<>(n);
        for (var i = 0; i < n; i++) {
            slots.add(new Semaphore(MAX_REQUESTS_PER_CLIENT));
            clients.add(WebClient.builder()
                    .baseUri(baseUrl)
                    .shareConnectionCache(false)
                    .readTimeout(timeout)
                    .connectTimeout(timeout)
                    .build());
        }
        this.jsonMapper = jsonMapper;
    }

    /// Never re-sends: a failed call (e.g. Helidon's idle-monitor race on a reused connection) may
    /// already be running on the inference server, and a second request for the same session would
    /// overlap it.
    @Override
    public InferResponse infer(byte[] body, int cpuPasses) {
        try {
            return post(body, cpuPasses);
        } catch (RuntimeException err) {
            throw classify(err);
        }
    }

    private InferResponse post(byte[] body, int cpuPasses) {
        var start = Math.floorMod(next.getAndIncrement(), clients.size());
        var index = start;
        while (!slots.get(index).tryAcquire()) {
            index = (index + 1) % clients.size();
            if (index == start) {
                slots.get(index).acquireUninterruptibly();
                break;
            }
        }
        try {
            return post(clients.get(index), body, cpuPasses);
        } finally {
            slots.get(index).release();
        }
    }

    private InferResponse post(WebClient client, byte[] body, int cpuPasses) {
        try (HttpClientResponse response = client.post()
                .path(INFER_PATH)
                .header(CPU_PASSES, Integer.toString(cpuPasses))
                .submit(body)) {
            var code = response.status().code();
            if (code < 200 || code >= 300) {
                throw classifyStatus(code);
            }
            try {
                return jsonMapper.readValue(response.as(byte[].class), InferResponse.class);
            } catch (IOException parseErr) {
                throw new InferenceException(
                        ErrorStage.INFERENCE_RESPONSE_PARSE,
                        ErrorKind.PARSE_ERROR,
                        describe(parseErr),
                        code,
                        false,
                        parseErr);
            }
        }
    }

    private static InferenceException classify(RuntimeException err) {
        return err instanceof InferenceException classified ? classified : classifyRequest(err);
    }

    private static InferenceException classifyStatus(int code) {
        var is429 = code == Status.TOO_MANY_REQUESTS_429.code();
        return new InferenceException(
                ErrorStage.INFERENCE_REQUEST,
                is429 ? ErrorKind.HTTP_429 : ErrorKind.HTTP_5XX,
                "inference returned status " + code,
                code,
                is429 || (code >= 500 && code < 600));
    }

    private static InferenceException classifyRequest(Throwable err) {
        var timedOut =
                Stream.iterate(err, Objects::nonNull, Throwable::getCause).anyMatch(HttpInferenceClient::isTimeout);
        return new InferenceException(
                ErrorStage.INFERENCE_REQUEST,
                timedOut ? ErrorKind.TIMEOUT : ErrorKind.CONNECTION_RESET,
                describe(err),
                null,
                true,
                err);
    }

    private static boolean isTimeout(Throwable t) {
        return switch (t) {
            case TimeoutException _ -> true;
            case SocketTimeoutException _ -> true;
            case SocketException s
            when s.getMessage() != null
                    && s.getMessage().toLowerCase(Locale.ROOT).contains("timed out") -> true;
            default -> false;
        };
    }

    private static String describe(Throwable err) {
        var message = err.getMessage();
        return message == null ? err.getClass().getSimpleName() : message;
    }
}
