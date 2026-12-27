#include "session.hpp"

#include <cstddef>
#include <string>
#include <utility>

#include <glaze/glaze.hpp>

namespace stt {

namespace {

constexpr std::size_t RESERVED_BODY_BYTES = 64 * FRAME_BYTES;

double elapsed_ms(std::chrono::steady_clock::time_point now,
                  std::chrono::steady_clock::time_point earlier) {
    using namespace std::chrono;
    const auto delta = now > earlier ? now - earlier : steady_clock::duration::zero();
    return duration<double, std::milli>(delta).count();
}

}  // namespace

Session::Session(const Config& config, InferenceClient& inference,
                 std::shared_ptr<OutboundSink> sink, std::shared_ptr<Scheduler> scheduler)
    : config_(config),
      inference_(inference),
      sink_(std::move(sink)),
      scheduler_(std::move(scheduler)) {
    body_.reserve(RESERVED_BODY_BYTES);
}

void Session::fail_protocol(int code, std::string_view reason) {
    state_ = State::Closed;
    sink_->close_with(code, reason);
}

void Session::on_text(std::string_view text) {
    if (state_ == State::Closed) {
        return;
    }
    if (state_ == State::Started) {
        fail_protocol(CLOSE_PROTOCOL_ERROR, REASON_TEXT_AFTER_START);
        return;
    }
    StartMessage parsed{};
    if (auto err = glz::read<STRICT_JSON>(parsed, text); err || parsed.type != "start") {
        fail_protocol(CLOSE_PROTOCOL_ERROR, REASON_NEED_START);
        return;
    }
    state_ = State::Started;
}

void Session::on_binary(std::span<const std::byte> payload) {
    if (state_ == State::Closed) {
        return;
    }
    if (state_ == State::Pending) {
        fail_protocol(CLOSE_PROTOCOL_ERROR, REASON_NEED_START);
        return;
    }
    if (payload.size() != FRAME_BYTES) {
        fail_protocol(CLOSE_UNSUPPORTED_DATA, REASON_BAD_FRAME_SIZE);
        return;
    }
    // Unbounded: every frame is owed in a partial or error frame; the one-in-flight guard and
    // inference timeout bound growth.
    const auto now = std::chrono::steady_clock::now();
    if (body_.empty()) {
        oldest_at_ = now;
    }
    newest_at_ = now;
    ++seq_;
    body_.append_range(payload);
}

void Session::on_flush_tick(std::chrono::steady_clock::time_point now) {
    if (state_ != State::Started) {
        return;
    }
    double lateness = 0.0;
    if (expected_next_flush_) {
        lateness = elapsed_ms(now, *expected_next_flush_);
        *expected_next_flush_ += config_.flush_interval;
    }

    if (inflight_ || body_.empty()) {
        return;
    }
    inflight_ = true;

    const std::uint64_t frames = body_.size() / FRAME_BYTES;
    const BatchContext ctx{
        .oldest_seq = seq_ - frames + 1,
        .newest_seq = seq_,
        .frames = frames,
        .body_bytes = body_.size(),
        .flush_lateness_ms = lateness,
        .started_at = now,
        .oldest_received_at = oldest_at_,
        .newest_received_at = newest_at_,
    };

    // curl owns `body` until the callback hands it back as spare_; new frames go to the other.
    auto body = std::exchange(body_, std::move(spare_));
    body_.clear();
    body_.reserve(RESERVED_BODY_BYTES);

    submit_inference(ctx, std::move(body));
}

void Session::submit_inference(const BatchContext& ctx, std::vector<std::byte> body) {
    inference_.infer_async(
        std::move(body), config_.cpu_passes,
        // shared_ptr copy so the post path outlives the Session.
        [weak = weak_from_this(), ctx, sched = scheduler_](InferenceResult result,
                                                           std::vector<std::byte> body) {
            sched->post([weak, ctx, result = std::move(result), body = std::move(body)]() mutable {
                if (auto self = weak.lock()) {
                    self->spare_ = std::move(body);
                    if (result) {
                        self->on_inference_succeeded(*result, ctx);
                    } else {
                        self->on_inference_failed(std::move(result.error()), ctx);
                    }
                }
            });
        });
}

void Session::on_inference_succeeded(const InferResponse& infer, const BatchContext& ctx) {
    inflight_ = false;
    if (state_ == State::Closed) {
        return;
    }
    const PartialContext partial_ctx{
        .oldest_frame_seq = ctx.oldest_seq,
        .newest_frame_seq = ctx.newest_seq,
        .frames = ctx.frames,
        .flush_lateness_ms = ctx.flush_lateness_ms,
        .cpu_passes = static_cast<std::uint32_t>(config_.cpu_passes),
        .model_delay_ms = static_cast<std::uint64_t>(config_.model_delay_ms),
    };
    const PartialMessage partial = partial_from(infer, partial_ctx);
    json_scratch_.clear();
    if (auto err = glz::write<WIRE_JSON>(partial, json_scratch_); err) {
        return;
    }
    sink_->send(json_scratch_);
}

void Session::on_inference_failed(InferenceFailure err, const BatchContext& ctx) {
    inflight_ = false;
    if (state_ == State::Closed) {
        return;
    }
    const auto now = std::chrono::steady_clock::now();
    ErrorMessage msg{
        .type = ERROR_TYPE,
        .stage = to_wire(err.stage),
        .kind = to_wire(err.kind),
        .message = std::move(err.detail),
        .oldest_frame_seq = ctx.oldest_seq,
        .newest_frame_seq = ctx.newest_seq,
        .frames = ctx.frames,
        .audio_bytes = ctx.body_bytes,
        .oldest_age_ms = elapsed_ms(now, ctx.oldest_received_at),
        .newest_age_ms = elapsed_ms(now, ctx.newest_received_at),
        .flush_lateness_ms = ctx.flush_lateness_ms,
        .inference_elapsed_ms = elapsed_ms(now, ctx.started_at),
        .inflight_gateway_batches = 1,
        .gateway_buffer_frames = buffer_size(),
        .inference_status = err.status,
        .retryable = err.retryable,
    };
    json_scratch_.clear();
    if (auto write_err = glz::write<WIRE_JSON>(msg, json_scratch_); write_err) {
        return;
    }
    sink_->send(json_scratch_);
}

}  // namespace stt
