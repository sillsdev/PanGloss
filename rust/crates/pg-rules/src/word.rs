//! The in-flight parse state for the morphological-rule engine.
//!
//! This is the `Word` the affix-process and compounding primitives (un)apply rules to. It is
//! deliberately **owned** (no arena lifetime); only its rule trail is shared between clones.
//!
//! `syn_fs`/`real_fs` are owned `FeatureStruct`s, not `FsId`s: rule application mints new
//! feature-structure values (`unify` then `priority_union` on synthesis; `Add`/`Clear` on
//! analysis), and those values cannot be interned into the immutable grammar interner
//! (`grammar.fs_interner`, a frozen contract). Grammar-tier requirement/output FSs stay `FsId` and
//! are resolved through `grammar.fs_interner` at use. `mpr: MprSet` and `obligatory: Vec<FeatId>`
//! are also owned here, since MPR gating/accumulation and obligatory-feature accumulation both
//! read/write the word's own state as rules apply.

use std::rc::Rc;

use pg_featstruct::{FeatId, FeatureStruct};
use pg_grammar_model::model::{
    AllomorphId, LexEntryId, MRuleId, MorphemeId, MprSet, PRuleId, StratumId,
};
use pg_shape::{NodeKind, Shape};

use crate::alternative::{Alternative, Alternatives};
use crate::extras::{Extras, SpanMarks};
use crate::trail::{SlotView, Trail};
use key::{KeyFields, WordKey};
pub use lane_fields::{Lane, LaneFields, LaneSet, LANE_CHECKS};

pub mod alternatives;
pub mod bytes;
pub mod key;
pub mod lane_fields;
mod morph_anchors;
pub(crate) mod morph_layout;
mod spans;

/// `size_of::<Word>()` when the byte estimates were calibrated.
pub(crate) const LEGACY_WORD_BYTES: usize = 320;

/// State used by the final-template interleaving prune. `None` means the most recently applied
/// rule was a template/realizational rule (or that no ordinary rule has established a poisoned
/// state); `NonTemplate` means an ordinary affix or compounding rule was applied.
#[repr(u8)]
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash)]
pub enum FinalTemplateState {
    #[default]
    None,
    NonTemplate,
}

/// Per-word gating flags (subset of C# `Word`'s flags that this milestone can compute without the
/// deferred rule-count/trail machinery).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WordFlags {
    /// Bit 0 is C# `Word.IsPartial`; bit 1 enables diagnostics without growing Word.
    pub(crate) partial: u8,
    /// C# `Word.IsLastAppliedRuleFinal` (`bool?`): `None` = no template applied yet.
    pub is_last_applied_rule_final: Option<bool>,
    /// Whether the latest successful rule application was an ordinary non-template rule.
    pub final_template_state: FinalTemplateState,
}

impl WordFlags {
    #[inline]
    pub fn is_partial(&self) -> bool {
        self.partial & 1 != 0
    }

    #[inline]
    pub fn set_is_partial(&mut self, value: bool) {
        self.partial = (self.partial & !1) | u8::from(value);
    }
}

/// One applied allomorph, recorded in **morph order** (the batch signature is
/// `join("+", morpheme.Id)` over the word's morphs in surface order).
///
/// `Real.order` is a positioned run's start; singleton statuses use their node anchor. The vector
/// stores top-level range order with each genuine child block immediately before its host.
// C layout keeps defined fields at bytes 8..16: with passed_over there, None left that word undefined and the compiler filled it from a register holding glibc's tcache key, so every later free took the double-free scan.
#[derive(Clone, Debug)]
#[repr(C)]
pub struct MorphRecord {
    pub allomorph: AllomorphId,
    pub morpheme: MorphemeId,
    pub order: u32,
    /// Diagnostic application identity within the word. The primary root is zero, and
    /// separate positioned runs of one application keep the same identity.
    pub observation_occurrence: u16,
    /// How this record is anchored — see `MorphStatus` and `pg_rules::morph::attribute_morphs`'s
    /// doc comment for the C# mechanism each variant ports. `Real` for root records.
    pub status: MorphStatus,
    /// Which application or root the record's pieces were split from, the same in every trace mode (the primary root is zero; `NO_APPLICATION` marks a record minted after the ids ran out, which no other record shares). Equality ignores it: it only groups pieces. A byte, so the record stays 40 bytes.
    pub application: u8,
    /// Runtime root payload attached to this morph (never word-wide), for supplied/guessed roots. Private, so every read picks a lane-aware accessor or a guarded one.
    runtime_root: Option<Rc<RuntimeRoot>>,
    /// The same-rule allomorph indices that successfully
    /// applied *before* this one within the same `SynthesisAffixProcessRule.Apply` loop — C#'s
    /// per-morphID `Word._disjunctiveAllomorphIndices` entry (`appliedAllomorphIndices`,
    /// `SynthesisAffixProcessRule.cs:138,201-202`), stored on the record itself since this port's
    /// records have no morphID key. `Some` (possibly empty) on every affix record minted by
    /// `synth_affix`; `None` on root records (C# `GetDisjunctiveAllomorphApplications` returns
    /// null for them — morphID `"ROOT"` is never a rule-application key — and the validity gate
    /// then falls back to `Enumerable.Range(0, Index)`, `Allomorph.cs:127`). Carried across later
    /// rule applications by `attribute_morphs`' record inheritance, mirroring how C#'s dictionary
    /// rides along in `Word`'s copy constructor (Word.cs:112-115).
    pub passed_over: Option<Box<[u16]>>,
}

/// The current annotation role used by the flat postorder representation.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum MorphStatus {
    /// Positioned run envelope; a later singleton overlay can own its first node instead.
    Real,
    /// Empty top-level singleton at `order`.
    Floating,
    /// Genuine descendant block; records precede their host and share its range.
    SubsumedChild,
    /// Top-level singleton that currently owns the node at `order`.
    SubsumedFirst,
}

/// One morph record as `Word::span_attribution` reports it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpanRecord {
    pub morpheme: MorphemeId,
    pub allomorph: AllomorphId,
    /// The application identity runs of one rule application share.
    pub occurrence: u16,
    /// The record shares its range with another record, so no segment is its alone.
    pub nested: bool,
    /// A phonological rule made this run's segments ambiguous.
    pub lost: Option<PRuleId>,
    /// A reduplication made which copy is the base arbitrary.
    pub ambiguous_copy: bool,
}

/// Who owns one interior node of a word's shape.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum SegmentOwner {
    /// The index into `Word::morphs` of the record owning the node.
    Record(usize),
    /// A phonological rewrite inserted the node.
    Inserted(PRuleId),
    /// No morph range holds the node.
    Unowned,
}

/// The engine's own answer to which morph owns each segment of the final shape.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpanAttribution {
    /// Parallel to `Word::morphs`.
    pub records: Vec<SpanRecord>,
    /// One per interior node of the shape (anchors excluded).
    pub owners: Vec<SegmentOwner>,
    /// Every attribution is unreliable; the rule is the first one that left a mark.
    pub poisoned: Option<PRuleId>,
    /// An affix that inserts nothing left a positional mark on a real segment, so no morph's spans hold.
    pub positional: bool,
    /// The word has compounding non-heads, whose segments are folded into one root morph.
    pub compound: bool,
}

/// The `application` of a record that has no shareable identity: a word that ran out of ids keeps its per-piece checks for those records.
pub const NO_APPLICATION: u8 = u8::MAX;

impl PartialEq for MorphRecord {
    fn eq(&self, other: &Self) -> bool {
        self.allomorph == other.allomorph
            && self.morpheme == other.morpheme
            && self.order == other.order
            && self.observation_occurrence == other.observation_occurrence
            && self.status == other.status
            && self.runtime_root == other.runtime_root
            && self.passed_over == other.passed_over
    }
}

impl Eq for MorphRecord {}

impl MorphRecord {
    /// The `application` for a record minted next: one past the largest id in use, or `NO_APPLICATION` once the ids are spent.
    pub fn next_application(morphs: &[MorphRecord]) -> u8 {
        morphs
            .iter()
            .map(|record| record.application)
            .filter(|&application| application != NO_APPLICATION)
            .max()
            .unwrap_or(0)
            .saturating_add(1)
    }

    /// Whether `other` is a piece of the application `self` belongs to (same allomorph and a real shared identity). A `SubsumedChild` record takes its host's range, not its own text, so it is never a piece and has no pieces: its span stays per record.
    pub fn shares_application(&self, other: &MorphRecord) -> bool {
        self.status != MorphStatus::SubsumedChild
            && other.status != MorphStatus::SubsumedChild
            && self.allomorph == other.allomorph
            && self.application != NO_APPLICATION
            && self.application == other.application
    }

    /// A record with no passed-over set (root records and hand-built test records).
    pub fn new(allomorph: AllomorphId, morpheme: MorphemeId, order: u32) -> Self {
        MorphRecord {
            allomorph,
            morpheme,
            order,
            observation_occurrence: 0,
            application: 0,
            passed_over: None,
            status: MorphStatus::Real,
            runtime_root: None,
        }
    }

    /// A record with no root payload and every other field given, for a record minted by a rule application.
    pub(crate) fn with_application(
        allomorph: AllomorphId,
        morpheme: MorphemeId,
        order: u32,
        observation_occurrence: u16,
        application: u8,
        passed_over: Option<Box<[u16]>>,
        status: MorphStatus,
    ) -> Self {
        MorphRecord {
            allomorph,
            morpheme,
            order,
            observation_occurrence,
            status,
            application,
            runtime_root: None,
            passed_over,
        }
    }

    pub fn with_runtime_root(mut self, root: RuntimeRoot) -> Self {
        self.runtime_root = Some(Rc::new(root));
        self
    }

    /// The root payload. In a `lane-checks` build this panics on a `Placeholder`: a reader that is not lane-aware reached a bundle's skeleton.
    pub fn runtime_root(&self) -> Option<&RuntimeRoot> {
        let root = self.runtime_root.as_deref();
        if LANE_CHECKS {
            assert!(
                !matches!(root, Some(RuntimeRoot::Placeholder)),
                "a lane-unaware reader reached a placeholder root payload"
            );
        }
        root
    }

    /// The root payload including a `Placeholder`, for the readers that know about lanes: the dedup key, `root_is_partial`, the byte estimate and `materialize`.
    pub fn runtime_root_or_placeholder(&self) -> Option<&RuntimeRoot> {
        self.runtime_root.as_deref()
    }

    pub fn set_runtime_root(&mut self, root: Option<Rc<RuntimeRoot>>) {
        self.runtime_root = root;
    }
}

/// The fabricated root's payload. `Grammar` is immutable and shared across parses/threads, so a
/// guessed allomorph/entry/morpheme — which C# fabricates as fresh `RootAllomorph`/`LexEntry`
/// objects with no place in any grammar table (`Morpher.LexicalGuess`, `Morpher.cs:522-590`) —
/// cannot be appended to it. Instead `Word::root_allomorph` and the root `MorphRecord` carry the
/// sentinels `AllomorphId::GUESSED` / `MorphemeId::GUESSED`, and this payload is looked up on the
/// word itself wherever the real content is needed.
///
/// Every id-resolution site that reads `allomorph_owners`/`entries`/`morphemes` with a word's
/// morph ids must special-case the sentinel and delegate to `pattern_allo`/`pattern_entry` here —
/// which are REAL, ordinary grammar ids (the lexical-pattern allomorph the guess matched, e.g.
/// `[Any]*`; only the fabricated root ITSELF has no table row, never the pattern it came from).
/// See `pg-parse/src/guess.rs`'s module doc for how this is fabricated, and
/// `pg-rules/src/validity.rs::allomorphs_valid_impl`'s sentinel branch for the first, and so far
/// only, resolution site this port needs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GuessedRoot {
    /// The lexical-pattern root allomorph the guess matched against (C#'s `patternAllomorph`) —
    /// resolvable through `Grammar::allomorph_owners`/`entries` exactly like any other allomorph
    /// id; only the fabricated root carries a sentinel, never this.
    pub pattern_allo: AllomorphId,
    /// The lexical entry that owns `pattern_allo` (redundant with
    /// `Grammar::allomorph_owners[pattern_allo]`'s `Root(entry, _)`, stored directly since every
    /// resolution site needs the owning entry without re-deriving it).
    pub pattern_entry: LexEntryId,
    /// The rendered guess string (`pg-parse/src/guess.rs::render_match`'s output). Doubles as C#'s
    /// fabricated `Id`/`Gloss`/root-`MorphemeId` string — C# sets all three to this same
    /// `shapeString` (`Morpher.cs:564-579`).
    pub text: String,
}

/// Provenance and stable identity for roots that do not live in the immutable grammar tables.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum SuppliedAuthorityData {
    Supplied,
    Override { official_entry_id: String },
}

/// Self-contained supplied root data used by both ordinary and compound lookup.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SuppliedRootData {
    pub entry_id: String,
    pub realization_id: String,
    pub authority: SuppliedAuthorityData,
    pub lexical_spelling: String,
    pub gloss: String,
    pub syn_fs: FeatureStruct,
    pub mpr: MprSet,
    pub stratum: StratumId,
}

/// Generalized side channel for roots that have no grammar allomorph/entry row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RuntimeRoot {
    Guessed(GuessedRoot),
    Supplied(SuppliedRootData),
    /// Stands for each lane's own `Supplied` payload on the skeleton of a bundle (`Word::lanes`). It exists only inside lane-mode synthesis and never reaches a plain word, a trace or an answer.
    Placeholder,
}

/// The identity the dedup key records for a `Placeholder` payload, distinct from every realization id and from no payload.
pub(crate) const PLACEHOLDER_RUNTIME_ID: &str = "\u{0}lane-placeholder";

/// Composite result crossing the pg-parse → pg-rules compounding lookup boundary.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ResolvedRoot {
    Grammar(AllomorphId, LexEntryId),
    Supplied(SuppliedRootData),
}

pub fn runtime_id(root: Option<&RuntimeRoot>) -> Option<&str> {
    match root {
        Some(RuntimeRoot::Guessed(root)) => Some(&root.text),
        Some(RuntimeRoot::Supplied(root)) => Some(&root.realization_id),
        Some(RuntimeRoot::Placeholder) => Some(PLACEHOLDER_RUNTIME_ID),
        None => None,
    }
}

/// The in-flight parse state. See the module docs for the owned-vs-interned tradeoffs.
#[derive(Clone, Debug)]
pub struct Word {
    /// The phonetic shape (owned; per-parse interning is not done).
    pub shape: Shape,
    pub stratum: StratumId,
    /// Syntactic feature structure and MPR set, the two class-dependent fields (see `lane_fields`); read through `syn_fs()` and `mpr()`.
    pub(crate) lane_fields: LaneFields,
    /// Realizational FS: `FeatureStruct::EMPTY` except while a `RealizationalAffixProcessRule` is
    /// threading its own realizational value through `ana_realizational`/`synth_realizational`
    /// (`pg_rules::morph`), or on a generation seed built by `pg_parse::morpher`'s
    /// `generate_words` with a caller-supplied non-empty value (C#
    /// `Morpher.GenerateWords`'s `realizationalFS` parameter, Morpher.cs:169-182).
    pub real_fs: FeatureStruct,
    /// Applied allomorphs in morph order (see `MorphRecord`).
    pub morphs: Vec<MorphRecord>,
    /// C# `Word._nonHeadAppIndex` (init `-1` = none). During analysis this only ever grows
    /// (`NonHeadUnapplied` pushes + increments; nothing pops), so it invariably equals
    /// `non_heads().len() as i32 - 1`. It is a **dedup-key** component (Word.cs:520,540), not a
    /// cascade driver — the cascades track their own rule position via `AnalysisStratumRule`.
    pub non_head_app_index: i32,
    /// The rule and allomorph of every unapplication so far, with per-rule unapplication counts (C# `Word._mruleApps` and `_mrulesUnapplied`); a `None` rule is C#'s unknown compounding rule, matched by any compounding rule in synthesis.
    /// Its slots are a dedup-key component (Word.cs:523,543): every unapplication grows them, so a rule output never equals its input.
    pub trail: Trail,
    /// Allomorph selected by the current analysis call, before its rule is added to the trail.
    pub analysis_allomorph: Option<AllomorphId>,
    /// Compounding non-heads, realizational and phonological rules applied, and the runtime root id: empty on almost every word.
    pub(crate) extras: Extras,
    /// C# `Word._mruleAppIndex` (init `-1`). Grows in lock-step with `trail` during analysis, so on the main word it always equals `trail.len() as i32 - 1`; a consumed compound member is exempt, since generation appends the compounding rule to the member's `trail` without stepping this index. A dedup-key component (Word.cs:524,544), not a cascade driver.
    pub mrule_app_index: i32,
    /// The matched root allomorph (C# `Word._rootAllomorph`). Set by lexical lookup; stays
    /// `None` throughout analysis (the surface word starts from `Word(Stratum, Shape)`, which
    /// leaves it null). A dedup-key component (Word.cs:522,542).
    pub root_allomorph: Option<AllomorphId>,
    /// Obligatory syntactic features accumulated by applied rules (C#
    /// `Word.ObligatorySyntacticFeatures`).
    pub obligatory: Vec<FeatId>,
    pub flags: WordFlags,
    /// C# `Word.Source` (Word.cs:86,491-533): the word this one was derived from at a **stratum
    /// boundary**. `AnalysisStratumRule.Apply` sets every output word's `Source` to the stratum's
    /// input (`mruleOutWord.Source = origInput`, AnalysisStratumRule.cs:165), and the seed's `Source`
    /// is that same input (from `input.Clone()`, cs:106). So the chain of `source` links is exactly
    /// the per-stratum input words back to the surface form — the spine `Word::expand_alternatives`
    /// walks to distribute a merged word's rule/non-head deltas across its alternatives. `None` on the
    /// surface input word (chain root) and on any word never passed through a stratum boundary.
    ///
    /// `Rc` (not `Box`): many stratum outputs share one input, and the chain is walked, never mutated,
    /// so sharing is both cheaper and identity-correct. **Not** part of `WordKey` / dedup (C#
    /// `ValueEquals` never reads `Source`), and cleared-not-copied on the seed/lexical-lookup clones
    /// (see those sites) so it can never inflate the key or the candidate set.
    pub source: Option<Rc<Word>>,
    /// `Some` iff this word's root is a guessed (fabricated) one — equivalently iff
    /// `root_allomorph == Some(AllomorphId::GUESSED)` — carrying the payload every sentinel-id
    /// resolution site needs (see `GuessedRoot`'s doc). `None` for every ordinary (real-lexicon)
    /// word, the overwhelming majority. `Rc` for the same reason `source` is: words are cloned
    /// heavily, the payload is immutable once fabricated, and sharing is both cheaper and
    /// identity-correct. **Not** part of `WordKey` (C# has no notion of it in `ValueEquals` —
    /// `Word._rootAllomorph` alone, which already includes the fabricated `RootAllomorph`'s
    /// object identity, is what C#'s dedup keys on; `root_allomorph`'s `AllomorphId::GUESSED`
    /// sentinel is the Rust analog of that, so this payload would be redundant in the key even if
    /// added).
    /// C# `Word.Alternatives` (Word.cs:485-489): the analysis candidates folded into this word by
    /// `MergeEquivalentAnalyses` (AnalysisStratumRule.cs:161-171 — a candidate reaching an equal
    /// `AnalysisStateKey`, or an equal `WordKey` differing only in syntactic FS, does not
    /// enter the output set; instead `canonicalWord.Alternatives.Add(mruleOutWord)`). They differ
    /// from the canonical in rule/non-head history and (widened into the canonical via
    /// `pg_featstruct::union` on the fold — see `crate::stratum`'s merge) syntactic FS, and are
    /// re-expanded at synthesis by `Word::expand_alternatives`. Empty on almost every word. **Not**
    /// part of `WordKey`; **not** copied by `Word::clone_without_alternatives` (C#'s copy ctor
    /// leaves `_alternatives` fresh-empty, Word.cs:87), so only the two sites that build a canonical
    /// (the stratum merge) ever populate it.
    ///
    /// Held in the stored form `crate::alternative` describes; clones of the canonical share one list.
    pub alternatives: Alternatives,
    /// Mirrors C# `Word.CurrentTrace` (`object`), the live cursor a `TraceManager`
    /// call reassigns as the parse progresses (`Trace.cs`/`TraceManager.cs`; see
    /// `crate::trace`'s module doc for why this port carries the cursor as an explicit
    /// `crate::trace::TraceHandle` value alongside the word instead of a mutated field the sink
    /// owns). `None` when tracing is off (the overwhelming common case — adds one `Option<u32>`-sized
    /// field, no allocation) or on any `Word` never touched by a traced call. Threaded through every
    /// existing clone point (the derived `Clone`, `Word::clone_without_alternatives`)
    /// exactly as C#'s `CurrentTrace` rides along `Word.Clone()` (Word.cs:110)
    /// — **not** part of `WordKey` (C# `ValueEquals`/`FreezeImpl` never reads `CurrentTrace` either).
    pub trace: Option<crate::trace::TraceHandle>,
}

impl Word {
    /// Compounding non-head children (C# `Word._nonHeadApps`; `CurrentNonHead` = the element at `Word::non_head_app_index`).
    pub fn non_heads(&self) -> &[Word] {
        self.extras.non_heads()
    }

    pub fn non_heads_mut(&mut self) -> &mut Vec<Word> {
        self.extras.non_heads_mut()
    }

    /// Owners of realizational rules already applied in synthesis; unlike morph records this survives deletion of their segments.
    pub fn applied_realizational_rules(&self) -> &[MorphemeId] {
        self.extras.applied_realizational_rules()
    }

    pub fn applied_realizational_rules_mut(&mut self) -> &mut Vec<MorphemeId> {
        self.extras.applied_realizational_rules_mut()
    }

    /// Analysis-side phonological rules that applied, populated only when stats are collected.
    pub fn applied_phonological_rules(&self) -> &[(StratumId, PRuleId)] {
        self.extras.applied_phonological_rules()
    }

    pub fn applied_phonological_rules_mut(&mut self) -> &mut Vec<(StratumId, PRuleId)> {
        self.extras.applied_phonological_rules_mut()
    }

    /// Stable identity of a runtime-backed head root; the payload remains on its `MorphRecord`.
    pub fn root_runtime_id(&self) -> Option<&str> {
        if LANE_CHECKS {
            assert!(
                self.lanes().is_none(),
                "a lane-unaware reader reached the root id of a word that holds lanes"
            );
        }
        self.extras.root_runtime_id()
    }

    /// The root id as the skeleton holds it, for the lane-aware readers (the dedup key, the byte estimate and the root-identity helper).
    pub(crate) fn root_runtime_id_or_lanes(&self) -> Option<&str> {
        self.extras.root_runtime_id()
    }

    pub fn set_root_runtime_id(&mut self, id: Option<String>) {
        self.extras.set_root_runtime_id(id);
    }

    /// Diagnostic enablement shares the partial-flag byte, preserving Word's layout and accounting.
    #[inline]
    pub fn collect_partials(&self) -> bool {
        self.flags.partial & 2 != 0
    }

    #[inline]
    pub fn set_collect_partials(&mut self, enabled: bool) {
        self.flags.partial = (self.flags.partial & !2) | (u8::from(enabled) << 1);
    }

    /// A fresh word over `shape` in `stratum` with empty FSs / MPR / morphs (the starting state a
    /// root lookup or a test harness builds on).
    pub fn new(shape: Shape, stratum: StratumId) -> Self {
        Word {
            shape,
            stratum,
            lane_fields: LaneFields::new(FeatureStruct::EMPTY, MprSet::EMPTY),
            real_fs: FeatureStruct::EMPTY,
            morphs: Vec::new(),
            non_head_app_index: -1,
            trail: Trail::default(),
            analysis_allomorph: None,
            extras: Extras::default(),
            mrule_app_index: -1,
            root_allomorph: None,
            obligatory: Vec::new(),
            flags: WordFlags::default(),
            source: None,
            alternatives: Alternatives::default(),
            trace: None,
        }
    }

    /// C# `Word.MorphologicalRuleUnapplied` (Word.cs:317-327): `mrule` is `None` for the unknown compounding rule, reachable only from generation seeding a bare non-head; a realizational rule is counted but never occupies a slot (cs:321).
    pub fn morphological_rule_unapplied(&mut self, is_realizational: bool, mrule: Option<MRuleId>) {
        match (is_realizational, mrule) {
            (false, mrule) => {
                self.trail.push(mrule, None);
                self.mrule_app_index = self.trail.len() as i32 - 1;
            }
            (true, Some(id)) => self.trail.push_count_only(id),
            (true, None) => {}
        }
    }

    /// The analysis-selected allomorph for the rule currently being confirmed.
    pub fn current_recorded_allomorph(&self) -> Option<AllomorphId> {
        let Ok(i) = usize::try_from(self.mrule_app_index) else {
            return None;
        };
        self.trail
            .allomorph(i)
            .expect("pending morphological rule has no allomorph trail slot")
    }

    /// C# `Word.NonHeadUnapplied` (Word.cs:395-399): push a compounding non-head candidate and
    /// advance `Word::non_head_app_index` to point at it. Generation-only counterpart to the
    /// stratum orchestrator's own non-head push inside `morph::ana_compound` (which builds the
    /// non-head from the analysis split, not from a caller-supplied `Word`).
    pub fn non_head_unapplied(&mut self, non_head: Word) {
        self.non_heads_mut().push(non_head);
        self.non_head_app_index = self.non_heads().len() as i32 - 1;
    }

    /// The canonical dedup key (see `WordKey`). Cloned per lookup; no per-parse interning is done.
    pub fn dedup_key(&self) -> WordKey {
        WordKey::of(&KeyFields::of(self))
    }

    /// The current non-head — a faithful, **index-based** port of C# `Word.CurrentNonHead`
    /// (Word.cs:453-461: `_nonHeadAppIndex == -1 ? null : _nonHeadApps[_nonHeadAppIndex]`), not
    /// `non_heads.last()`. These only coincide when `non_head_app_index` always equals
    /// `non_heads.len() - 1`, which holds while the trail only ever grows (fresh analysis splits,
    /// `Word::non_head_unapplied`) but stops holding once a compounding rule confirms and
    /// `guided_synth` decrements `non_head_app_index` **without** removing anything from
    /// `non_heads` (see `pg-rules/src/morph.rs`'s `synth_compound_subrule` doc for
    /// why `non_heads` is deliberately never popped). With two or more non-heads on the trail
    /// (reachable today via `pg_parse::Morpher::generate_words`'s direct API, which pushes one
    /// non-head per `GenMorpheme::NonHead` with no `max_stem_count` gate — that gate is analysis-
    /// side only, `pg-rules/src/stratum.rs`'s `apply_one_mrule`, and generation never goes through
    /// analysis), after the first compounding rule confirms, `.last()` would incorrectly re-return
    /// the same (already-consumed) non-head instead of the next one down the index — this method
    /// must read by index to match C#.
    pub fn current_non_head(&self) -> Option<&Word> {
        if self.non_head_app_index < 0 {
            return None;
        }
        self.non_heads().get(self.non_head_app_index as usize)
    }

    pub fn root_runtime(&self) -> Option<&RuntimeRoot> {
        self.morphs
            .iter()
            .find(|m| {
                Some(m.allomorph) == self.root_allomorph
                    && runtime_id(m.runtime_root_or_placeholder())
                        == self.root_runtime_id_or_lanes()
            })
            .and_then(|m| m.runtime_root_or_placeholder())
    }

    /// Morpheme ids in morph (surface) order — the sequence the batch signature joins with `+`.
    /// Deduped by allomorph and runtime realization in first-occurrence order. The runtime
    /// identity is load-bearing because supplied roots share a sentinel allomorph while still
    /// representing distinct morphemes. A discontinuous morph also splits into one `MorphRecord`
    /// per contiguous run, all sharing both identities.
    pub fn morpheme_sequence(&self) -> Vec<MorphemeId> {
        let mut ms = self.morphs.clone();
        ms.sort_by_key(|m| m.order);
        let mut seen: Vec<(AllomorphId, Option<String>)> = Vec::new();
        ms.into_iter()
            .filter(|m| {
                let key = (
                    m.allomorph,
                    runtime_id(m.runtime_root_or_placeholder()).map(str::to_owned),
                );
                if seen.contains(&key) {
                    false
                } else {
                    seen.push(key);
                    true
                }
            })
            .map(|m| m.morpheme)
            .collect()
    }
}

#[cfg(test)]
mod tests;
