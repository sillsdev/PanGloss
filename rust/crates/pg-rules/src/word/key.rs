//! The canonical dedup key for a `Word` and the borrowed fields it is built from.

use super::*;

/// Canonical dedup key for `Word`, retaining the source-bearing morph trail as well as the engine
/// state. The cascades and the stratum orchestrator dedup on this key; `AnalysisStateKey`
/// remains the separate rule-state identity the merge fold uses.
///
/// The state fields follow C# `Word.ValueEquals` (Word.cs:537-545), while `morphs` is retained so
/// two candidates with the same rendered shape but different selected source allomorphs, MSA,
/// inflection type, or annotation order cannot disappear before structured projection.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct WordKey {
    shape: Shape,
    real_fs: FeatureStruct,
    morphs: Vec<MorphKey>,
    stretched_ends: Vec<((AllomorphId, u16, u16), u32)>,
    non_heads: Vec<WordKey>,
    /// Each consumed member's features: two compounding rules that state different forms for one member differ only here, and the member's stem name answers to them (divergence 142).
    non_head_syn_fs: Vec<FeatureStruct>,
    non_head_app_index: i32,
    stratum: StratumId,
    root_allomorph: Option<AllomorphId>,
    root_realization: Option<String>,
    trail: SlotView,
    applied_realizational_rules: Vec<MorphemeId>,
    mrule_app_index: i32,
    is_last_applied_rule_final: Option<bool>,
    final_template_state: FinalTemplateState,
}

// C layout keeps defined fields at bytes 8..16, see MorphRecord.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[repr(C)]
struct MorphKey {
    allomorph: AllomorphId,
    morpheme: MorphemeId,
    order: u32,
    status: MorphStatus,
    runtime_identity: Option<String>,
}

/// The fields a `WordKey` is taken from, borrowed from wherever they are held: a stored word that repeats most of another word keeps only its own fields, and its key is still read in place.
#[derive(Clone, Copy)]
pub(crate) struct KeyFields<'a> {
    pub shape: &'a Shape,
    pub trail: &'a Trail,
    pub mrule_app_index: i32,
    pub final_template_state: FinalTemplateState,
    /// The word every other key field is read from.
    pub rest: &'a Word,
}

impl<'a> KeyFields<'a> {
    pub(crate) fn of(w: &'a Word) -> Self {
        KeyFields {
            shape: &w.shape,
            trail: &w.trail,
            mrule_app_index: w.mrule_app_index,
            final_template_state: w.flags.final_template_state,
            rest: w,
        }
    }
}

impl WordKey {
    /// Whether `w.dedup_key()` would equal this key, answered by reading `w` in place so no key is built. This is what lets a dedup index hold hash and position only instead of a second copy of every word's key; `tests::matches_agrees_with_key_equality` holds it to `==`.
    pub fn matches(&self, w: &Word) -> bool {
        self.matches_fields(&KeyFields::of(w))
    }

    /// `matches` against the word these fields describe.
    pub(crate) fn matches_fields(&self, f: &KeyFields<'_>) -> bool {
        let w = f.rest;
        self.trail.matches(f.trail)
            && self.non_head_app_index == w.non_head_app_index
            && self.stratum == w.stratum
            && self.root_allomorph == w.root_allomorph
            && self.mrule_app_index == f.mrule_app_index
            && self.is_last_applied_rule_final == w.flags.is_last_applied_rule_final
            && self.final_template_state == f.final_template_state
            && self.root_realization.as_deref() == w.root_runtime_id()
            && self.applied_realizational_rules == w.applied_realizational_rules()
            && self.morphs.len() == w.morphs.len()
            && self.morphs.iter().zip(&w.morphs).all(|(k, m)| {
                k.allomorph == m.allomorph
                    && k.morpheme == m.morpheme
                    && k.order == m.order
                    && k.status == m.status
                    && k.runtime_identity.as_deref() == runtime_id(m.runtime_root.as_deref())
            })
            && self.stretched_ends == w.extras.stretched_ends()
            && self.non_heads.len() == w.non_heads().len()
            && self
                .non_heads
                .iter()
                .zip(w.non_heads())
                .all(|(k, nh)| k.matches(nh))
            && self.non_head_syn_fs.len() == w.non_heads().len()
            && self
                .non_head_syn_fs
                .iter()
                .zip(w.non_heads())
                .all(|(k, nh)| *k == nh.syn_fs)
            && self.real_fs == w.real_fs
            && self.shape == *f.shape
    }

    /// The key of the word these fields describe.
    pub(crate) fn of(f: &KeyFields<'_>) -> WordKey {
        let w = f.rest;
        WordKey {
            shape: f.shape.clone(),
            real_fs: w.real_fs.clone(),
            morphs: w
                .morphs
                .iter()
                .map(|morph| MorphKey {
                    allomorph: morph.allomorph,
                    morpheme: morph.morpheme,
                    order: morph.order,
                    status: morph.status,
                    runtime_identity: runtime_id(morph.runtime_root.as_deref()).map(str::to_owned),
                })
                .collect(),
            stretched_ends: w.extras.stretched_ends().to_vec(),
            non_heads: w.non_heads().iter().map(Word::dedup_key).collect(),
            non_head_syn_fs: w.non_heads().iter().map(|nh| nh.syn_fs.clone()).collect(),
            non_head_app_index: w.non_head_app_index,
            stratum: w.stratum,
            root_allomorph: w.root_allomorph,
            root_realization: w.root_runtime_id().map(str::to_owned),
            trail: f.trail.slot_view(),
            applied_realizational_rules: w.applied_realizational_rules().to_vec(),
            mrule_app_index: f.mrule_app_index,
            is_last_applied_rule_final: w.flags.is_last_applied_rule_final,
            final_template_state: f.final_template_state,
        }
    }
}

#[cfg(test)]
mod tests;
