//! One fuzz sweep run as several independent tests, each over a seed range, with its whole-sweep floors left to `fuzz-part-floors.py`.

use super::features::Feature;
use super::gate::{GateConfig, Report, FULL_SEEDS};

/// The parts every sweep is split into, as `lo..hi` of the nominal seed range; seeds 53, 67, 85, 136 and 205 cost most of a full sweep, so no part holds much over a minute.
pub const FUZZ_PARTS: [(u64, u64); 5] = [(0, 67), (67, 85), (85, 136), (136, 205), (205, 250)];

/// The parts of the conformance-grammar sweep other than the heavy grammars, as `lo..hi` of the nominal range over the sorted remaining fixtures.
pub const CONFORMANCE_REST_PARTS: [(u64, u64); 1] = [(0, 250)];

/// The sweep's position of window index `i`, in the nominal `0..span` the parts' `[lo, hi)` are fractions of.
fn position(whole: &GateConfig, i: u64) -> (u64, u64) {
    if whole.stride == 1 {
        (i, whole.seeds)
    } else {
        // A one-eighth sample of the nominal range: the window's seeds are the nominal seeds themselves.
        (whole.start % whole.stride + i * whole.stride, FULL_SEEDS)
    }
}

/// The part `[lo, hi)` of `whole`: the window indices whose position `p` of `span` has `lo <= p * FULL_SEEDS / span < hi`.
pub fn part_config(whole: &GateConfig, lo: u64, hi: u64) -> GateConfig {
    let owned = |i: u64| {
        let (p, span) = position(whole, i);
        lo * span <= p * FULL_SEEDS && p * FULL_SEEDS < hi * span
    };
    let first = (0..whole.seeds).find(|&i| owned(i)).unwrap_or(whole.seeds);
    let end = (first..whole.seeds)
        .find(|&i| !owned(i))
        .unwrap_or(whole.seeds);
    GateConfig {
        start: whole.start + first * whole.stride,
        seeds: end - first,
        ..whole.clone()
    }
}

/// The items `first..end` of a list of `n` that the part `[lo, hi)` owns, by the same rule as `part_config`.
pub fn index_range(n: u64, lo: u64, hi: u64) -> std::ops::Range<usize> {
    let whole = GateConfig {
        start: 0,
        seeds: n,
        stride: 1,
        ..GateConfig::from_env()
    };
    let part = part_config(&whole, lo, hi);
    part.start as usize..(part.start + part.seeds) as usize
}

/// The seeds of a window, in order.
pub fn seeds_of(cfg: &GateConfig) -> Vec<u64> {
    (0..cfg.seeds).map(|i| cfg.start + i * cfg.stride).collect()
}

/// What the whole sweep must show, checked over all parts together.
#[derive(Default)]
pub struct Floors {
    /// A fuzz sweep over generated grammars: a T2 word ran, and some grammar was in-bound with an analysed word.
    pub sweep: bool,
    /// Per feature: the fewest in-bound grammars and words HC applied it on.
    pub features: Vec<(Feature, usize, usize)>,
    /// Groups of features whose in-bound grammars together must reach a count.
    pub sums: Vec<(Vec<Feature>, usize)>,
    /// The fewest grammars whose interior rules read a private closure row (W9), if checked.
    pub private_rows_min: Option<usize>,
    /// Named counts the parts' `counts` must sum to at least.
    pub totals: Vec<(&'static str, usize)>,
}

/// Prints the part's `FUZZ_PART` line. `group` names the sweep (`w5`), `whole` is its full window (before the split), and `lo..hi` the part.
pub fn emit(
    group: &str,
    (lo, hi): (u64, u64),
    whole: &GateConfig,
    report: &Report,
    floors: &Floors,
    private_rows: Option<usize>,
    counts: &[(&str, usize)],
) {
    let name = |f: &Feature| format!("{f:?}");
    let per_feature: serde_json::Map<String, serde_json::Value> = report
        .per_feature
        .iter()
        .map(|(f, c)| {
            (
                name(f),
                serde_json::json!([c.inbound_grammars, c.applied_words]),
            )
        })
        .collect();
    let line = serde_json::json!({
        "group": group,
        "lo": lo,
        "hi": hi,
        "full": whole.is_full(),
        "window_seeds": whole.seeds,
        "inbound": report.inbound,
        "words_with_analysis": report.words_with_analysis,
        "t2_checked": report.t2_checked,
        "per_feature": per_feature,
        "private_rows": private_rows,
        "counts": counts.iter().cloned().collect::<std::collections::BTreeMap<_, _>>(),
        "floors": {
            "features": floors.features.iter().map(|(f, i, a)| (name(f), serde_json::json!([i, a]))).collect::<serde_json::Map<_, _>>(),
            "sums": floors.sums.iter().map(|(fs, n)| serde_json::json!({"features": fs.iter().map(name).collect::<Vec<_>>(), "min_inbound": n})).collect::<Vec<_>>(),
            "sweep": floors.sweep,
            "private_rows_min": floors.private_rows_min,
            "totals": floors.totals.iter().cloned().collect::<std::collections::BTreeMap<_, _>>(),
        },
    });
    println!("FUZZ_PART {line}");
}

/// Declares one test per part of a sweep. `$name` must end in `<noun>_<lo>_<last>` for the part's `lo..hi`; the test asserts it, so a name cannot drift from its range.
#[allow(unused_macros)]
macro_rules! fuzz_part_tests {
    ($run:path, $parts:path, $noun:literal; $($name:ident: $lo:literal..$hi:literal;)*) => {
        $(
            #[test]
            fn $name() {
                let want = format!("{}_{:03}_{:03}", $noun, $lo, $hi - 1);
                assert!(stringify!($name).ends_with(&want), "{} does not name {want}", stringify!($name));
                assert!($parts.contains(&($lo, $hi)), "{} is not one of {}", stringify!($name), stringify!($parts));
                $run($lo, $hi);
            }
        )*
    };
}

#[allow(unused_imports)]
pub(crate) use fuzz_part_tests;
