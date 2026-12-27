//! Offline judge for one benchmark attempt directory.
//! See `docs/HARNESS_ARTIFACT_CONTRACT.md` §7.

use std::{fs, path::PathBuf, process::ExitCode};

use anyhow::Context as _;
use clap::Parser;
use stt_loadgen::eval::{SloError, evaluate};

#[derive(Debug, Parser)]
#[command(
    name = "stt-eval",
    about = "Judge a recorded benchmark attempt against an SLO file"
)]
struct Args {
    /// Attempt directory written by the recorder and the runner.
    attempt_dir: PathBuf,
    /// SLO file, e.g. scripts/bench/slo.json.
    #[arg(long)]
    slo: PathBuf,
    /// Verdict file; defaults to
    /// `<attempt-dir>/verdicts/<evaluator version>-<slo hash>.json`.
    #[arg(long)]
    out: Option<PathBuf>,
}

/// Exit status: 0 when a verdict was written (whatever it says), 2 when the
/// arguments or the SLO file are unusable (contract §7.7: an SLO file with
/// unknown keys is rejected), 1 for any other failure.
fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("Error: {err:#}");
            if err.downcast_ref::<SloError>().is_some() {
                ExitCode::from(2)
            } else {
                ExitCode::FAILURE
            }
        }
    }
}

fn run() -> anyhow::Result<()> {
    let args = Args::parse();
    let evaluation = evaluate(&args.attempt_dir, &args.slo)?;
    let out = args.out.unwrap_or_else(|| {
        args.attempt_dir
            .join("verdicts")
            .join(evaluation.default_file_name())
    });
    if let Some(parent) = out.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent).with_context(|| format!("creating {}", parent.display()))?;
    }
    fs::write(&out, &evaluation.json).with_context(|| format!("writing {}", out.display()))?;
    println!("{}", evaluation.summary_line());
    Ok(())
}
