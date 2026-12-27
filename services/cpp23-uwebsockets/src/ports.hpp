#pragma once

#include <cstddef>
#include <cstdint>
#include <expected>
#include <functional>
#include <optional>
#include <string>
#include <string_view>
#include <vector>

#include "protocol.hpp"

namespace stt {

struct InferenceFailure {
    ErrorStage stage = ErrorStage::InferenceRequest;
    ErrorKind kind = ErrorKind::ConnectionReset;
    std::string detail;
    std::optional<std::uint16_t> status;
    bool retryable = true;
};

using InferenceResult = std::expected<InferResponse, InferenceFailure>;

using InferenceCallback = std::function<void(InferenceResult, std::vector<std::byte> body)>;

// The completion callback may fire on any thread.
class InferenceClient {
public:
    InferenceClient() = default;
    InferenceClient(const InferenceClient&) = delete;
    InferenceClient& operator=(const InferenceClient&) = delete;
    InferenceClient(InferenceClient&&) = delete;
    InferenceClient& operator=(InferenceClient&&) = delete;
    virtual ~InferenceClient() = default;

    virtual void infer_async(std::vector<std::byte> body, int cpu_passes,
                             InferenceCallback on_complete) = 0;
};

class OutboundSink {
public:
    OutboundSink() = default;
    OutboundSink(const OutboundSink&) = delete;
    OutboundSink& operator=(const OutboundSink&) = delete;
    OutboundSink(OutboundSink&&) = delete;
    OutboundSink& operator=(OutboundSink&&) = delete;
    virtual ~OutboundSink() = default;

    virtual void send(std::string_view payload) = 0;
    virtual void close_with(int code, std::string_view reason) = 0;
    virtual void mark_closed() noexcept = 0;
};

class Scheduler {
public:
    Scheduler() = default;
    Scheduler(const Scheduler&) = delete;
    Scheduler& operator=(const Scheduler&) = delete;
    Scheduler(Scheduler&&) = delete;
    Scheduler& operator=(Scheduler&&) = delete;
    virtual ~Scheduler() = default;

    // std::function, not move_only_function: the toolchain's libstdc++ does not reliably expose it.
    virtual void post(std::function<void()> task) = 0;
};

}  // namespace stt
