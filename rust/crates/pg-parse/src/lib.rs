//! The Morpher pipeline: segment → analyze (unapply) → lexical lookup →
//! synthesize (confirm) → dedup → canonical order → morpheme sequences out.
//!
//! This is the only crate `pg-ffi` and `pg-cli` call; everything below it is engine-internal
//! and free to change shape under the parity gates.
#![forbid(unsafe_code)]

// The tests under tests/ compile into this library's own test program, so testing the crate links one program.
#[cfg(test)]
extern crate self as pg_parse;
#[cfg(test)]
#[path = "../tests/harnesses/all.rs"]
mod integration;

pub mod alt_yield;
pub mod batch;
pub mod bounded;
pub mod compound_split;
pub mod engine_config;
pub mod guess;
pub mod identity;
mod lookup_replay;
pub mod morpher;
pub mod overlay;
pub mod parse_morph;
pub mod partials;
pub use partials::PartialAnalysis;
pub mod phonology;
pub mod pins;
mod root_answers;
mod root_search_cache;
pub mod root_trie;
pub mod source_identity;
pub mod surface;
pub mod unsegmentable;
pub mod why_not;

pub use batch::{hc_parse_batch, hc_parse_batch_notify, run_in_ticket_order, BatchWordOutcome};
pub use compound_split::{listed_entry_splits, COMPOUND_SPLIT_CAPABILITY, COMPOUND_SPLIT_FIELD};
pub use engine_config::EngineConfig;
pub use identity::{AnalysisIdentity, IdentityError, MorphemeKey, IDENTITY_PROFILE};
pub use morpher::options::{ParseOptions, ParseRun, SettleRank};
pub use morpher::outcome::{
    GuessRefusalReason, MatchedListedStem, ParseOutcome, RefusedListedStemGuess, StopReasons,
    TracedSynthesisOutcome, WildcardReport,
};
pub use morpher::{
    GenMorpheme, GenerateWordsOutcome, GenerateWordsStopReason, Morpher, SynthesisBudget,
};
pub use overlay::{RootAuthority, SuppliedRoot, SuppliedRootOverlay};
pub use parse_morph::{
    project_parse_analyses, project_parse_analysis, project_parse_analysis_occurrences,
    project_parse_analysis_with_morphemes, project_parse_analysis_with_occurrences, ParseAnalysis,
    ParseMorph, ParseMorphOccurrence, ParseProjectionError, ProjectedMorphs,
    PARSE_ANALYSIS_PROFILE, PARSE_ANALYSIS_SCHEMA_VERSION,
};
pub use pg_fst::work::{CancelFlag, MemoOverflow, MemoTable, DEFAULT_MEMO_CAP_BYTES};
pub use phonology::{
    measure_phonology, PhonologyCompletion, PhonologyContext, PhonologyMeasurement,
    PhonologyRequest, PhonologyResult, PhonologyStopReason, PhonologyUnavailableReason,
};
pub use root_trie::{PrefixRootWalks, RootAllomorphIndex, RootAllomorphTrie};
pub use unsegmentable::UnsegmentableAt;

/// One analysis of a word: ordered morpheme ids, the root's index within that sequence, and an
/// optional part-of-speech id — the Rust mirror of C# `WordAnalysis` (Morpher.cs:637).
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WordAnalysis<Mpr = pg_grammar_model::model::MprSet> {
    pub morpheme_ids: Vec<u32>,
    /// Every final annotation record in surface order, including repeated applications and
    /// multiple runs emitted by a circumfix.
    pub morph_occurrences: Vec<MorphOccurrence>,
    pub root_morpheme_index: i32,
    pub pos_id: Option<u32>,
    pub syn_fs: pg_featstruct::FeatureStruct,
    pub mpr: Mpr,
    /// P11 §4.1: whether this analysis came from the guess branch (`Morpher::parse_word_opts`
    /// with `ParseOptions.guess_root = true`, on a total normal-lexicon miss). Always equal to
    /// the owning `ParseOutcome.guessed` today (the branch is all-or-nothing), but carried
    /// per-analysis too since the wire format shouldn't bake in that coupling (`pg-ffi`'s eventual
    /// consumer reads one `WordAnalysis` at a time). `morpheme_ids` carries `AllomorphId::GUESSED`/
    /// `MorphemeId::GUESSED`'s numeric value (`u32::MAX`) for the fabricated root's own slot when
    /// `guessed` is true — no separate sentinel handling needed here, the id just passes through.
    pub guessed: bool,
    /// Exact text carried by a fabricated guessed root, when this analysis contains one.
    pub guessed_string: Option<String>,
    /// The lexical pattern a guessed root was fabricated from; C# copies its allomorph's and
    /// entry's properties onto the guess, so a FieldWorks host reports the pattern's MoForm and MSA.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guessed_pattern: Option<GuessedPattern>,
    pub provenance: AnalysisProvenance,
    /// Self-contained root payload for regeneration when provenance is supplied.
    pub supplied_root: Option<SuppliedRoot<Mpr>>,
    /// Runtime supplied payload aligned one-for-one with `morpheme_ids`.
    pub morpheme_roots: Vec<Option<SuppliedRoot<Mpr>>>,
    /// Replay plan for a compound reading whose non-head carries affixes (#905, #1662).
    /// Omitted when no non-head in `Word::non_heads()` has affix rules.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compound_plan: Option<CompoundPlan>,
}

impl<Mpr> WordAnalysis<Mpr> {
    /// Converts every MPR field, including both nested root payload locations.
    pub fn try_map_mpr<E>(
        self,
        mut map: impl FnMut(Mpr) -> Result<pg_grammar_model::model::MprSet, E>,
    ) -> Result<WordAnalysis, E> {
        Ok(WordAnalysis {
            morpheme_ids: self.morpheme_ids,
            morph_occurrences: self.morph_occurrences,
            root_morpheme_index: self.root_morpheme_index,
            pos_id: self.pos_id,
            syn_fs: self.syn_fs,
            mpr: map(self.mpr)?,
            guessed: self.guessed,
            guessed_string: self.guessed_string,
            guessed_pattern: self.guessed_pattern,
            provenance: self.provenance,
            supplied_root: self
                .supplied_root
                .map(|root| root.try_map_mpr(&mut map))
                .transpose()?,
            morpheme_roots: self
                .morpheme_roots
                .into_iter()
                .map(|root| root.map(|root| root.try_map_mpr(&mut map)).transpose())
                .collect::<Result<_, E>>()?,
            compound_plan: self.compound_plan,
        })
    }
}

/// Replay plan for a compound reading whose non-head carries affixes (#905, #1662).
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CompoundPlan {
    /// Head-side trail slots in outermost-first (analysis) order.
    /// `Some(id)` names an `MRuleId` (`AffixProcess`, `Realizational`, or `Compounding`);
    /// `None` is a wildcard compounding slot. Each compounding slot consumes the next
    /// entry from `non_heads` in LIFO order (matching `Word::non_head_app_index`).
    pub head_rules: Vec<Option<u32>>,
    /// Every entry of `Word::non_heads()` in push order (0..len).
    /// Bare non-heads inside a mixed nested compound carry `rules: []`.
    pub non_heads: Vec<NonHeadPlan>,
}

/// One non-head member inside a [`CompoundPlan`].
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NonHeadPlan {
    /// Root allomorph ordinal (`AllomorphOwner::Root`) for the non-head.
    pub root_allomorph_id: u32,
    /// Non-head affix steps in outermost-first (analysis) order, excluding the trailing
    /// compounding rule appended by `guided_synth`.
    pub rules: Vec<NonHeadRule>,
}

/// One affix rule step on a [`NonHeadPlan`].
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NonHeadRule {
    pub rule_id: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allomorph_id: Option<u32>,
}

/// Dense ids of the lexical-pattern root allomorph and its owning morpheme behind a guessed root.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GuessedPattern {
    pub allomorph_id: u32,
    pub morpheme_id: u32,
}

/// Dense runtime identity and surface position for one final annotation record.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MorphOccurrence {
    pub allomorph_id: u32,
    pub morpheme_id: u32,
    pub order: u32,
    /// Shared id for pieces split from one affix or root application; omitted when `NO_APPLICATION` (255) or absent in legacy JSON.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub application: Option<u8>,
    /// True only for `MorphStatus::SubsumedChild` records, which take their host's range and never share an application.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subsumed: Option<bool>,
}

impl MorphOccurrence {
    /// Whether `other` is a piece of the same application as `self` (non-subsumed, same allomorph, matching `Some(application)`).
    pub fn shares_application(&self, other: &Self) -> bool {
        self.subsumed != Some(true)
            && other.subsumed != Some(true)
            && self.allomorph_id == other.allomorph_id
            && self.application.is_some()
            && self.application == other.application
    }
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum AnalysisProvenance {
    Grammar,
    Supplied {
        entry_id: String,
    },
    SuppliedOverride {
        entry_id: String,
        overridden_grammar_entry_id: String,
    },
    Guessed,
}

/// The canonical signature of a result set, matching the C# `BatchCommand` protocol exactly so
/// existing managed golden TSVs are directly reusable (plan §8 layer 0). Per analysis:
/// `join("+", morpheme string ids) + "|" + surface`; the set is sorted and joined with `;`;
/// an empty set is `"-"`.
///
/// Deliberately **not** deduped: C#'s own gold reference legitimately repeats identical-looking
/// rendered strings for genuinely distinct underlying analyses (e.g. Sena `mbali` →
/// `++|[mn]+?bal+?i` ×9, `+|[mn]+?bali` ×6, in both `parity-out/golden/*/sena-*.tsv`; same
/// phenomenon covers the free-fluctuation case in
/// `free_fluctuation_gate.rs`). This was flagged as a tear-out candidate
/// (rust-optimizations-phase2.md T-B) and rejected after a dedup attempt broke that gate — the
/// duplicate count is real signal, not byte-parity noise. See
/// `identical_rendered_signatures_are_kept_not_deduped` below.
pub fn result_signature(analyses: &[(String, String)]) -> String {
    if analyses.is_empty() {
        return "-".to_string();
    }
    result_multiset(analyses).join(";")
}

/// The sorted, non-deduped entries `result_signature` joins — exposed separately so a caller (the
/// conformance replay) can compare multiplicities directly instead of re-parsing the joined string.
pub fn result_multiset(analyses: &[(String, String)]) -> Vec<String> {
    let mut sigs: Vec<String> = analyses
        .iter()
        .map(|(morphs, surface)| format!("{morphs}|{surface}"))
        .collect();
    sigs.sort();
    sigs
}

#[cfg(test)]
mod tests;
