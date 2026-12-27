#include "inference.hpp"

#include <algorithm>
#include <chrono>
#include <cstddef>
#include <mutex>
#include <stdexcept>
#include <string>
#include <string_view>
#include <thread>
#include <utility>

#include <curl/curl.h>

#include "curl_support.hpp"

namespace stt {

namespace {

constexpr std::size_t kMaxActiveEasyHandlesPerClient = 64;
constexpr int kActivePollTimeoutMs = 10;
constexpr long kMaxConcurrentStreams = 200;

void complete(CurlRequest& request, InferenceResult result) {
    request.on_complete(std::move(result), std::move(request.body));
}

void submit_one(CURLM* multi, ActiveList& active, IdlePool& idle, CurlRequest request) {
    std::unique_ptr<EasyState> state;
    try {
        state = idle.acquire();
    } catch (const std::runtime_error& ex) {
        complete(request, std::unexpected(InferenceFailure{
                              .stage = ErrorStage::InferenceRequest,
                              .kind = ErrorKind::ConnectionReset,
                              .detail = ex.what(),
                              .status = std::nullopt,
                              .retryable = true,
                          }));
        return;
    }

    state->request = std::move(request);
    state->response_body.reserve(512);
    prepare_easy(*state);

    const CURLMcode add_code = curl_multi_add_handle(multi, state->easy.get());
    if (add_code != CURLM_OK) {
        complete(state->request, std::unexpected(classify_multi(add_code)));
        idle.recycle(std::move(state));
        return;
    }
    state->active_slot = active.size();
    active.push_back(std::move(state));
}

void harvest_completions(CURLM* multi, ActiveList& active, IdlePool& idle) {
    int messages_left = 0;
    while (const CURLMsg* message = curl_multi_info_read(multi, &messages_left)) {
        if (message->msg != CURLMSG_DONE) {
            continue;
        }
        CURL* easy = message->easy_handle;
        void* priv = nullptr;
        curl_easy_getinfo(easy, CURLINFO_PRIVATE, &priv);
        auto* raw = static_cast<EasyState*>(priv);
        if (raw == nullptr || raw->active_slot >= active.size() ||
            active[raw->active_slot].get() != raw) {
            continue;
        }

        // Swap-and-pop: O(1) removal; the moved entry learns its new slot.
        const std::size_t slot = raw->active_slot;
        auto state = std::move(active[slot]);
        if (slot + 1 != active.size()) {
            active[slot] = std::move(active.back());
            active[slot]->active_slot = slot;
        }
        active.pop_back();

        const CURLcode code = message->data.result;
        curl_multi_remove_handle(multi, easy);
        auto result = finish_easy(easy, *state, code);
        complete(state->request, std::move(result));
        idle.recycle(std::move(state));
    }
}

void fail_active(CURLM* multi, ActiveList& active, IdlePool& idle,
                 const InferenceFailure& failure) {
    for (auto& state : active) {
        curl_multi_remove_handle(multi, state->easy.get());
        complete(state->request, std::unexpected(failure));
        idle.recycle(std::move(state));
    }
    active.clear();
}

}  // namespace

CurlMultiTuning multi_tuning_for_client_count(int client_count) {
    const long count = static_cast<long>(std::max(1, client_count));
    return CurlMultiTuning{
        .pipelining = CURLPIPE_MULTIPLEX,
        .max_host_connections = count,
        .max_total_connections = count,
        .max_concurrent_streams = kMaxConcurrentStreams,
    };
}

std::size_t max_active_easy_handles_for_client_count(int client_count) {
    return static_cast<std::size_t>(std::max(1, client_count)) * kMaxActiveEasyHandlesPerClient;
}

std::string_view curl_version_string() noexcept {
    const char* version = curl_version();
    return version == nullptr ? std::string_view{"unknown"} : std::string_view{version};
}

bool curl_supports_http2() noexcept {
    const auto* info = curl_version_info(CURLVERSION_NOW);
    return info != nullptr && (info->features & CURL_VERSION_HTTP2) != 0;
}

namespace {

CurlMulti make_multi(int client_count) {
    static std::once_flag curl_init_flag;
    std::call_once(curl_init_flag, [] { curl_global_init(CURL_GLOBAL_DEFAULT); });
    return CurlMulti(multi_tuning_for_client_count(client_count));
}

}  // namespace

CurlInferenceClient::CurlInferenceClient(std::string base_url, std::chrono::milliseconds timeout,
                                         int client_count)
    : url_(std::move(base_url) + "/infer"),
      timeout_(timeout),
      client_count_(std::max(1, client_count)),
      multi_(make_multi(client_count_)) {
    network_thread_ = std::jthread([this] { network_main(); });
}

CurlInferenceClient::~CurlInferenceClient() {
    {
        const std::scoped_lock lock(queue_mutex_);
        shutting_down_ = true;
    }
    queue_cv_.notify_all();
    multi_.wakeup();
    if (network_thread_.joinable()) {
        network_thread_.join();
    }
}

void CurlInferenceClient::infer_async(std::vector<std::byte> body, int cpu_passes,
                                      InferenceCallback on_complete) {
    bool was_empty = false;
    {
        const std::scoped_lock lock(queue_mutex_);
        was_empty = queue_.empty();
        queue_.push_back(Request{
            .body = std::move(body),
            .cpu_passes = cpu_passes,
            .on_complete = std::move(on_complete),
        });
    }
    // A non-empty queue already has a wakeup pending (the network thread drains it whole or
    // re-polls while at the active cap), so only the empty -> non-empty edge wakes it.
    if (was_empty) {
        queue_cv_.notify_one();
        multi_.wakeup();
    }
}

void CurlInferenceClient::network_main() {
    auto* multi = multi_.get();
    const std::size_t cap = max_active_easy_handles_for_client_count(client_count_);
    ActiveList active;
    active.reserve(cap);
    IdlePool idle{cap, url_, timeout_};
    std::vector<Request> pending;

    while (true) {
        const std::size_t headroom = active.size() < cap ? cap - active.size() : 0;
        drain_queue(headroom, pending);
        for (auto& request : pending) {
            submit_one(multi, active, idle, std::move(request));
        }
        pending.clear();

        int running = 0;
        const CURLMcode perform_code = curl_multi_perform(multi, &running);
        if (perform_code != CURLM_OK) {
            fail_active(multi, active, idle, classify_multi(perform_code));
        }

        harvest_completions(multi, active, idle);

        if (should_exit() && active.empty()) {
            break;
        }
        wait_for_work(!active.empty());
    }

    fail_active(multi, active, idle,
                InferenceFailure{
                    .stage = ErrorStage::InferenceRequest,
                    .kind = ErrorKind::ConnectionReset,
                    .detail = "inference client shutting down",
                    .status = std::nullopt,
                    .retryable = false,
                });
}

void CurlInferenceClient::drain_queue(std::size_t max_take, std::vector<Request>& out) {
    if (max_take == 0) {
        return;
    }
    const std::scoped_lock lock(queue_mutex_);
    while (!queue_.empty() && out.size() < max_take) {
        out.push_back(std::move(queue_.front()));
        queue_.pop_front();
    }
}

bool CurlInferenceClient::should_exit() const {
    const std::scoped_lock lock(queue_mutex_);
    return shutting_down_ && queue_.empty();
}

void CurlInferenceClient::wait_for_work(bool has_active) {
    if (has_active) {
        auto* multi = multi_.get();
        int num_fds = 0;
        // Short ceiling: h2c stream completions do not always wake the poll fd.
        curl_multi_poll(multi, nullptr, 0, kActivePollTimeoutMs, &num_fds);
        return;
    }
    std::unique_lock lock(queue_mutex_);
    if (!shutting_down_ && queue_.empty()) {
        queue_cv_.wait_for(lock, std::chrono::milliseconds(1000));
    }
}

}  // namespace stt
