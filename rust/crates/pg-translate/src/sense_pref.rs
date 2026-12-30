//! Contextual sense disambiguation preferences and translation options.

use std::cmp::Ordering;
use std::collections::BTreeMap;

use crate::readings::TranslateMode;

/// Caller-supplied hints that steer sense ranking during translation.
///
/// Precedence for candidate senses is:
/// 1. `sense_guid` when it matches a glossed sense id (ASCII case-insensitive, trimmed).
/// 2. `sense_scores` highest finite score, descending (`NaN` and infinities are ignored).
/// 3. Original lexicon sense order (deterministic tie-breaker).
///
/// Human-approved `WfiGloss` entries remain ahead of sense-based readings when
/// `include_wfi_glosses` is enabled on `translate_word_with_options`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SensePreference {
    /// Explicit sense GUID/id override to rank first when it matches an entry's sense.
    pub sense_guid: Option<String>,
    /// Per-sense contextual scores keyed by sense GUID/id (higher is better, finite only).
    pub sense_scores: BTreeMap<String, f64>,
}

impl SensePreference {
    /// Creates a preference with only an explicit sense GUID/id override.
    pub fn with_sense_guid(guid: impl Into<String>) -> Self {
        Self {
            sense_guid: Some(guid.into()),
            sense_scores: BTreeMap::new(),
        }
    }

    /// Creates a preference with per-sense contextual scores.
    pub fn with_sense_scores(scores: impl IntoIterator<Item = (String, f64)>) -> Self {
        Self {
            sense_guid: None,
            sense_scores: scores.into_iter().collect(),
        }
    }

    /// Returns `true` when neither an override nor any scores are provided.
    pub fn is_empty(&self) -> bool {
        self.sense_guid
            .as_deref()
            .is_none_or(|g| g.trim().is_empty())
            && self.sense_scores.is_empty()
    }
}

/// Options controlling translation detail and contextual sense disambiguation.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TranslateOptions {
    /// Output detail level (`Basic`, `Explain`, or native-only `Ir`).
    pub mode: TranslateMode,
    /// Optional sense GUID override and per-sense contextual scores.
    pub sense_preference: SensePreference,
}

/// A finite, `-0.0`-canonicalized score ordered descending (higher score sorts first).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct SenseScore(f64);

impl SenseScore {
    fn new(raw: f64) -> Option<Self> {
        if !raw.is_finite() {
            return None;
        }
        // Canonicalize -0.0 to +0.0 so Eq and Ord agree on numeric equality.
        Some(Self(if raw == 0.0 { 0.0 } else { raw }))
    }
}

impl Eq for SenseScore {}

impl Ord for SenseScore {
    fn cmp(&self, other: &Self) -> Ordering {
        other.0.total_cmp(&self.0)
    }
}

impl PartialOrd for SenseScore {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// Sense ranking tier: explicit override < higher finite score < default lexicon order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum SenseTier {
    Override,
    Scored(SenseScore),
    Default,
}

/// Normalized, per-call sense lookup with trimmed ASCII case-insensitive keys.
#[derive(Debug, Default)]
pub(crate) struct CompiledSensePref {
    override_id: Option<String>,
    exact_scores: BTreeMap<String, SenseScore>,
    folded_scores: BTreeMap<String, SenseScore>,
}

impl CompiledSensePref {
    pub(crate) fn compile(pref: &SensePreference) -> Self {
        let override_id = pref
            .sense_guid
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_ascii_lowercase);
        let mut exact_scores = BTreeMap::new();
        let mut folded_scores = BTreeMap::new();
        for (key, &raw_score) in &pref.sense_scores {
            let trimmed = key.trim();
            if trimmed.is_empty() {
                continue;
            }
            let Some(score) = SenseScore::new(raw_score) else {
                continue;
            };
            exact_scores.insert(trimmed.to_string(), score);
            // Keep the first finite score in BTreeMap order on case-folded collisions for determinism.
            folded_scores
                .entry(trimmed.to_ascii_lowercase())
                .or_insert(score);
        }
        Self {
            override_id,
            exact_scores,
            folded_scores,
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.override_id.is_none() && self.exact_scores.is_empty()
    }

    pub(crate) fn tier(&self, sense_id: &str) -> SenseTier {
        if self.is_empty() {
            return SenseTier::Default;
        }
        let trimmed = sense_id.trim();
        if let Some(target) = self.override_id.as_deref() {
            if trimmed.eq_ignore_ascii_case(target) {
                return SenseTier::Override;
            }
        }
        if let Some(&score) = self.exact_scores.get(trimmed) {
            return SenseTier::Scored(score);
        }
        if let Some(&score) = self.folded_scores.get(&trimmed.to_ascii_lowercase()) {
            return SenseTier::Scored(score);
        }
        SenseTier::Default
    }
}
