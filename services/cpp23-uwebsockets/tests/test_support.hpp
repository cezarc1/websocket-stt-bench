#pragma once

#include <array>
#include <chrono>
#include <cstddef>
#include <functional>
#include <string>
#include <string_view>
#include <utility>
#include <vector>

#include "config.hpp"
#include "inference.hpp"
#include "protocol.hpp"
#include "session.hpp"

namespace stt::test_support {

class RecordingSink final : public OutboundSink {
public:
    void send(std::string_view payload) override { sent.emplace_back(payload); }
    void close_with(int code, std::string_view reason) override {
        close_code = code;
        close_reason = reason;
    }
    void mark_closed() noexcept override { marked_closed = true; }
    std::vector<std::string> sent;
    bool marked_closed = false;
    int close_code = 0;
    std::string close_reason;
};

class CapturingInference final : public InferenceClient {
public:
    void infer_async(std::vector<std::byte> body, int cpu_passes,
                     InferenceCallback on_complete) override {
        requests.push_back(Request{
            .body = std::move(body),
            .cpu_passes = cpu_passes,
            .callback = std::move(on_complete),
        });
    }
    struct Request {
        std::vector<std::byte> body;
        int cpu_passes;
        InferenceCallback callback;
        void complete(InferenceResult result) { callback(std::move(result), std::move(body)); }
    };
    std::vector<Request> requests;
};

class InlineScheduler final : public Scheduler {
public:
    void post(std::function<void()> task) override { task(); }
};

inline Config base_config() { return Config{.inference_url = "http://stub"}; }

inline std::array<std::byte, FRAME_BYTES> frame_of(unsigned char fill) {
    std::array<std::byte, FRAME_BYTES> bytes{};
    bytes.fill(static_cast<std::byte>(fill));
    return bytes;
}

inline std::span<const std::byte>
as_span(const std::array<std::byte, FRAME_BYTES>& frame) noexcept {
    return {frame.data(), frame.size()};
}

inline std::span<const std::byte> as_span(const std::vector<std::byte>& frame) noexcept {
    return {frame.data(), frame.size()};
}

struct SessionFixture {
    Config config = base_config();
    CapturingInference inference;
    RecordingSink sink;
    std::shared_ptr<InlineScheduler> scheduler = std::make_shared<InlineScheduler>();
    std::shared_ptr<Session> session = std::make_shared<Session>(
        config, inference, std::shared_ptr<OutboundSink>(std::shared_ptr<void>{}, &sink),
        scheduler);
};

}  // namespace stt::test_support
