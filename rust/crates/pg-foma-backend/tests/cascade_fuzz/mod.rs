//! Fuzz harness for the cascade backend: seeded grammar generator plus the gate against plain HC.

// Some switches and candidate hooks are read only by candidates that implement them.
#![allow(dead_code, clippy::enum_variant_names)]

pub mod alphabet;
pub mod features;
pub mod gate;
pub mod gen;
pub mod hc;
pub mod rng;

/// `len` seeds: `start`, `start + stride`, and so on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SeedWindow {
    pub start: u64,
    pub len: u64,
    pub stride: u64,
}

/// How much of each heavy fuzz sweep a run covers: the one knob `PANGLOSS_FUZZ_SCALE`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FuzzScale {
    /// Every seed. Set by the merge queue.
    Full,
    /// Every eighth seed, the ones congruent to `window` modulo eight: a few seeds cost most of the time, and a contiguous block would give one pull request all of them. Unset, and a local run, is window 0.
    Small { window: u64 },
}

/// The divisor of a small run: it covers `1/SMALL_FRACTION` of the seeds.
pub const SMALL_FRACTION: u64 = 8;

impl FuzzScale {
    /// `full`, `small`, or `small@<hex commit>`: the commit picks the window, so successive pull
    /// requests cover different seeds and every window lies inside the full range.
    pub fn parse(value: Option<&str>) -> FuzzScale {
        let value = value.unwrap_or("small").trim();
        if value == "full" {
            return FuzzScale::Full;
        }
        let window = value
            .strip_prefix("small@")
            .and_then(|sha| sha.get(..8))
            .and_then(|head| u64::from_str_radix(head, 16).ok())
            .map_or(0, |n| n % SMALL_FRACTION);
        FuzzScale::Small { window }
    }

    pub fn is_full(self) -> bool {
        self == FuzzScale::Full
    }

    /// The seeds of a sweep whose full count is `full_seeds`; the eight windows partition `0..full_seeds`.
    pub fn seed_window(self, full_seeds: u64) -> SeedWindow {
        match self {
            FuzzScale::Full => SeedWindow {
                start: 0,
                len: full_seeds,
                stride: 1,
            },
            FuzzScale::Small { window } => SeedWindow {
                start: window,
                len: full_seeds.saturating_sub(window).div_ceil(SMALL_FRACTION),
                stride: SMALL_FRACTION,
            },
        }
    }

    /// Whether item `index` of a sweep of eight or more independent items runs: all of them at full
    /// scale, those congruent to the window modulo eight at small.
    pub fn runs_item(self, index: usize) -> bool {
        match self {
            FuzzScale::Full => true,
            FuzzScale::Small { window } => index as u64 % SMALL_FRACTION == window,
        }
    }
}

/// The scale this process runs at, from `PANGLOSS_FUZZ_SCALE`.
pub fn fuzz_scale() -> FuzzScale {
    FuzzScale::parse(std::env::var("PANGLOSS_FUZZ_SCALE").ok().as_deref())
}
