#pragma once

#include <chrono>
#include <cstddef>
#include <cstdint>
#include <functional>
#include <memory>
#include <optional>
#include <span>
#include <string>
#include <string_view>
#include <vector>

#include "config.hpp"
#include "ports.hpp"
#include "protocol.hpp"

namespace stt {

struct BatchContext {
    std::uint64_t oldest_seq = 0;
    std::uint64_t newest_seq = 0;
    std::uint64_t frames = 0;
    std::uint64_t body_bytes = 0;
    double flush_lateness_ms = 0.0;
    std::chrono::steady_clock::time_point started_at;
    std::chrono::steady_clock::time_point oldest_received_at;
    std::chrono::steady_clock::time_point newest_received_at;
};

// Single-threaded: call only from the owning loop's thread.
class Session : public std::enable_shared_from_this<Session> {
public:
    // Scheduler and sink are shared_ptr so an in-flight inference callback outlives the Session
    // and the WS close; mark_closed() keeps the sink inert.
    Session(const Config& config, InferenceClient& inference, std::shared_ptr<OutboundSink> sink,
            std::shared_ptr<Scheduler> scheduler);

    void on_text(std::string_view text);
    void on_binary(std::span<const std::byte> payload);
    void on_flush_tick(std::chrono::steady_clock::time_point now);

    bool started() const noexcept { return state_ == State::Started; }
    bool closed() const noexcept { return state_ == State::Closed; }
    bool inflight() const noexcept { return inflight_; }
    std::size_t buffer_size() const noexcept { return body_.size() / FRAME_BYTES; }
    void set_expected_next_flush(std::chrono::steady_clock::time_point when) noexcept {
        expected_next_flush_ = when;
    }

private:
    enum class State : std::uint8_t { Pending, Started, Closed };

    void on_inference_succeeded(const InferResponse& infer, const BatchContext& ctx);
    void on_inference_failed(InferenceFailure err, const BatchContext& ctx);
    void fail_protocol(int code, std::string_view reason);
    void submit_inference(const BatchContext& ctx, std::vector<std::byte> body);

    const Config& config_;
    InferenceClient& inference_;
    std::shared_ptr<OutboundSink> sink_;
    std::shared_ptr<Scheduler> scheduler_;

    State state_ = State::Pending;
    bool inflight_ = false;
    std::uint64_t seq_ = 0;
    // Frames since the last flush, appended on arrival; never trimmed (seq continuity).
    std::vector<std::byte> body_;
    std::chrono::steady_clock::time_point oldest_at_;
    std::chrono::steady_clock::time_point newest_at_;
    std::optional<std::chrono::steady_clock::time_point> expected_next_flush_;

    // The previous request's body, handed back by the inference callback for reuse.
    std::vector<std::byte> spare_;
    std::string json_scratch_;
};

}  // namespace stt
