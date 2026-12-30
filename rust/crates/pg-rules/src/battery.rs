//! How a template battery holds its outputs until the stratum's fold takes them: an output is the battery's input with slot rules unapplied, so it is stored as the few fields that changes and rebuilt from the input when the fold takes it, in `crate::word_set::WordSet`'s order and with its dedup.

use std::hash::BuildHasher;
use std::rc::Rc;

use pg_featstruct::FeatureStruct;
use pg_shape::Shape;
use rustc_hash::FxBuildHasher;

use crate::trail::Trail;
use crate::word::bytes::estimate_word_bytes;
use crate::word::key::{KeyFields, WordKey};
use crate::word::{FinalTemplateState, Word, WordFlags};
use crate::word_set::{fold_hash, PositionIndex};

/// One battery output, stored against the battery's input.
pub(crate) enum BatteryWord {
    /// Equal to the input in every field but these.
    Delta(DeltaWord),
    /// Differs from the input in some other field.
    Whole(Box<Word>),
}

/// The fields of a word made by unapplying rules to an input that the input does not already hold.
#[derive(Clone)]
pub(crate) struct DeltaWord {
    shape: Shape,
    syn_fs: FeatureStruct,
    trail: Trail,
    mrule_app_index: i32,
    final_template_state: FinalTemplateState,
    trace: crate::trace::TraceOverride,
}

fn same_source(a: &Option<Rc<Word>>, b: &Option<Rc<Word>>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => Rc::ptr_eq(a, b),
        (None, None) => true,
        _ => false,
    }
}

impl BatteryWord {
    pub(crate) fn as_delta(&self) -> Option<&DeltaWord> {
        match self {
            BatteryWord::Delta(delta) => Some(delta),
            BatteryWord::Whole(_) => None,
        }
    }
}

impl DeltaWord {
    /// `w` as a delta against `input`, or `None` when rebuilding from `input` would not give `w` back exactly.
    pub(crate) fn of(w: &Word, input: &Word) -> Option<Self> {
        // Every field is named, so a new `Word` field fails to compile here until it is compared or stored.
        let Word {
            shape,
            stratum,
            syn_fs,
            real_fs,
            mpr,
            morphs,
            extras,
            non_head_app_index,
            trail,
            analysis_allomorph,
            mrule_app_index,
            root_allomorph,
            obligatory,
            flags,
            source,
            alternatives,
            trace,
        } = w;
        let WordFlags {
            partial,
            is_last_applied_rule_final,
            final_template_state,
        } = flags;
        let rebuilds = *stratum == input.stratum
            && *real_fs == input.real_fs
            && *mpr == input.mpr
            && *morphs == input.morphs
            // Words have no equality of their own, so only the absence of non-heads on both sides is taken as equal.
            && extras.non_heads().is_empty()
            && input.non_heads().is_empty()
            && *non_head_app_index == input.non_head_app_index
            && *analysis_allomorph == input.analysis_allomorph
            && extras.applied_realizational_rules() == input.applied_realizational_rules()
            && extras.applied_phonological_rules() == input.applied_phonological_rules()
            && *root_allomorph == input.root_allomorph
            && extras.root_runtime_id() == input.root_runtime_id()
            && *obligatory == input.obligatory
            && *partial == input.flags.partial
            && *is_last_applied_rule_final == input.flags.is_last_applied_rule_final
            && same_source(source, &input.source)
            && alternatives.is_empty()
            && input.alternatives.is_empty()
            && (*trace == input.trace || trace.is_some_and(crate::trace::TraceHandle::is_observation));
        rebuilds.then(|| DeltaWord {
            shape: shape.clone(),
            syn_fs: syn_fs.clone(),
            trail: trail.clone(),
            mrule_app_index: *mrule_app_index,
            final_template_state: *final_template_state,
            trace: crate::trace::TraceOverride::from_word(*trace),
        })
    }

    /// A hash that agrees between allomorph twins (see `is_twin_of`).
    pub(crate) fn twin_hash(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut state = rustc_hash::FxHasher::default();
        self.shape.hash(&mut state);
        self.syn_fs.hash(&mut state);
        self.mrule_app_index.hash(&mut state);
        self.final_template_state.hash(&mut state);
        self.trail.rules_hash(&mut state);
        state.finish()
    }

    /// Whether the two differ at most in the allomorph each of their trail's slots chose: the same shape, syntactic features, rule position, template state and rule in every trail step. Both are taken against the same input.
    pub(crate) fn is_twin_of(&self, other: &DeltaWord) -> bool {
        self.mrule_app_index == other.mrule_app_index
            && self.final_template_state == other.final_template_state
            && self.shape == other.shape
            && self.syn_fs == other.syn_fs
            && self.trail.same_rules(&other.trail)
    }

    /// Twin hash that also distinguishes allomorphs mentioned by an `Exclude + Anywhere` allomorph rule.
    pub(crate) fn twin_hash_with_cooc(
        &self,
        ex: Option<&crate::exclude_anywhere::ExcludeAnywhereIndex>,
    ) -> u64 {
        let Some(ex) = ex else {
            return self.twin_hash();
        };
        use std::hash::{Hash, Hasher};
        let mut state = rustc_hash::FxHasher::default();
        self.shape.hash(&mut state);
        self.syn_fs.hash(&mut state);
        self.mrule_app_index.hash(&mut state);
        self.final_template_state.hash(&mut state);
        self.trail
            .rules_hash_with_allomorph_filter(&mut state, |id| ex.mentions_allomorph(id));
        state.finish()
    }

    /// Twin equality that also requires matching allomorphs wherever an `Exclude + Anywhere` allomorph rule names one.
    pub(crate) fn is_twin_of_with_cooc(
        &self,
        other: &DeltaWord,
        ex: Option<&crate::exclude_anywhere::ExcludeAnywhereIndex>,
    ) -> bool {
        let Some(ex) = ex else {
            return self.is_twin_of(other);
        };
        self.mrule_app_index == other.mrule_app_index
            && self.final_template_state == other.final_template_state
            && self.shape == other.shape
            && self.syn_fs == other.syn_fs
            && self
                .trail
                .same_rules_with_allomorph_filter(&other.trail, |id| ex.mentions_allomorph(id))
    }

    pub(crate) fn key_fields<'a>(&'a self, input: &'a Word) -> KeyFields<'a> {
        KeyFields {
            shape: &self.shape,
            trail: &self.trail,
            mrule_app_index: self.mrule_app_index,
            final_template_state: self.final_template_state,
            needs_partial: input.flags.needs_partial(),
            rest: input,
        }
    }

    pub(crate) fn trace(&self, input: &Word) -> Option<crate::trace::TraceHandle> {
        self.trace.resolve(input.trace)
    }

    pub(crate) fn syn_fs(&self) -> &FeatureStruct {
        &self.syn_fs
    }

    pub(crate) fn syn_fs_mut(&mut self) -> &mut FeatureStruct {
        &mut self.syn_fs
    }

    /// The word as it was when `of` took it. `input` is the word it was taken against.
    pub(crate) fn into_word(self, input: &Word) -> Word {
        // Built field by field: cloning `input` whole would copy its shape, features and trail only to drop them.
        Word {
            shape: self.shape,
            stratum: input.stratum,
            syn_fs: self.syn_fs,
            real_fs: input.real_fs.clone(),
            mpr: input.mpr.clone(),
            morphs: input.morphs.clone(),
            extras: input.extras.clone(),
            non_head_app_index: input.non_head_app_index,
            trail: self.trail,
            analysis_allomorph: input.analysis_allomorph,
            mrule_app_index: self.mrule_app_index,
            root_allomorph: input.root_allomorph,
            obligatory: input.obligatory.clone(),
            flags: WordFlags {
                partial: input.flags.partial,
                is_last_applied_rule_final: input.flags.is_last_applied_rule_final,
                final_template_state: self.final_template_state,
            },
            source: input.source.clone(),
            alternatives: input.alternatives.clone(),
            trace: self.trace.resolve(input.trace),
        }
    }
}

impl BatteryWord {
    pub(crate) fn trace(&self, input: &Word) -> Option<crate::trace::TraceHandle> {
        match self {
            Self::Delta(delta) => delta.trace(input),
            Self::Whole(word) => word.trace,
        }
    }

    fn retained_bytes(&self) -> usize {
        match self {
            BatteryWord::Delta(delta) => {
                128usize.saturating_add(delta.shape.len().saturating_mul(8))
            }
            BatteryWord::Whole(word) => crate::word::bytes::retained_word_bytes(word),
        }
    }
    /// The stored form of `w`, an output of the battery run on `input`.
    pub(crate) fn of(w: &Word, input: &Word) -> Self {
        match DeltaWord::of(w, input) {
            Some(delta) => BatteryWord::Delta(delta),
            None => BatteryWord::Whole(Box::new(w.clone())),
        }
    }

    /// The output as it was produced. `input` is the word the battery ran on.
    pub(crate) fn into_word(self, input: &Word) -> Word {
        match self {
            BatteryWord::Delta(delta) => delta.into_word(input),
            BatteryWord::Whole(w) => *w,
        }
    }

    /// The byte estimate of the output as a whole word, the unit the frontier diagnostic counts in.
    pub(crate) fn estimated_bytes(&self, input: &Word) -> usize {
        match self {
            BatteryWord::Delta(delta) => {
                let mut w = input.clone();
                w.shape = delta.shape.clone();
                w.syn_fs = delta.syn_fs.clone();
                w.trail = delta.trail.clone();
                estimate_word_bytes(&w)
            }
            BatteryWord::Whole(w) => estimate_word_bytes(w),
        }
    }

    /// The output's `dedup_key()`.
    pub(crate) fn dedup_key(&self, input: &Word) -> WordKey {
        match self {
            BatteryWord::Delta(delta) => WordKey::of(&delta.key_fields(input)),
            BatteryWord::Whole(w) => w.dedup_key(),
        }
    }

    /// Whether the output's `dedup_key()` equals `key`, read in place.
    fn matches(&self, key: &WordKey, input: &Word) -> bool {
        match self {
            BatteryWord::Delta(delta) => key.matches_fields(&delta.key_fields(input)),
            BatteryWord::Whole(w) => key.matches(w),
        }
    }

    pub(crate) fn syn_fs(&self) -> &FeatureStruct {
        match self {
            BatteryWord::Delta(delta) => &delta.syn_fs,
            BatteryWord::Whole(w) => &w.syn_fs,
        }
    }

    pub(crate) fn syn_fs_mut(&mut self) -> &mut FeatureStruct {
        match self {
            BatteryWord::Delta(delta) => &mut delta.syn_fs,
            BatteryWord::Whole(w) => &mut w.syn_fs,
        }
    }
}

/// A `WordKey`-deduped set of the outputs of a battery run on one input, in first-insertion order.
pub(crate) struct BatterySet<'i> {
    input: &'i Word,
    index: PositionIndex,
    words: Vec<BatteryWord>,
    memory: pg_fst::work::WordMemory,
}

impl<'i> BatterySet<'i> {
    pub(crate) fn new(input: &'i Word) -> Self {
        BatterySet {
            input,
            index: PositionIndex::default(),
            words: Vec::new(),
            memory: pg_fst::work::WordMemory::active(),
        }
    }

    fn hash(key: &WordKey) -> u32 {
        fold_hash(FxBuildHasher.hash_one(key))
    }

    /// The position of the output whose key equals `key`.
    pub(crate) fn position(&self, key: &WordKey) -> Option<usize> {
        self.index.find(Self::hash(key), |at| {
            self.words[at].matches(key, self.input)
        })
    }

    /// Inserts `word`, whose key is `key`. The caller has checked `key` is absent.
    pub(crate) fn push_new(&mut self, key: &WordKey, word: BatteryWord) {
        if !self.memory.charge(word.retained_bytes()) {
            return;
        }
        self.index.insert(Self::hash(key), self.words.len());
        self.words.push(word);
    }

    /// Inserts `w` unless an equal-keyed output is present.
    pub(crate) fn insert(
        &mut self,
        w: &Word,
        recorder: Option<&dyn crate::observations::Recorder>,
    ) {
        let key = w.dedup_key();
        if let Some(at) = self.position(&key) {
            if let Some(recorder) = recorder {
                recorder.merged(w, self.words[at].trace(self.input), true);
            }
        } else {
            self.push_new(&key, BatteryWord::of(w, self.input));
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.words.is_empty()
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.words.len()
    }

    pub(crate) fn get_mut(&mut self, at: usize) -> &mut BatteryWord {
        &mut self.words[at]
    }

    /// The outputs in first-insertion order, in their stored form.
    pub(crate) fn into_stored(self) -> (Vec<BatteryWord>, pg_fst::work::WordMemory) {
        (self.words, self.memory)
    }

    /// The outputs in first-insertion order.
    #[cfg(test)]
    pub(crate) fn into_vec(self) -> Vec<Word> {
        let input = self.input;
        let _memory = self.memory;
        self.words.into_iter().map(|w| w.into_word(input)).collect()
    }
}

#[cfg(test)]
pub(crate) mod tests;
