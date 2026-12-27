package stt;

import io.helidon.logging.common.LogConfig;
import io.helidon.webserver.WebServer;
import java.util.Optional;
import java.util.logging.Logger;
import stt.config.Config;
import stt.inference.HttpInferenceClient;
import stt.protocol.Protocol;
import stt.server.SttServer;

/// Gateway entry point (JEP 512 instance main).
public final class Main {

    private static final Logger LOG = Logger.getLogger(Main.class.getName());

    void main() {
        LogConfig.configureRuntime();

        var config = Config.load();
        var jsonMapper = Protocol.newJsonMapper();
        var inference = new HttpInferenceClient(
                config.inferenceUrl(), config.inferenceTimeout(), config.inferenceHttpClients(), jsonMapper);

        LOG.info(() ->
                "runtime_versions runtime=%s java=%s helidon=%s inference_url=%s flush_interval_ms=%d inference_http_clients=%d"
                        .formatted(
                                Config.RUNTIME_NAME,
                                Runtime.version(),
                                helidonVersion(),
                                config.inferenceUrl(),
                                config.flushInterval().toMillis(),
                                config.inferenceHttpClients()));

        var server = SttServer.create(config, inference, jsonMapper);
        server.start();
        LOG.info(() -> "listening on port " + server.port());
        exitNonZeroIfListenerDies();
    }

    /// Helidon's accept loop swallows any Throwable and stops the listener, leaving the JVM to exit 0
    /// and Kubernetes to report "Completed". Block on the listener and exit 1 instead.
    private static void exitNonZeroIfListenerDies() {
        var listeners = Thread.getAllStackTraces().keySet().stream()
                .filter(t -> t.getName().startsWith("server-") && t.getName().endsWith("-listener"))
                .toList();
        if (listeners.isEmpty()) {
            LOG.warning("no Helidon listener thread found; listener-death watchdog disabled");
            return;
        }
        for (var listener : listeners) {
            try {
                listener.join();
            } catch (InterruptedException e) {
                Thread.currentThread().interrupt();
            }
        }
        LOG.severe("Helidon listener thread exited; exiting 1");
        System.exit(1);
    }

    private static String helidonVersion() {
        return Optional.ofNullable(WebServer.class.getPackage())
                .map(Package::getImplementationVersion)
                .orElse("unknown");
    }
}
