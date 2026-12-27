//! `stt-eval`: the offline judge of the benchmark harness
//! (`docs/HARNESS_ARTIFACT_CONTRACT.md` §7). It reads one attempt directory
//! (recorder output, inference witness ledgers, runner metadata) and an SLO
//! file and produces a verdict that is byte-identical on every replay.

mod artifact;
mod expect;
mod hist;
mod json;
mod judge;
mod session;
pub mod sha256;

#[cfg(test)]
mod testkit;
#[cfg(test)]
mod tests;

pub use judge::{EVALUATOR_VERSION, Evaluation, SloError, Verdict, evaluate};
