#pragma once

#include <chrono>
#include <cstddef>
#include <cstdint>
#include <functional>
#include <optional>
#include <string>
#include <string_view>

namespace stt {

struct Config {
    std::uint16_t port = 1500;
    std::string inference_url = "http://inference-server:9000";
    std::chrono::milliseconds inference_timeout{2000};
    int inference_http_clients = 128;
    int cpu_passes = 4;
    std::int64_t model_delay_ms = 75;
    std::chrono::milliseconds flush_interval{1000};
    std::chrono::milliseconds flush_phase_jitter{0};
    int worker_threads = 1;
};

using EnvLookup = std::function<std::optional<std::string>(std::string_view)>;

// Not [[nodiscard]]: doctest's CHECK_THROWS_AS would trip -Wunused-result.
Config load_config(const EnvLookup& env);

Config load_config_from_process_env();

}  // namespace stt
