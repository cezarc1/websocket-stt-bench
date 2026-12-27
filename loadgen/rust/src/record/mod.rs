//! Record-only load generator (`stt-record`).
//!
//! Drives the shared WebSocket protocol and writes down what happened; it
//! judges nothing. Output is the recorder's half of an attempt directory as
//! specified in `docs/HARNESS_ARTIFACT_CONTRACT.md` §2 and §4.

pub mod artifact;
pub mod clock;
pub mod payload;
pub mod plan;
pub mod run;
pub mod session;
pub mod sha256;

#[cfg(test)]
mod tests;
