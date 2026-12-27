#include "server.hpp"

#include <algorithm>
#include <atomic>
#include <chrono>
#include <cstdio>
#include <functional>
#include <memory>
#include <mutex>
#include <random>
#include <set>
#include <span>
#include <string_view>
#include <thread>
#include <utility>
#include <vector>

#include <App.h>
#include <libusockets.h>

#include "config.hpp"
#include "inference.hpp"
#include "protocol.hpp"
#include "session.hpp"

namespace stt {

namespace {

struct PerSocketData;

// `alive_` marks the loop torn down so late cross-thread posts no-op. Posts are batched: only the
// first post into an empty batch defers (one wakeup); the drain runs the batch in FIFO order.
class UwsScheduler final : public Scheduler {
public:
    explicit UwsScheduler(uWS::Loop* loop) noexcept : loop_(loop) {}

    void post(std::function<void()> task) override {
        if (!alive_.load(std::memory_order_acquire)) {
            return;
        }
        {
            const std::scoped_lock lock(mutex_);
            pending_.push_back(std::move(task));
            if (pending_.size() > 1) {
                return;
            }
        }
        loop_->defer([this] { drain(); });
    }

    void mark_dead() noexcept { alive_.store(false, std::memory_order_release); }

private:
    void drain() {
        {
            const std::scoped_lock lock(mutex_);
            running_.swap(pending_);
        }
        for (auto& task : running_) {
            task();
        }
        running_.clear();
    }

    uWS::Loop* loop_;
    std::atomic<bool> alive_{true};
    std::mutex mutex_;
    std::vector<std::function<void()>> pending_;
    std::vector<std::function<void()>> running_;
};

class FlushTimerWheel {
public:
    FlushTimerWheel(uWS::Loop* loop, std::chrono::milliseconds flush_interval)
        : flush_interval_(flush_interval),
          timer_(us_create_timer(reinterpret_cast<us_loop_t*>(loop), 0, sizeof(FlushTimerWheel*))) {
        *static_cast<FlushTimerWheel**>(us_timer_ext(timer_)) = this;
    }

    ~FlushTimerWheel() {
        if (timer_ != nullptr) {
            us_timer_close(timer_);
        }
    }

    FlushTimerWheel(const FlushTimerWheel&) = delete;
    FlushTimerWheel& operator=(const FlushTimerWheel&) = delete;
    FlushTimerWheel(FlushTimerWheel&&) = delete;
    FlushTimerWheel& operator=(FlushTimerWheel&&) = delete;

    void enroll(std::weak_ptr<Session> session, std::chrono::steady_clock::time_point first_fire) {
        queue_.emplace(first_fire, std::move(session));
        reschedule();
    }

private:
    using Entry = std::pair<std::chrono::steady_clock::time_point, std::weak_ptr<Session>>;
    struct ByTime {
        bool operator()(const Entry& a, const Entry& b) const noexcept { return a.first < b.first; }
    };

    void tick() {
        const auto now = std::chrono::steady_clock::now();
        while (!queue_.empty() && queue_.begin()->first <= now) {
            auto node = queue_.extract(queue_.begin());
            auto& [when, weak] = node.value();
            auto session = weak.lock();
            if (!session) {
                continue;
            }
            session->on_flush_tick(now);
            do {
                when += flush_interval_;
            } while (when <= now);
            queue_.insert(std::move(node));
        }
        reschedule();
    }

    void reschedule() {
        if (queue_.empty()) {
            us_timer_set(timer_, &tick_thunk, 0, 0);
            return;
        }
        const auto now = std::chrono::steady_clock::now();
        const auto delay =
            std::chrono::duration_cast<std::chrono::milliseconds>(queue_.begin()->first - now);
        const auto delay_ms = std::max<long>(1, delay.count());
        us_timer_set(timer_, &tick_thunk, static_cast<int>(delay_ms), 0);
    }

    static void tick_thunk(us_timer_t* t) {
        (*static_cast<FlushTimerWheel**>(us_timer_ext(t)))->tick();
    }

    std::chrono::milliseconds flush_interval_;
    us_timer_t* timer_;
    std::multiset<Entry, ByTime> queue_;
};

struct PerSocketData {
    std::shared_ptr<OutboundSink> sink;
    std::shared_ptr<Session> session;
};

class WsSink final : public OutboundSink {
public:
    explicit WsSink(uWS::WebSocket<false, true, PerSocketData>* ws) noexcept : ws_(ws) {}

    void send(std::string_view payload) override {
        if (closed_) {
            return;
        }
        ws_->send(payload, uWS::OpCode::TEXT, /*compress=*/0);
    }

    void close_with(int code, std::string_view reason) override {
        if (closed_) {
            return;
        }
        closed_ = true;
        ws_->end(code, reason);
    }

    // Called before uWS frees the socket so deferred send/close_with no-op.
    void mark_closed() noexcept override { closed_ = true; }

private:
    uWS::WebSocket<false, true, PerSocketData>* ws_;
    bool closed_ = false;
};

struct LoopState {
    const Config& config;
    InferenceClient& inference;
    std::shared_ptr<UwsScheduler> scheduler;
    FlushTimerWheel wheel;

    LoopState(const Config& cfg, InferenceClient& inf, uWS::Loop* loop)
        : config(cfg),
          inference(inf),
          scheduler(std::make_shared<UwsScheduler>(loop)),
          wheel(loop, cfg.flush_interval) {}
};

std::chrono::steady_clock::time_point compute_first_fire(const Config& config) {
    auto delay = config.flush_interval;
    if (const auto jitter_ms = config.flush_phase_jitter.count(); jitter_ms > 0) {
        thread_local std::minstd_rand rng{std::random_device{}()};
        std::uniform_int_distribution<std::int64_t> dist(0, jitter_ms);
        delay += std::chrono::milliseconds(dist(rng));
    }
    return std::chrono::steady_clock::now() + delay;
}

void register_routes(uWS::App& app, LoopState& loop_state) {
    app.get("/health", [](auto* res, auto* /*req*/) {
        res->writeHeader("content-type", "application/json")
            ->end(R"({"status":"ok","runtime":"cpp23-uwebsockets"})");
    });

    uWS::App::WebSocketBehavior<PerSocketData> behavior{};
    behavior.compression = uWS::DISABLED;
    behavior.maxPayloadLength = MAX_WS_MESSAGE_BYTES;
    behavior.idleTimeout = 0;
    behavior.maxBackpressure = 1024 * 1024;

    behavior.open = [&loop_state](auto* ws) {
        auto* data = static_cast<PerSocketData*>(ws->getUserData());
        auto sink = std::make_shared<WsSink>(ws);
        data->sink = sink;
        data->session = std::make_shared<Session>(loop_state.config, loop_state.inference, sink,
                                                  loop_state.scheduler);

        const auto first_fire = compute_first_fire(loop_state.config);
        data->session->set_expected_next_flush(first_fire);
        loop_state.wheel.enroll(data->session, first_fire);
    };

    behavior.message = [](auto* ws, std::string_view message, uWS::OpCode op) {
        auto* data = static_cast<PerSocketData*>(ws->getUserData());
        if (!data->session) {
            return;
        }
        if (op == uWS::OpCode::TEXT) {
            data->session->on_text(message);
        } else if (op == uWS::OpCode::BINARY) {
            data->session->on_binary(std::as_bytes(std::span(message.data(), message.size())));
        }
    };

    behavior.close = [&loop_state](auto* ws, int /*code*/, std::string_view /*reason*/) {
        auto* data = static_cast<PerSocketData*>(ws->getUserData());
        // Neutralize the sink before uWS frees the socket; uWS can auto-close without close_with.
        if (data->sink) {
            data->sink->mark_closed();
        }
        // Defer destruction: uWS can invoke close re-entrantly from ws->end() inside a Session
        // method, so destroying the Session here is a use-after-free.
        loop_state.scheduler->post(
            [s = std::move(data->session), k = std::move(data->sink)]() mutable {
                (void)s;
                (void)k;
            });
    };

    app.ws<PerSocketData>("/ws/stt", std::move(behavior));
}

void run_one_app(const Config& config, InferenceClient& inference,
                 std::atomic<int>& listen_failures) {
    uWS::App app;
    LoopState loop_state{config, inference, uWS::Loop::get()};
    register_routes(app, loop_state);
    app.listen(config.port, [&](auto* listen_socket) {
        if (listen_socket == nullptr) {
            (void)std::fprintf(stderr, "failed to listen on port %u\n", config.port);
            listen_failures.fetch_add(1, std::memory_order_relaxed);
        }
    });
    app.run();
    // Mark the scheduler dead so late libcurl callbacks no-op against the torn-down loop.
    loop_state.scheduler->mark_dead();
}

}  // namespace

void run_server(const Config& config, InferenceClient& inference) {
    const int threads = std::max(1, config.worker_threads);
    std::atomic<int> listen_failures{0};
    std::vector<std::thread> workers;
    workers.reserve(static_cast<std::size_t>(threads));
    for (int i = 0; i < threads; ++i) {
        workers.emplace_back([&] { run_one_app(config, inference, listen_failures); });
    }
    for (auto& worker : workers) {
        worker.join();
    }
}

}  // namespace stt
