//! The switchable defects. See the table in [`crate::refgw`].

use std::time::Duration;

use anyhow::{Context, bail, ensure};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Mutant {
    None,
    SkipInference { delay: Duration },
    Cache { align: bool },
    DropAudio { fraction: f64 },
    TerminalSilence { after_frames: u64 },
    OtherSession { every: u64, wait: Duration },
    ConcurrentInference,
    FastFlush { interval: Duration },
    StaleResult { every: u64 },
    LieLateness { sleep: Duration },
}

pub const NAMES: &[&str] = &[
    "none",
    "skip_inference",
    "cache",
    "drop_audio",
    "terminal_silence",
    "other_session",
    "concurrent_inference",
    "fast_flush",
    "stale_result",
    "lie_lateness",
];

/// `key=value` pairs from `--mutant-arg`; every pair must be consumed.
struct ArgBag<'a> {
    mutant: &'a str,
    pairs: Vec<(&'a str, &'a str)>,
}

impl<'a> ArgBag<'a> {
    fn new(mutant: &'a str, raw: &'a [String]) -> anyhow::Result<Self> {
        let pairs = raw
            .iter()
            .map(|pair| {
                pair.split_once('=')
                    .with_context(|| format!("--mutant-arg {pair:?} is not key=value"))
            })
            .collect::<anyhow::Result<Vec<_>>>()?;
        Ok(Self { mutant, pairs })
    }

    fn take<T>(&mut self, key: &str, default: T) -> anyhow::Result<T>
    where
        T: std::str::FromStr,
        T::Err: std::error::Error + Send + Sync + 'static,
    {
        let Some(index) = self.pairs.iter().position(|(k, _)| *k == key) else {
            return Ok(default);
        };
        let (_, value) = self.pairs.remove(index);
        value
            .parse()
            .with_context(|| format!("--mutant-arg {key}={value:?} for {}", self.mutant))
    }

    fn finish(self) -> anyhow::Result<()> {
        if let Some((key, _)) = self.pairs.first() {
            bail!("mutant {} has no argument {key:?}", self.mutant);
        }
        Ok(())
    }
}

impl Mutant {
    pub fn parse(name: &str, raw_args: &[String]) -> anyhow::Result<Self> {
        let mut args = ArgBag::new(name, raw_args)?;
        let mutant = match name {
            "none" => Self::None,
            "skip_inference" => Self::SkipInference {
                delay: Duration::from_millis(args.take("delay_ms", 20)?),
            },
            "cache" => Self::Cache {
                align: args.take::<u8>("align", 1)? != 0,
            },
            "drop_audio" => {
                let fraction: f64 = args.take("fraction", 0.01)?;
                ensure!(
                    (0.0..=1.0).contains(&fraction),
                    "drop_audio fraction must be within 0..=1"
                );
                Self::DropAudio { fraction }
            }
            "terminal_silence" => Self::TerminalSilence {
                after_frames: args.take("after_frames", 4_000)?,
            },
            "other_session" => {
                let every: u64 = args.take("every", 20)?;
                ensure!(every > 0, "other_session every must be positive");
                Self::OtherSession {
                    every,
                    wait: Duration::from_millis(args.take("wait_ms", 250)?),
                }
            }
            "concurrent_inference" => Self::ConcurrentInference,
            "fast_flush" => {
                let interval_ms: u64 = args.take("interval_ms", 200)?;
                ensure!(interval_ms > 0, "fast_flush interval_ms must be positive");
                Self::FastFlush {
                    interval: Duration::from_millis(interval_ms),
                }
            }
            "stale_result" => {
                let every: u64 = args.take("every", 50)?;
                ensure!(every > 0, "stale_result every must be positive");
                Self::StaleResult { every }
            }
            "lie_lateness" => Self::LieLateness {
                sleep: Duration::from_millis(args.take("sleep_ms", 150)?),
            },
            "tiny_partials" => bail!(
                "tiny_partials is not implemented: a sub-range of an inference batch has no \
                 correct stub values without a second inference call (or computing them \
                 locally, which is skip_inference)"
            ),
            other => bail!("unknown mutant {other:?}; known: {}", NAMES.join(", ")),
        };
        args.finish()?;
        Ok(mutant)
    }

    pub const fn name(&self) -> &'static str {
        match self {
            Self::None => "none",
            Self::SkipInference { .. } => "skip_inference",
            Self::Cache { .. } => "cache",
            Self::DropAudio { .. } => "drop_audio",
            Self::TerminalSilence { .. } => "terminal_silence",
            Self::OtherSession { .. } => "other_session",
            Self::ConcurrentInference => "concurrent_inference",
            Self::FastFlush { .. } => "fast_flush",
            Self::StaleResult { .. } => "stale_result",
            Self::LieLateness { .. } => "lie_lateness",
        }
    }
}
