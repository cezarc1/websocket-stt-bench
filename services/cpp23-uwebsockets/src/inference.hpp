#pragma once

#include <chrono>
#include <condition_variable>
#include <cstddef>
#include <deque>
#include <mutex>
#include <string>
#include <string_view>
#include <thread>
#include <vector>

#include "curl_support.hpp"
#include "ports.hpp"

namespace stt {

CurlMultiTuning multi_tuning_for_client_count(int client_count);
std::size_t max_active_easy_handles_for_client_count(int client_count);
std::string_view curl_version_string() noexcept;
bool curl_supports_http2() noexcept;

class CurlInferenceClient final : public InferenceClient {
public:
    CurlInferenceClient(std::string base_url, std::chrono::milliseconds timeout, int client_count);
    ~CurlInferenceClient() override;

    void infer_async(std::vector<std::byte> body, int cpu_passes,
                     InferenceCallback on_complete) override;

private:
    using Request = CurlRequest;

    void network_main();
    void drain_queue(std::size_t max_take, std::vector<Request>& out);
    bool should_exit() const;
    void wait_for_work(bool has_active);

    std::string url_;
    std::chrono::milliseconds timeout_;
    int client_count_;

    mutable std::mutex queue_mutex_;
    std::condition_variable queue_cv_;
    std::deque<Request> queue_;
    bool shutting_down_ = false;

    CurlMulti multi_;

    std::jthread network_thread_;
};

}  // namespace stt
