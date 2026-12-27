#pragma once

#include <chrono>
#include <cstddef>
#include <memory>
#include <optional>
#include <string>
#include <utility>
#include <vector>

#include <curl/curl.h>

#include "ports.hpp"

namespace stt {

struct CurlMultiTuning {
    long pipelining;
    long max_host_connections;
    long max_total_connections;
    long max_concurrent_streams;
};

class CurlMulti {
public:
    explicit CurlMulti(const CurlMultiTuning& tuning);
    ~CurlMulti();

    CurlMulti(const CurlMulti&) = delete;
    CurlMulti& operator=(const CurlMulti&) = delete;
    CurlMulti(CurlMulti&&) = delete;
    CurlMulti& operator=(CurlMulti&&) = delete;

    [[nodiscard]] CURLM* get() const noexcept { return handle_; }
    void wakeup() const noexcept;

private:
    CURLM* handle_;
};

struct CurlRequest {
    std::vector<std::byte> body;
    int cpu_passes = 0;
    InferenceCallback on_complete;
};

// Caller must curl_multi_remove_handle before destruction; libcurl asserts otherwise.
class EasyHandle {
public:
    EasyHandle();
    ~EasyHandle() noexcept;

    EasyHandle(const EasyHandle&) = delete;
    EasyHandle& operator=(const EasyHandle&) = delete;
    EasyHandle(EasyHandle&& other) noexcept
        : handle_(std::exchange(other.handle_, nullptr)),
          headers_(std::exchange(other.headers_, nullptr)) {}
    EasyHandle& operator=(EasyHandle&& other) noexcept {
        if (this != &other) {
            if (handle_ != nullptr) {
                curl_easy_cleanup(handle_);
            }
            if (headers_ != nullptr) {
                curl_slist_free_all(headers_);
            }
            handle_ = std::exchange(other.handle_, nullptr);
            headers_ = std::exchange(other.headers_, nullptr);
        }
        return *this;
    }

    [[nodiscard]] CURL* get() const noexcept { return handle_; }

    void set_headers(curl_slist* hdrs) noexcept {
        if (headers_ != nullptr) {
            curl_slist_free_all(headers_);
        }
        headers_ = hdrs;
    }

private:
    CURL* handle_ = nullptr;
    curl_slist* headers_ = nullptr;
};

// Heap-allocated so libcurl's WRITEDATA/POSTFIELDS/PRIVATE pointers stay valid;
// `easy` is last so it is destroyed first.
struct EasyState {
    CurlRequest request;
    std::string response_body;
    std::size_t active_slot = 0;
    std::optional<int> header_cpu_passes;
    EasyHandle easy;
};

using ActiveList = std::vector<std::unique_ptr<EasyState>>;

// Sets the options that never change; done once per pooled handle (no curl_easy_reset).
void init_easy(EasyState& state, const std::string& url, std::chrono::milliseconds timeout);
// Per request: the body, its size, and the header list only when cpu_passes changed.
void prepare_easy(EasyState& state);

class IdlePool {
public:
    IdlePool(std::size_t cap, const std::string& url, std::chrono::milliseconds timeout) noexcept
        : cap_(cap),
          url_(url),
          timeout_(timeout) {}

    std::unique_ptr<EasyState> acquire() {
        if (pool_.empty()) {
            auto state = std::make_unique<EasyState>();
            init_easy(*state, url_, timeout_);
            return state;
        }
        auto state = std::move(pool_.back());
        pool_.pop_back();
        return state;
    }

    void recycle(std::unique_ptr<EasyState> state) {
        if (pool_.size() >= cap_) {
            return;
        }
        state->request = CurlRequest{};
        state->response_body.clear();
        pool_.push_back(std::move(state));
    }

private:
    std::vector<std::unique_ptr<EasyState>> pool_;
    std::size_t cap_;
    const std::string& url_;
    std::chrono::milliseconds timeout_;
};

InferenceFailure classify_status(long status);
InferenceFailure classify_curl(CURLcode code);
InferenceFailure classify_multi(CURLMcode code);

InferenceResult finish_easy(CURL* easy, EasyState& state, CURLcode code);

}  // namespace stt
