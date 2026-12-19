//! The one vocabulary every op uses to say why it stopped early.

use serde::Serialize;

/// Why an op returned before it finished. An answer that carries one is a `result` with `complete: false`
/// (a parse says it as `status`), never an `error`. The wire codes are stable: a code is never renamed or re-meant,
/// and `docs/formats/serve-protocol.md` lists them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum StopReason {
    /// The work-step bound was spent.
    WorkLimit,
    /// The wall-clock bound passed.
    Deadline,
    /// The memory bound was spent.
    MemoryLimit,
    /// A `cancel` request, or the host's cancel flag, stopped it.
    Cancelled,
    /// `match`: one word has more matches than `maxMatchesPerWord`.
    MatchCap,
    /// `match`: the request reached its total match cap.
    TotalMatchCap,
    /// `generate`: the allomorph choices alone exceed the work bound.
    SeedProductExceedsBudget,
    /// `generate`: the trace-node budget is spent.
    TraceLimit,
    /// `generate`: `maxSeeds` seeds were tried.
    SeedLimit,
    /// `suggest`: `maxSuggestions` suggestions were found, and cheaper or later candidates were left untried.
    MaxSuggestions,
    /// `stems`: more stem choices were found than the answer carries, or the search stopped once the answer's choices could no longer be outranked; the rest were dropped or never tried.
    MaxChoices,
    /// `stems`: more (analysis word, class) pairs were possible than one proposal tries.
    ClassesCapped,
    /// `suggest`: a `partial` frame sent while the search goes on; the final `result` for the same `id` follows.
    Stage,
}

impl StopReason {
    /// Every reason, in the order the docs list them.
    pub const ALL: [StopReason; 13] = [
        Self::WorkLimit,
        Self::Deadline,
        Self::MemoryLimit,
        Self::Cancelled,
        Self::MatchCap,
        Self::TotalMatchCap,
        Self::SeedProductExceedsBudget,
        Self::TraceLimit,
        Self::SeedLimit,
        Self::MaxSuggestions,
        Self::MaxChoices,
        Self::ClassesCapped,
        Self::Stage,
    ];

    /// The code as it is written on the wire.
    pub const fn code(self) -> &'static str {
        match self {
            Self::WorkLimit => "work_limit",
            Self::Deadline => "deadline",
            Self::MemoryLimit => "memory_limit",
            Self::Cancelled => "cancelled",
            Self::MatchCap => "match_cap",
            Self::TotalMatchCap => "total_match_cap",
            Self::SeedProductExceedsBudget => "seed_product_exceeds_budget",
            Self::TraceLimit => "trace_limit",
            Self::SeedLimit => "seed_limit",
            Self::MaxSuggestions => "max_suggestions",
            Self::MaxChoices => "max_choices",
            Self::ClassesCapped => "classes_capped",
            Self::Stage => "stage",
        }
    }

    /// The codes of `reasons`, for an op's `--describe` entry.
    pub fn codes(reasons: &[StopReason]) -> Vec<&'static str> {
        reasons.iter().map(|r| r.code()).collect()
    }

    /// The reason a bounded search stopped for, from the flags its budget latched. Cancel outranks the clock, the clock
    /// outranks memory, memory outranks the work count: the order the budget's own stops happen in.
    pub fn of_budget(cancelled: bool, timed_out: bool, memory: bool) -> Self {
        if cancelled {
            Self::Cancelled
        } else if timed_out {
            Self::Deadline
        } else if memory {
            Self::MemoryLimit
        } else {
            Self::WorkLimit
        }
    }
}

#[cfg(feature = "screen-runtime")]
impl From<pg_cascade::InterruptReason> for StopReason {
    fn from(reason: pg_cascade::InterruptReason) -> Self {
        match reason {
            pg_cascade::InterruptReason::Cancelled => Self::Cancelled,
            pg_cascade::InterruptReason::Deadline => Self::Deadline,
        }
    }
}

impl From<pg_parse::morpher::TracedStopReason> for StopReason {
    fn from(reason: pg_parse::morpher::TracedStopReason) -> Self {
        use pg_parse::morpher::TracedStopReason as T;
        match reason {
            T::SeedProductExceedsBudget { .. } => Self::SeedProductExceedsBudget,
            T::WorkLimit { .. } => Self::WorkLimit,
            T::Deadline => Self::Deadline,
            T::TraceLimit { .. } => Self::TraceLimit,
            T::SeedLimit { .. } => Self::SeedLimit,
            T::MemoryLimit => Self::MemoryLimit,
            T::Cancelled => Self::Cancelled,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    /// The wire codes. A change here is a protocol change.
    const PINNED: [(StopReason, &str); 13] = [
        (StopReason::WorkLimit, "work_limit"),
        (StopReason::Deadline, "deadline"),
        (StopReason::MemoryLimit, "memory_limit"),
        (StopReason::Cancelled, "cancelled"),
        (StopReason::MatchCap, "match_cap"),
        (StopReason::TotalMatchCap, "total_match_cap"),
        (
            StopReason::SeedProductExceedsBudget,
            "seed_product_exceeds_budget",
        ),
        (StopReason::TraceLimit, "trace_limit"),
        (StopReason::SeedLimit, "seed_limit"),
        (StopReason::MaxSuggestions, "max_suggestions"),
        (StopReason::MaxChoices, "max_choices"),
        (StopReason::ClassesCapped, "classes_capped"),
        (StopReason::Stage, "stage"),
    ];

    #[test]
    fn every_reason_has_one_unique_stable_code() {
        assert_eq!(StopReason::ALL.len(), PINNED.len());
        let mut seen = HashSet::new();
        for (reason, pinned) in PINNED {
            assert!(StopReason::ALL.contains(&reason), "{pinned} is not in ALL");
            assert_eq!(reason.code(), pinned);
            assert_eq!(serde_json::to_value(reason).unwrap(), pinned);
            assert!(seen.insert(pinned), "{pinned} is used twice");
        }
    }

    #[test]
    fn every_generation_stop_reason_keeps_its_code() {
        use pg_parse::morpher::TracedStopReason as T;
        for traced in [
            T::SeedProductExceedsBudget { limit: 1 },
            T::WorkLimit { limit: 1 },
            T::Deadline,
            T::TraceLimit { limit: 1 },
            T::SeedLimit { limit: 1 },
            T::MemoryLimit,
            T::Cancelled,
        ] {
            assert_eq!(StopReason::from(traced).code(), traced.code());
        }
    }
}
