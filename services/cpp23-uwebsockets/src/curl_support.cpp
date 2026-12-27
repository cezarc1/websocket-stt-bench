#include "curl_support.hpp"

#include <chrono>
#include <cstddef>
#include <cstdint>
#include <format>
#include <optional>
#include <stdexcept>
#include <string>

#include <glaze/glaze.hpp>

namespace stt {

namespace {

std::size_t write_callback(char* data, std::size_t size, std::size_t nmemb, void* user) {
    auto& sink = *static_cast<std::string*>(user);
    const std::size_t bytes = size * nmemb;
    sink.append(data, bytes);
    return bytes;
}

}  // namespace

CurlMulti::CurlMulti(const CurlMultiTuning& tuning) : handle_(curl_multi_init()) {
    if (handle_ == nullptr) {
        throw std::runtime_error("curl_multi_init failed");
    }
    curl_multi_setopt(handle_, CURLMOPT_PIPELINING, tuning.pipelining);
    curl_multi_setopt(handle_, CURLMOPT_MAX_HOST_CONNECTIONS, tuning.max_host_connections);
    curl_multi_setopt(handle_, CURLMOPT_MAX_TOTAL_CONNECTIONS, tuning.max_total_connections);
    curl_multi_setopt(handle_, CURLMOPT_MAX_CONCURRENT_STREAMS, tuning.max_concurrent_streams);
}

CurlMulti::~CurlMulti() { curl_multi_cleanup(handle_); }

void CurlMulti::wakeup() const noexcept {
#if LIBCURL_VERSION_NUM >= 0x074400
    curl_multi_wakeup(handle_);
#endif
}

EasyHandle::EasyHandle() : handle_(curl_easy_init()) {
    if (handle_ == nullptr) {
        throw std::runtime_error("curl_easy_init failed");
    }
}

EasyHandle::~EasyHandle() noexcept {
    if (handle_ != nullptr) {
        curl_easy_cleanup(handle_);
    }
    if (headers_ != nullptr) {
        curl_slist_free_all(headers_);
    }
}

InferenceFailure classify_status(long status) {
    const bool is_429 = status == 429;
    const bool is_5xx = status >= 500 && status < 600;
    return InferenceFailure{
        .stage = ErrorStage::InferenceRequest,
        .kind = is_429 ? ErrorKind::Http429 : ErrorKind::Http5xx,
        .detail = std::format("inference returned status {}", status),
        .status = static_cast<std::uint16_t>(status),
        .retryable = is_429 || is_5xx,
    };
}

InferenceFailure classify_curl(CURLcode code) {
    return InferenceFailure{
        .stage = ErrorStage::InferenceRequest,
        .kind = code == CURLE_OPERATION_TIMEDOUT ? ErrorKind::Timeout : ErrorKind::ConnectionReset,
        .detail = curl_easy_strerror(code),
        .status = std::nullopt,
        .retryable = true,
    };
}

InferenceFailure classify_multi(CURLMcode code) {
    return InferenceFailure{
        .stage = ErrorStage::InferenceRequest,
        .kind = ErrorKind::ConnectionReset,
        .detail = curl_multi_strerror(code),
        .status = std::nullopt,
        .retryable = true,
    };
}

void init_easy(EasyState& state, const std::string& url, std::chrono::milliseconds timeout) {
    CURL* easy = state.easy.get();
    const auto timeout_ms = static_cast<long>(timeout.count());
    curl_easy_setopt(easy, CURLOPT_URL, url.c_str());
    curl_easy_setopt(easy, CURLOPT_POST, 1L);
    curl_easy_setopt(easy, CURLOPT_TIMEOUT_MS, timeout_ms);
    curl_easy_setopt(easy, CURLOPT_CONNECTTIMEOUT_MS, timeout_ms);
    curl_easy_setopt(easy, CURLOPT_NOSIGNAL, 1L);
    curl_easy_setopt(easy, CURLOPT_WRITEFUNCTION, &write_callback);
    curl_easy_setopt(easy, CURLOPT_WRITEDATA, &state.response_body);
    curl_easy_setopt(easy, CURLOPT_HTTP_VERSION, CURL_HTTP_VERSION_2_PRIOR_KNOWLEDGE);
    curl_easy_setopt(easy, CURLOPT_PRIVATE, &state);
}

void prepare_easy(EasyState& state) {
    CURL* easy = state.easy.get();
    if (state.header_cpu_passes != state.request.cpu_passes) {
        const auto header_cpu = std::format("x-cpu-passes: {}", state.request.cpu_passes);
        curl_slist* headers = curl_slist_append(nullptr, header_cpu.c_str());
        headers = curl_slist_append(headers, "content-type: application/octet-stream");
        curl_easy_setopt(easy, CURLOPT_HTTPHEADER, headers);
        state.easy.set_headers(headers);
        state.header_cpu_passes = state.request.cpu_passes;
    }
    curl_easy_setopt(easy, CURLOPT_POSTFIELDS, state.request.body.data());
    curl_easy_setopt(easy, CURLOPT_POSTFIELDSIZE_LARGE,
                     static_cast<curl_off_t>(state.request.body.size()));
}

InferenceResult finish_easy(CURL* easy, EasyState& state, CURLcode code) {
    if (code != CURLE_OK) {
        return std::unexpected(classify_curl(code));
    }

    long status_code = 0;
    curl_easy_getinfo(easy, CURLINFO_RESPONSE_CODE, &status_code);
    if (status_code < 200 || status_code >= 300) {
        return std::unexpected(classify_status(status_code));
    }

    InferResponse parsed{};
    if (auto err = glz::read<STRICT_JSON>(parsed, state.response_body); err) {
        return std::unexpected(InferenceFailure{
            .stage = ErrorStage::InferenceResponseParse,
            .kind = ErrorKind::ParseError,
            .detail = glz::format_error(err, state.response_body),
            .status = static_cast<std::uint16_t>(status_code),
            .retryable = false,
        });
    }
    return parsed;
}

}  // namespace stt
