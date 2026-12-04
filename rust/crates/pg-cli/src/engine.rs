//! Explicit CLI engine selection and opt-in completion metadata.

use pg_parse::ParseOutcome;
use serde::Serialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Engine {
    Hc,
    /// The compiled foma proposer, quarantined by ADR 0019: exists only in an `old-fst` build.
    #[cfg(feature = "old-fst")]
    Fst,
}

/// Whether the batch asked for the quarantined FST engine; always false without `old-fst`.
pub(crate) fn is_fst(engine: Option<Engine>) -> bool {
    #[cfg(feature = "old-fst")]
    {
        engine == Some(Engine::Fst)
    }
    #[cfg(not(feature = "old-fst"))]
    {
        let _ = engine;
        false
    }
}

impl Engine {
    pub(crate) fn parse(value: &str) -> Result<Self, String> {
        match value {
            "hc" => Ok(Self::Hc),
            #[cfg(feature = "old-fst")]
            "fst" => Ok(Self::Fst),
            _ => Err(crate::cli_error::usage(format!(
                "invalid --engine: {value} (expected {})",
                if cfg!(feature = "old-fst") {
                    "hc|fst"
                } else {
                    "hc"
                }
            ))),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Completion {
    engine: Engine,
    capped: bool,
    timed_out: bool,
    capture_capped: bool,
    word_mem_capped: bool,
    invalid_shape: bool,
}

impl Completion {
    pub(crate) fn new(engine: Engine, outcome: &ParseOutcome) -> Self {
        Self {
            engine,
            capped: outcome.capped,
            timed_out: outcome.timed_out,
            capture_capped: outcome.capture_capped,
            word_mem_capped: outcome.word_mem_capped,
            invalid_shape: outcome.invalid_shape,
        }
    }
}
