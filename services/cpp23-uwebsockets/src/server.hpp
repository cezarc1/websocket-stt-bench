#pragma once

#include "config.hpp"
#include "inference.hpp"

namespace stt {

// Runs one uWS::App per worker thread on config.port via SO_REUSEPORT; blocks until all exit.
void run_server(const Config& config, InferenceClient& inference);

}  // namespace stt
