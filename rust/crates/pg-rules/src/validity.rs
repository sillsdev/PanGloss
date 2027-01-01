//! Final per-allomorph word-validity gates (plan §13.1 Tier-1 #5): C# `Allomorph.IsWordValid`
//! (Allomorph.cs:105-156), called once per *distinct* allomorph used in the final word from
//! `Morpher.IsWordValid` (Morpher.cs:555-582, specifically the closing
//! `word.Allomorphs.All(allo => allo.IsWordValid(this, word))` at cs:581 — the clause this port was
//! missing entirely; the partial-parse + obligatory-feature clauses above it are already ported in
//! `pg-parse::Morpher::is_word_valid`).
//!
//! Ports the sub-gates the reference grammars actually exercise, plus (W6) co-occurrence rules and
//! (W5) `StemName` — both ported despite zero occurrence in Indonesian/Amharic/Sena, per the
//! phase-2 "no reference-grammar gate may move" floor and, for W5,
//! `rust/conformance/realizational/*`'s oracle-verified fixtures (`stem_name_gates_ok`/
//! `stem_name_required_match`/`stem_name_excluded_match` below port `StemName.IsRequiredMatch`/
//! `IsExcludedMatch`, StemName.cs:31-44, and `RootAllomorph.CheckAllomorphConstraints`'s clause
//! for them, RootAllomorph.cs:65-91):
//!  - **Environments** (`RootAllomorph`/`AffixProcessAllomorph` via `Allomorph.Environments`,
//!    Allomorph.cs:110-125): every morph span this allomorph produced must satisfy at least one of
//!    its declared environments (Required *or* Excluded — C#'s `Environments` collection holds both
//!    kinds together, each tagged with its own `ConstraintType`; `EnvironmentDef.require` mirrors
//!    that tag).
//!  - **Bound roots** (`RootAllomorph.CheckAllomorphConstraints`, RootAllomorph.cs:56-63): a root
//!    allomorph flagged `isBound` cannot be the word's *only* distinct allomorph
//!    (`word.Allomorphs.Count == 1`, i.e. `Word._allomorphs.Values` — a dict keyed by allomorph id,
//!    so "distinct allomorphs used", not morph-occurrence count; ported as `distinct_count` below). The word must
//!    also hold one morph of that allomorph (`lone_bound_root`), so a bound root compounded with itself passes.
//!  - **Required syntactic FS** (`AffixProcessAllomorph.CheckAllomorphConstraints`,
//!    AffixProcessAllomorph.cs:87-105): `RequiredSyntacticFeatureStruct.Subsumes(word.syn)`,
//!    re-checked at final-validity time against the word's *accumulated* syntactic FS — not just at
//!    the moment the rule applied (this port's `synth_affix`/`ana_affix` in `morph.rs` never gate on
//!    this per-allomorph FS at apply time; only the rule-level `required_syn_fs` is enforced there).
//!
//! W3.2 (plan #5d, history row `987be2fd`, formerly deferred): the **disjunctive-allomorph /
//! free-fluctuation re-check** (`Allomorph.IsWordValid`'s second loop, Allomorph.cs:127-152) is now
//! ported. Per morph occurrence, every "passed-over" disjunctive alternative — an earlier-indexed
//! allomorph of the same morpheme recorded by synthesis (`MorphRecord::passed_over`, C#'s
//! `appliedAllomorphIndices` / `Word.GetDisjunctiveAllomorphApplications`), or ALL earlier-indexed
//! allomorphs (`Enumerable.Range(0, Index)`) when nothing was recorded (root morphs) — REJECTS the
//! word if it does not free-fluctuate with the used allomorph (`Allomorph.FreeFluctuatesWith`'s
//! adjacent-pair `ConstraintsEqual` walk over the index range, Allomorph.cs:80-98), its
//! environments are absent or satisfied at this morph's span, and its other allomorph constraints
//! hold (root: the bound-root gate; affix: the required-syntactic-FS subsumption; the StemName
//! clause is loader-linted `Unsupported`, as above; W6's co-occurrence rules are now also checked
//! here — see that section's own doc for the exact candidate-vs-key subtlety). Pinned by
//! `rust/conformance/allomorphy/disjunctive-recheck/` (oracle-diffed) and
//! `pg-parse/tests/disjunctive_recheck_gate.rs`.
//!
//! ## Morph-span derivation
//! `crate::word::MorphRecord` stores only the leftmost interior position (`order`); this module
//! derives each record's span as `[order_i, order_{i+1} - 1]` (sorted ascending; the last record
//! runs to the shape's last interior index).
//!
//! W3.3 (formerly the KNOWN RESIDUAL here): this derivation is exact for **discontinuous** morphs
//! too, because `attribute_morphs` (`morph.rs`) now emits one `MorphRecord` per **contiguous run**
//! of a morph's material (C# `MarkMorphs`' split, `97fa7721`) — a circumfix's two pieces, or a
//! root split by a later infixing rule, are separate records tiling the shape, so each run's env
//! check anchors at its own span, exactly C#'s per-annotation `word.GetMorphs(allomorph)` loop.
//! The old single-merged-record approximation mis-anchored exactly as this module's previous
//! scope note predicted — proven live by the oracle-diffed probing fixture
//! `rust/conformance/allomorphy/discontinuous-env/` (pre-fix: Rust accepted `xpitz`/`muat`, C#
//! rejects both because the environment fails at the *second* piece) and pinned by
//! `pg-parse/tests/discontinuous_env_gate.rs`.

use crate::observations::Decision;
use pg_grammar_model::model::{
    AllomorphId, AllomorphOwner, EnvironmentDef, Grammar, MorphemeId, RootAllomorphDef, StemNameId,
    TableId,
};
use pg_shape::Shape;

use crate::cache::RuleCache;
use crate::morph::transfer::segs_of;
use crate::rewrite::env::{compile_env_allomorph, independent_env_ok, EnvFst};
use crate::stats::{Direction, ObjectKind, StatsCollector};
use crate::trace::{
    EnvironmentResult, EnvironmentSide, FailureReason, NoopSink, RejectionEvidence, TraceHandle,
    TraceObject, TraceSink,
};
use crate::word::morph_layout::MorphLayout;
use crate::word::{MorphRecord, Word, NO_APPLICATION};

/// Every reference grammar resolves char-defs/patterns against table 0, matching `morph.rs`/`rewrite.rs`.
const TABLE: TableId = TableId(0);

/// C# `Allomorph.IsWordValid`'s environment clause (Allomorph.cs:110-125) for one morph occurrence:
/// the span `[start, end]` (inclusive, 0-based interior indices, anchors excluded) must satisfy at
/// least one of `envs`, if any are declared. `start`/`end` double as segment-*positions* in the
/// `include_boundaries=true` sequence `segs_of` builds: every interior node is a Segment or a
/// Boundary, so with boundaries included nothing is filtered out and segment-position `k` is
/// exactly interior index `k` (the same identity `morph.rs`'s `owning_morph`/`MorphRecord.order`
/// convention already relies on).
///
/// Left/right anchoring matches C# exactly: `left_env_ok`/`right_env_ok` (`rewrite.rs`, shared
/// verbatim with the phonological-rule environment matcher) test a suffix of `segs[..start]` ending
/// adjacent to the morph and a prefix of `segs[end+1..]` starting adjacent to it — the Rust
/// equivalent of C#'s `morph.Range.Start.Prev` (right-to-left anchored-to-start) and
/// `morph.Range.End.Next` (left-to-right anchored-to-end) matchers.
///
pub fn environments_ok(
    g: &Grammar,
    envs: &[EnvironmentDef],
    shape: &Shape,
    start: u32,
    end: u32,
) -> bool {
    EnvCheck::Fresh
        .evaluate(
            g,
            AllomorphId::GUESSED,
            envs,
            shape,
            (start, end),
            EnvironmentCapture::Off,
        )
        .is_ok()
}

/// One environment's require/exclude check, shared by the boolean and traced walks.
fn env_side_ok(
    g: &Grammar,
    env: &EnvironmentDef,
    left: Option<&EnvFst>,
    right: Option<&EnvFst>,
    segs: &[pg_fst::Segment],
    start: u32,
    end: u32,
) -> bool {
    let is_match = independent_env_ok(g, left, segs, start as usize, true)
        && independent_env_ok(g, right, segs, end as usize + 1, false);
    if env.require {
        is_match
    } else {
        !is_match
    }
}

/// Environment-matching mode: freshly compiled per call, or read from the `RuleCache`; threaded so the disjunctive loop's candidates share it too.
enum EnvCheck<'a> {
    Fresh,
    Cached(&'a RuleCache, Option<&'a StatsCollector>),
}

#[derive(Clone, Copy)]
enum EnvironmentCapture {
    Off,
    Observe,
    Tree,
}

impl EnvCheck<'_> {
    fn stats(&self) -> Option<&StatsCollector> {
        match self {
            Self::Cached(_, stats) => *stats,
            Self::Fresh => None,
        }
    }

    fn time_owner(
        &self,
        g: &Grammar,
        id: AllomorphId,
    ) -> Option<crate::stats::ObjectTimeGuard<'_>> {
        let EnvCheck::Cached(_, Some(stats)) = self else {
            return None;
        };
        let (kind, object_index, allomorph, morpheme) = match g.allomorph_owners[id.0 as usize] {
            AllomorphOwner::Root(entry, index) => (
                ObjectKind::LexEntry,
                entry.0,
                u32::from(index) + 1,
                g.entries[entry.0 as usize].morpheme,
            ),
            AllomorphOwner::Affix(rule, index) => (
                ObjectKind::MorphRule,
                rule.0,
                u32::from(index) + 1,
                g.mrules[rule.0 as usize]
                    .morpheme()
                    .expect("an affix allomorph has an owning morpheme"),
            ),
        };
        Some(stats.time_enter(
            kind,
            g.morphemes[morpheme.0 as usize].stratum,
            object_index,
            allomorph,
            Direction::Synthesis,
        ))
    }
    fn envs_ok(
        &self,
        g: &Grammar,
        id: AllomorphId,
        envs: &[EnvironmentDef],
        shape: &Shape,
        start: u32,
        end: u32,
    ) -> bool {
        self.evaluate(g, id, envs, shape, (start, end), EnvironmentCapture::Off)
            .is_ok()
    }

    fn eval_one_env(
        g: &Grammar,
        env: &EnvironmentDef,
        cached: Option<&crate::cache::EnvPair>,
        segs: &[pg_fst::Segment],
        start: u32,
        end: u32,
    ) -> bool {
        match cached {
            Some((left, right)) => {
                env_side_ok(g, env, left.as_deref(), right.as_deref(), segs, start, end)
            }
            None => {
                let left = compile_env_allomorph(g, TABLE, env.left.as_ref());
                let right = compile_env_allomorph(g, TABLE, env.right.as_ref());
                env_side_ok(g, env, left.as_ref(), right.as_ref(), segs, start, end)
            }
        }
    }

    fn blocking_envs_ok(
        &self,
        g: &Grammar,
        id: AllomorphId,
        cand_envs: &[EnvironmentDef],
        used_envs: &[EnvironmentDef],
        shape: &Shape,
        span: (u32, u32),
    ) -> bool {
        if cand_envs.is_empty() {
            return true;
        }
        let _time_owner = self.time_owner(g, id);
        let (segs, _node_of) = segs_of(g, TABLE, shape, true);
        let cached = match self {
            EnvCheck::Fresh => None,
            EnvCheck::Cached(cache, _) => Some(&cache.allomorph(id).envs),
        };
        for (index, env) in cand_envs.iter().enumerate() {
            if used_envs.contains(env) {
                continue;
            }
            if !pg_fst::work::consume() {
                return false;
            }
            if Self::eval_one_env(g, env, cached.map(|c| &c[index]), &segs, span.0, span.1) {
                return true;
            }
        }
        false
    }

    /// Retain evaluated alternatives on rejection without visiting any successful branch's remainder.
    fn evaluate(
        &self,
        g: &Grammar,
        id: AllomorphId,
        envs: &[EnvironmentDef],
        shape: &Shape,
        span: (u32, u32),
        capture: EnvironmentCapture,
    ) -> Result<(), Vec<EnvironmentResult>> {
        let (start, end) = span;
        if envs.is_empty() {
            return Ok(());
        }
        let _time_owner = self.time_owner(g, id);
        let (segs, _node_of) = segs_of(g, TABLE, shape, true);
        let cached = match self {
            EnvCheck::Fresh => None,
            EnvCheck::Cached(cache, _) => Some(&cache.allomorph(id).envs),
        };
        let mut results = Vec::new();
        for (index, env) in envs.iter().enumerate() {
            if !pg_fst::work::consume() {
                return Err(results);
            }
            let accepted = Self::eval_one_env(g, env, cached.map(|c| &c[index]), &segs, start, end);
            if accepted {
                return Ok(());
            }
            if !matches!(capture, EnvironmentCapture::Off) {
                let source = match capture {
                    EnvironmentCapture::Tree => env.source.as_ref(),
                    _ => None,
                };
                let unmet = if env.require {
                    // Naming the failed side re-runs the matchers, which must not spend the parse's work: a traced parse keeps the cost of an untraced one. Under a recorder, those checks share the word's `2 * work_cap` bound via `suspend_counted`.
                    let _free = pg_fst::work::active_budget().map(|budget| {
                        if matches!(capture, EnvironmentCapture::Observe) {
                            budget.suspend_counted()
                        } else {
                            budget.suspend()
                        }
                    });
                    {
                        let sides = |left: Option<&EnvFst>, right: Option<&EnvFst>| {
                            let left_ok = independent_env_ok(g, left, &segs, start as usize, true);
                            let right_ok =
                                independent_env_ok(g, right, &segs, end as usize + 1, false);
                            match (left_ok, right_ok) {
                                (false, false) => Some(EnvironmentSide::Both),
                                (false, true) => Some(EnvironmentSide::Left),
                                (true, false) => Some(EnvironmentSide::Right),
                                (true, true) => None,
                            }
                        };
                        match cached {
                            Some(cache) => {
                                sides(cache[index].0.as_deref(), cache[index].1.as_deref())
                            }
                            None => sides(
                                compile_env_allomorph(g, TABLE, env.left.as_ref()).as_ref(),
                                compile_env_allomorph(g, TABLE, env.right.as_ref()).as_ref(),
                            ),
                        }
                    }
                } else {
                    None
                };
                results.push(EnvironmentResult {
                    index,
                    require: env.require,
                    accepted,
                    unmet,
                    source_id: source.and_then(|s| s.id.clone()),
                    authored_text: source.and_then(|s| s.text.clone()),
                });
            }
        }
        Err(results)
    }
}

/// The free-fluctuation equality relation (C# `Allomorph.ConstraintsEqual`, Allomorph.cs:100-108):
/// two root allomorphs compare equal iff their `environments` (as a set) and `is_bound` agree.
/// `stem_name` is deliberately excluded, matching C#'s own override. `pub` so other crates that
/// need this exact relation (e.g. a static characterization of a grammar's constructs) reuse it
/// rather than keeping a second copy that could drift from it.
pub fn root_constraints_equal(a: &RootAllomorphDef, b: &RootAllomorphDef) -> bool {
    crate::morph::synthesis_affix::env_set_equal(&a.environments, &b.environments)
        && a.is_bound == b.is_bound
}

/// Matches iff at least one of `sn`'s regions subsumes `fs`, mirroring C# `StemName.IsRequiredMatch`.
fn stem_name_required_match(
    g: &Grammar,
    sn: StemNameId,
    fs: &pg_featstruct::FeatureStruct,
) -> bool {
    g.stem_names[sn.0 as usize]
        .regions
        .iter()
        .any(|&r| pg_featstruct::subsumes(g.fs_interner.get(r), fs))
}

/// A member's required match: at least one region is compatible (unifiable) with what is known about the member, so an unstated feature is unknown and never held against the stem. A head keeps hc.dll's containment.
fn stem_name_required_for(
    g: &Grammar,
    sn: StemNameId,
    fs: &pg_featstruct::FeatureStruct,
    member: bool,
) -> bool {
    if !member {
        return stem_name_required_match(g, sn, fs);
    }
    g.stem_names[sn.0 as usize]
        .regions
        .iter()
        .any(|&r| pg_featstruct::is_unifiable(g.fs_interner.get(r), fs))
}

/// Every region of `sn` not also declared by `exclude_from` must fail to subsume `fs`; shared regions are exempt.
fn stem_name_excluded_match(
    g: &Grammar,
    sn: StemNameId,
    fs: &pg_featstruct::FeatureStruct,
    exclude_from: Option<StemNameId>,
) -> bool {
    let sn_regions = &g.stem_names[sn.0 as usize].regions;
    let exempt: &[pg_featstruct::FsId] = match exclude_from {
        Some(other) => &g.stem_names[other.0 as usize].regions,
        None => &[],
    };
    sn_regions
        .iter()
        .filter(|r| !exempt.contains(r))
        .all(|&r| !pg_featstruct::subsumes(g.fs_interner.get(r), fs))
}

/// The features a root's stem name is judged by, and how its required match reads them. A head root (and a word with no compound) answers to the whole word's features, and a required stem name needs a region that contains them (hc.dll's `IsRequiredMatch`). A folded compound non-head root answers to the features of the member it sits in (machine#663, divergence 142, #939): its own entry's features, what the compound rule states for it, and what its own affixes added. For a member a required stem name needs a region that is compatible (unifiable) with those features, and an excluded one is ruled out when the features lie inside another allomorph's region.
struct StemNameScope<'a> {
    fs: &'a pg_featstruct::FeatureStruct,
    member: bool,
}

/// A non-head is found by the application number its root record carries, never by allomorph id alone, and takes that member's features (the compound step left them on the member: entry plus rule-stated plus own affixes); a record that is in no non-head (or has no application) falls back to the head rule, which is hc.dll's.
fn stem_name_scope<'a>(w: &'a Word, m: &MorphRecord) -> StemNameScope<'a> {
    if m.application != 0 && m.application != NO_APPLICATION {
        if let Some(fs) = stamped_member_features(w, m.application, m.allomorph) {
            return StemNameScope { fs, member: true };
        }
    }
    StemNameScope {
        fs: &w.syn_fs,
        member: false,
    }
}

/// The consumed member whose root the compound step stamped with `application` (the same number the final word's root record carries), so one allomorph used by two members reads each member's own features.
fn stamped_member_features(
    w: &Word,
    application: u8,
    allomorph: AllomorphId,
) -> Option<&pg_featstruct::FeatureStruct> {
    w.extras
        .non_heads()
        .iter()
        .find(|nh| {
            nh.morphs
                .iter()
                .any(|r| r.application == application && r.allomorph == allomorph)
        })
        .map(|nh| &nh.syn_fs)
}

/// The first failing stem-name predicate, shared by normal and disjunctive validation.
fn stem_name_gate_reason(
    g: &Grammar,
    allos: &[RootAllomorphDef],
    idx: usize,
    scope: StemNameScope<'_>,
    stats: Option<&StatsCollector>,
) -> Option<FailureReason> {
    let StemNameScope { fs, member } = scope;
    let allo = &allos[idx];
    if let Some(sn) = allo.stem_name {
        if !observe_allomorph(
            g,
            stats,
            allo.id,
            crate::stats::GateFeature::StemName(sn.0, false),
            stem_name_required_for(g, sn, fs, member),
        ) {
            return Some(FailureReason::RequiredStemName);
        }
    }
    if stem_names_exclude(g, allos, idx, fs, stats) {
        Some(FailureReason::ExcludedStemName)
    } else {
        None
    }
}

/// Another allomorph's stem name rules `allos[idx]` out.
fn stem_names_exclude(
    g: &Grammar,
    allos: &[RootAllomorphDef],
    idx: usize,
    fs: &pg_featstruct::FeatureStruct,
    stats: Option<&StatsCollector>,
) -> bool {
    let allo = &allos[idx];
    !allos
        .iter()
        .enumerate()
        .filter(|&(i, _)| i != idx)
        .filter_map(|(_, other)| other.stem_name)
        .all(|sn| {
            observe_allomorph(
                g,
                stats,
                allo.id,
                crate::stats::GateFeature::StemName(sn.0, true),
                stem_name_excluded_match(g, sn, fs, allo.stem_name),
            )
        })
}

/// Every region of `used` that the member could still turn out to fill lies, with what is known about the member, inside a region of `earlier`.
fn stem_name_covers(
    g: &Grammar,
    earlier: StemNameId,
    used: StemNameId,
    fs: &pg_featstruct::FeatureStruct,
) -> bool {
    g.stem_names[used.0 as usize].regions.iter().all(|&r| {
        pg_featstruct::unify(fs, g.fs_interner.get(r))
            .is_none_or(|filled| stem_name_required_match(g, earlier, &filled))
    })
}

/// Whether the stem names let the earlier allomorph `allos[earlier]` block `allos[used]`. A head asks only whether the earlier one is itself valid, as hc.dll does. A compound non-head may state too little to choose, so there the earlier one blocks only if it passes wherever the used one passes, however the unstated features are filled (PanGloss#1819, divergence 142): without a stem name it never blocks a stem-named one.
fn earlier_stem_name_may_block(
    g: &Grammar,
    allos: &[RootAllomorphDef],
    earlier: usize,
    used: usize,
    scope: StemNameScope<'_>,
    stats: Option<&StatsCollector>,
) -> bool {
    if !scope.member {
        return stem_name_gate_reason(g, allos, earlier, scope, stats).is_none();
    }
    let fs = scope.fs;
    let required_ok = match (allos[earlier].stem_name, allos[used].stem_name) {
        (None, None) => true,
        (None, Some(_)) => false,
        (Some(a), used_name) => observe_allomorph(
            g,
            stats,
            allos[earlier].id,
            crate::stats::GateFeature::StemName(a.0, false),
            match used_name {
                Some(b) => stem_name_covers(g, a, b, fs),
                None => stem_name_required_match(g, a, fs),
            },
        ),
    };
    required_ok && !stem_names_exclude(g, allos, earlier, fs, stats)
}

/// Walks every adjacent pair between `i` and `j`; `i == j` is vacuously true.
pub(crate) fn free_fluctuates<T>(
    allos: &[T],
    i: usize,
    j: usize,
    eq: impl Fn(&T, &T) -> bool,
) -> bool {
    let (lo, hi) = if i < j { (i, j) } else { (j, i) };
    (lo..hi).all(|k| eq(&allos[k], &allos[k + 1]))
}

/// The hull of the pieces of `m`'s application (records of one allomorph that share its `application`), over which a root's or an affix's own environment and its disjunctive candidates are tested (divergence 138); a record that is its whole application, or has none (`NO_APPLICATION`), keeps `own`, and a compound's second root is a different application.
fn application_span(
    w: &Word,
    layout: &MorphLayout,
    m: &MorphRecord,
    own: (u32, u32),
) -> (u32, u32) {
    let mut span = own;
    for (r, &(s, e)) in w.morphs.iter().zip(&layout.record_ranges) {
        if m.shares_application(r) {
            span = (span.0.min(s), span.1.max(e));
        }
    }
    span
}

/// Recorded passed-over indices, or every earlier index when none were recorded (root morphs).
fn disjunctive_candidates(m: &MorphRecord, own_index: usize) -> Vec<usize> {
    match &m.passed_over {
        Some(list) => list.iter().map(|&x| x as usize).collect(),
        None => (0..own_index).collect(),
    }
}

mod co_occurrence;
pub use co_occurrence::candidate_morpheme_co_occurrence_ok;
use co_occurrence::{
    allomorph_co_occurrence_evidence, allomorph_co_occurrence_ok,
    first_failed_allomorph_co_occurrence_rule, first_failed_morpheme_co_occurrence_rule,
    morpheme_co_occurrence_evidence,
};

/// C# `Morpher.IsWordValid`'s final clause (Morpher.cs:581): every *distinct* allomorph used
/// anywhere in the word (compounding synthesis already flattens non-head morphs into `w.morphs`
/// before this runs — see `morph.rs::synth_compound_subrule`'s `attribute_morphs` call) passes its
/// own `Allomorph.IsWordValid`.
///
pub fn allomorphs_valid(g: &Grammar, w: &Word) -> bool {
    let sink = NoopSink;
    allomorphs_valid_impl(g, w, EnvCheck::Fresh, &sink, TraceHandle::DUMMY)
}

pub fn allomorphs_valid_cached_traced(
    g: &Grammar,
    w: &Word,
    cache: &RuleCache,
    trace: &dyn TraceSink,
    parent: TraceHandle,
) -> bool {
    allomorphs_valid_cached_traced_with_stats(g, w, cache, trace, parent, None)
}

/// Checks obligatory features and root stem-name gates; records gate stats only on rejection so passing words are not double-counted.
pub fn phonology_free_valid(g: &Grammar, w: &Word, stats: Option<&StatsCollector>) -> bool {
    fn contains_feat(fs: &pg_featstruct::FeatureStruct, feat: pg_featstruct::FeatId) -> bool {
        if fs.get(feat).is_some() {
            return true;
        }
        fs.entries().iter().any(|(_, v)| match v {
            pg_featstruct::FeatureValue::Complex(inner) => contains_feat(inner, feat),
            pg_featstruct::FeatureValue::Symbolic(_) => false,
        })
    }
    if w.obligatory.iter().any(|&f| !contains_feat(&w.syn_fs, f)) {
        if w.collect_partials() {
            crate::partials::record(
                crate::partials::FailureKind::RootGate,
                crate::partials::RejectingObject::Stratum(w.stratum),
            );
        }
        return false;
    }
    for m in &w.morphs {
        if m.allomorph == AllomorphId::GUESSED {
            if let Some(gr) = m
                .runtime_root
                .as_ref()
                .and_then(|root| match root.as_ref() {
                    crate::word::RuntimeRoot::Guessed(root) => Some(root),
                    crate::word::RuntimeRoot::Supplied(_) => None,
                })
            {
                let allos = &g.entries[gr.pattern_entry.0 as usize].allomorphs;
                if let Some(def) = allos.iter().find(|a| a.id == gr.pattern_allo) {
                    if let Some(sn) = def.stem_name {
                        let scope = stem_name_scope(w, m);
                        if !stem_name_required_for(g, sn, scope.fs, scope.member) {
                            observe_allomorph(
                                g,
                                stats,
                                def.id,
                                crate::stats::GateFeature::StemName(sn.0, false),
                                false,
                            );
                            if w.collect_partials() {
                                record_partial_gate(g, def.id);
                            }
                            return false;
                        }
                    }
                }
            }
            continue;
        }
        if let AllomorphOwner::Root(le, idx) = g.allomorph_owners[m.allomorph.0 as usize] {
            let allos = &g.entries[le.0 as usize].allomorphs;
            if stem_name_gate_reason(g, allos, idx as usize, stem_name_scope(w, m), None).is_some()
            {
                if stats.is_some() {
                    let _ =
                        stem_name_gate_reason(g, allos, idx as usize, stem_name_scope(w, m), stats);
                }
                if w.collect_partials() {
                    record_partial_gate(g, m.allomorph);
                }
                return false;
            }
        }
    }
    true
}

/// Validates cached allomorphs and attribute environment matching to their owners when collecting stats.
pub fn allomorphs_valid_cached_traced_with_stats(
    g: &Grammar,
    w: &Word,
    cache: &RuleCache,
    trace: &dyn TraceSink,
    parent: TraceHandle,
    stats: Option<&StatsCollector>,
) -> bool {
    allomorphs_valid_impl(g, w, EnvCheck::Cached(cache, stats), trace, parent)
}

fn record_partial_gate(g: &Grammar, object: AllomorphId) {
    let kind = match g.allomorph_owners.get(object.0 as usize) {
        Some(AllomorphOwner::Affix(..)) => crate::partials::FailureKind::AffixGate,
        _ => crate::partials::FailureKind::RootGate,
    };
    crate::partials::record(kind, crate::partials::RejectingObject::Allomorph(object));
}

fn fail(
    g: &Grammar,
    object: AllomorphId,
    trace: &dyn TraceSink,
    parent: TraceHandle,
    w: &Word,
    reason: FailureReason,
) -> bool {
    if w.collect_partials() {
        record_partial_gate(g, object);
    }
    match trace.mode() {
        crate::trace::TraceMode::Tree => {
            let event = trace.failed(parent, w, reason);
            if trace.captures_failure_context() {
                trace.set_failed_allomorph(event, object);
            }
        }
        crate::trace::TraceMode::Observe(recorder)
            if matches!(reason, FailureReason::BoundRoot) =>
        {
            recorder.record_terminal(w, Decision::BoundRoot { allomorph: object });
        }
        crate::trace::TraceMode::Observe(recorder) => crate::observations::record_terminal_or_cut(
            recorder,
            w,
            Decision::ValidityRejected {
                stratum: w.stratum,
                allomorph: Some(object),
            },
        ),
        _ => {}
    }
    false
}

/// Reject a word whose used allomorph lost to an earlier eligible one; `(blocked, blocker)` are the used and the winning allomorph.
fn fail_allomorph_blocked(
    g: &Grammar,
    object: AllomorphId,
    (blocked, blocker): (AllomorphId, AllomorphId),
    trace: &dyn TraceSink,
    parent: TraceHandle,
    w: &Word,
) -> bool {
    if let Some(recorder) = trace.mode().recorder() {
        crate::observations::record_terminal_or_cut(
            recorder,
            w,
            Decision::AllomorphBlocked { blocked, blocker },
        );
        if w.collect_partials() {
            record_partial_gate(g, object);
        }
        return false;
    }
    fail_with_context(
        g,
        object,
        trace,
        parent,
        w,
        FailureReason::DisjunctiveAllomorph,
        || crate::trace::FailureContext {
            required: None,
            actual: None,
            environment: None,
            evidence: Some(RejectionEvidence::AllomorphBlocked { blocked, blocker }),
        },
    )
}

/// Capture values at the already-fired gate. The closure is never evaluated for ordinary parses.
fn fail_with_context(
    g: &Grammar,
    object: AllomorphId,
    trace: &dyn TraceSink,
    parent: TraceHandle,
    w: &Word,
    reason: FailureReason,
    context: impl FnOnce() -> crate::trace::FailureContext,
) -> bool {
    if w.collect_partials() {
        record_partial_gate(g, object);
    }
    match trace.mode() {
        crate::trace::TraceMode::Tree => {
            let event = trace.failed(parent, w, reason);
            if trace.captures_failure_context() {
                trace.set_failed_allomorph(event, object);
                trace.set_failure_context(event, context());
            }
        }
        crate::trace::TraceMode::Observe(recorder)
            if !matches!(reason, FailureReason::Environments) =>
        {
            crate::observations::record_terminal_or_cut(
                recorder,
                w,
                Decision::ValidityRejected {
                    stratum: w.stratum,
                    allomorph: Some(object),
                },
            );
        }
        _ => {}
    }
    false
}

struct EnvironmentRejection {
    object: AllomorphId,
    constraint_owner: AllomorphId,
    span: (u32, u32),
    alternatives: Vec<EnvironmentResult>,
}

fn fail_with_environment_context(
    g: &Grammar,
    trace: &dyn TraceSink,
    parent: TraceHandle,
    w: &Word,
    rejection: EnvironmentRejection,
    legacy_environment: impl FnOnce() -> String,
) -> bool {
    if let Some(recorder) = trace.mode().recorder() {
        crate::observations::record_terminal_or_cut(
            recorder,
            w,
            Decision::Environment {
                constraint_owner: rejection.constraint_owner,
                allomorph: rejection.object,
                span: rejection.span,
                alternatives: &rejection.alternatives,
            },
        );
    }
    fail_with_context(
        g,
        rejection.constraint_owner,
        trace,
        parent,
        w,
        FailureReason::Environments,
        || {
            let (start, end) = rejection.span;
            let allomorph = rejection.object;
            crate::trace::FailureContext {
                required: Some(
                    "at least one declared environment must accept this morph span".into(),
                ),
                actual: Some(format!(
                    "allomorph {allomorph:?}, interior span {start}..={end}, shape {:?}",
                    w.shape
                )),
                environment: Some(legacy_environment()),
                evidence: Some(RejectionEvidence::Environments {
                    object: TraceObject::Allomorph(allomorph),
                    constraint_owner: TraceObject::Allomorph(rejection.constraint_owner),
                    start,
                    end,
                    alternatives: rejection.alternatives,
                }),
            }
        },
    )
}
fn allomorphs_valid_impl(
    g: &Grammar,
    w: &Word,
    check: EnvCheck,
    trace: &dyn TraceSink,
    parent: TraceHandle,
) -> bool {
    let parent = w.trace.unwrap_or(parent);
    if w.morphs.is_empty() {
        return true;
    }
    let environment_capture = match trace.mode() {
        crate::trace::TraceMode::Observe(recorder) if !recorder.is_saturated() => {
            EnvironmentCapture::Observe
        }
        crate::trace::TraceMode::Tree if trace.captures_failure_context() => {
            EnvironmentCapture::Tree
        }
        _ => EnvironmentCapture::Off,
    };
    let layout = MorphLayout::decode(&w.morphs, w.shape.len(), &w.extras);
    let mut sorted_indices: Vec<usize> = (0..w.morphs.len()).collect();
    sorted_indices.sort_by_key(|&index| w.morphs[index].order);
    let sorted: Vec<&MorphRecord> = sorted_indices
        .iter()
        .map(|&index| &w.morphs[index])
        .collect();

    // Distinct allomorphs used (deduped by id), not morph-record/piece count.
    let distinct_count = {
        let mut ids: Vec<u32> = sorted.iter().map(|m| m.allomorph.0).collect();
        ids.sort_unstable();
        ids.dedup();
        ids.len()
    };

    // One entry per application, so a split morph counts once and a repeated key is still seen (gh-2091).
    let occurrences = w.applications_in_morph_order();
    let morph_list_allomorphs: Vec<AllomorphId> = occurrences.iter().map(|m| m.allomorph).collect();
    let morph_list_morphemes: Vec<MorphemeId> = occurrences.iter().map(|m| m.morpheme).collect();

    for (i, m) in sorted.iter().enumerate() {
        let owner_id = if m.allomorph == AllomorphId::GUESSED {
            m.runtime_root
                .as_ref()
                .and_then(|root| match root.as_ref() {
                    crate::word::RuntimeRoot::Guessed(root) => Some(root.pattern_allo),
                    crate::word::RuntimeRoot::Supplied(_) => None,
                })
        } else {
            Some(m.allomorph)
        };
        // Attribute the entire validation of this morph to its owner.
        let _owner = owner_id.and_then(|id| check.time_owner(g, id));
        if !pg_fst::work::consume() {
            return false;
        }
        let (start, end) = layout.record_ranges[sorted_indices[i]];

        // The guessed root has no `allomorph_owners` row; delegate checks to the real pattern allomorph it was matched against instead.
        if m.allomorph == AllomorphId::GUESSED {
            let Some(gr) = m
                .runtime_root
                .as_ref()
                .and_then(|root| match root.as_ref() {
                    crate::word::RuntimeRoot::Guessed(root) => Some(root),
                    crate::word::RuntimeRoot::Supplied(_) => None,
                })
            else {
                // A supplied root, or a compound non-head folded into the head word, has no grammar allomorph restrictions.
                continue;
            };
            let allos = &g.entries[gr.pattern_entry.0 as usize].allomorphs;
            let idx = allos
                .iter()
                .position(|a| a.id == gr.pattern_allo)
                .expect("guessed_root.pattern_allo must be one of its owning entry's allomorphs");
            let def = &allos[idx];
            if def.is_bound && lone_bound_root(&sorted, m.allomorph, distinct_count) {
                return fail(
                    g,
                    owner_id.unwrap_or(m.allomorph),
                    trace,
                    parent,
                    w,
                    FailureReason::BoundRoot,
                );
            }
            // Primary stem-name clause only; the fabricated entry has exactly one allomorph, so the sibling-exclusion loop is a no-op here. A guess is always the head root (Machine `Morpher.LexicalGuess` sets the guessed root on the head word), so the scope is the whole word's.
            let scope = stem_name_scope(w, m);
            if let Some(sn) = def.stem_name {
                if !observe_allomorph(
                    g,
                    check.stats(),
                    def.id,
                    crate::stats::GateFeature::StemName(sn.0, false),
                    stem_name_required_for(g, sn, scope.fs, scope.member),
                ) {
                    return fail(
                        g,
                        owner_id.unwrap_or(m.allomorph),
                        trace,
                        parent,
                        w,
                        FailureReason::RequiredStemName,
                    );
                }
            }
            // Keyed on the guessed sentinel ids, which never equal any real id in the morph lists.
            if let Some(rule_index) = first_failed_allomorph_co_occurrence_rule(
                &def.co_occurrence,
                m.allomorph,
                &morph_list_allomorphs,
            ) {
                return fail_with_context(
                    g,
                    owner_id.unwrap_or(m.allomorph),
                    trace,
                    parent,
                    w,
                    FailureReason::AllomorphCoOccurrenceRules,
                    || crate::trace::FailureContext {
                        evidence: Some(allomorph_co_occurrence_evidence(
                            &def.co_occurrence,
                            rule_index,
                            m.allomorph,
                            gr.pattern_allo,
                            &morph_list_allomorphs,
                        )),
                        ..Default::default()
                    },
                );
            }
            let pattern_morpheme = g.entries[gr.pattern_entry.0 as usize].morpheme;
            let pattern_rules = &g.morphemes[pattern_morpheme.0 as usize].co_occurrence;
            if let Some(rule_index) = first_failed_morpheme_co_occurrence_rule(
                pattern_rules,
                m.morpheme,
                &morph_list_morphemes,
            ) {
                return fail_with_context(
                    g,
                    owner_id.unwrap_or(m.allomorph),
                    trace,
                    parent,
                    w,
                    FailureReason::MorphemeCoOccurrenceRules,
                    || crate::trace::FailureContext {
                        evidence: Some(morpheme_co_occurrence_evidence(
                            pattern_rules,
                            rule_index,
                            m.morpheme,
                            pattern_morpheme,
                            &morph_list_morphemes,
                        )),
                        ..Default::default()
                    },
                );
            }
            // Reuses the pattern allomorph's own cached environment matcher; no per-guess compilation.
            if let Err(alternatives) = check.evaluate(
                g,
                gr.pattern_allo,
                &def.environments,
                &w.shape,
                (start, end),
                environment_capture,
            ) {
                return fail_with_environment_context(
                    g,
                    trace,
                    parent,
                    w,
                    EnvironmentRejection {
                        object: m.allomorph,
                        constraint_owner: gr.pattern_allo,
                        span: (start, end),
                        alternatives,
                    },
                    || format!("{:?}", def.environments),
                );
            }
            // No disjunctive re-check: the fabricated entry has exactly one allomorph, so the candidate set is empty.
            continue;
        }

        match g.allomorph_owners[m.allomorph.0 as usize] {
            AllomorphOwner::Root(le, idx) => {
                let allos = &g.entries[le.0 as usize].allomorphs;
                let def = &allos[idx as usize];
                if def.is_bound && lone_bound_root(&sorted, m.allomorph, distinct_count) {
                    return fail(
                        g,
                        owner_id.unwrap_or(m.allomorph),
                        trace,
                        parent,
                        w,
                        FailureReason::BoundRoot,
                    );
                }
                // Stem-name gate sits between the bound-root gate and the co-occurrence gates, matching C#'s order.
                if let Some(reason) = stem_name_gate_reason(
                    g,
                    allos,
                    idx as usize,
                    stem_name_scope(w, m),
                    check.stats(),
                ) {
                    return fail(g, owner_id.unwrap_or(m.allomorph), trace, parent, w, reason);
                }
                // Allomorph-level rules, then morpheme-level rules, both before the environments check below, matching C#'s order.
                if let Some(rule_index) = first_failed_allomorph_co_occurrence_rule(
                    &def.co_occurrence,
                    m.allomorph,
                    &morph_list_allomorphs,
                ) {
                    return fail_with_context(
                        g,
                        owner_id.unwrap_or(m.allomorph),
                        trace,
                        parent,
                        w,
                        FailureReason::AllomorphCoOccurrenceRules,
                        || crate::trace::FailureContext {
                            evidence: Some(allomorph_co_occurrence_evidence(
                                &def.co_occurrence,
                                rule_index,
                                m.allomorph,
                                m.allomorph,
                                &morph_list_allomorphs,
                            )),
                            ..Default::default()
                        },
                    );
                }
                let morpheme_rules = &g.morphemes[m.morpheme.0 as usize].co_occurrence;
                if let Some(rule_index) = first_failed_morpheme_co_occurrence_rule(
                    morpheme_rules,
                    m.morpheme,
                    &morph_list_morphemes,
                ) {
                    return fail_with_context(
                        g,
                        owner_id.unwrap_or(m.allomorph),
                        trace,
                        parent,
                        w,
                        FailureReason::MorphemeCoOccurrenceRules,
                        || crate::trace::FailureContext {
                            evidence: Some(morpheme_co_occurrence_evidence(
                                morpheme_rules,
                                rule_index,
                                m.morpheme,
                                m.morpheme,
                                &morph_list_morphemes,
                            )),
                            ..Default::default()
                        },
                    );
                }
                let span = application_span(w, &layout, m, (start, end));
                if let Err(alternatives) = check.evaluate(
                    g,
                    m.allomorph,
                    &def.environments,
                    &w.shape,
                    span,
                    environment_capture,
                ) {
                    return fail_with_environment_context(
                        g,
                        trace,
                        parent,
                        w,
                        EnvironmentRejection {
                            object: m.allomorph,
                            constraint_owner: m.allomorph,
                            span,
                            alternatives,
                        },
                        || format!("{:?}", def.environments),
                    );
                }

                // The candidate's own allomorph-co-occurrence rules are checked here; morpheme-level rules are provably a
                // no-op per candidate and are intentionally omitted -- see docs/research/pg-rules-validity-design-notes.md.
                for ci in disjunctive_candidates(m, idx as usize) {
                    let _candidate_owner = check.time_owner(g, allos[ci].id);
                    if !pg_fst::work::consume() {
                        return false;
                    }
                    let cand = &allos[ci];
                    if free_fluctuates(allos, ci, idx as usize, root_constraints_equal) {
                        continue;
                    }
                    let cand_matches = if cand.is_bound == def.is_bound
                        && crate::morph::synthesis_affix::env_sets_overlap(
                            &cand.environments,
                            &def.environments,
                        ) {
                        check.blocking_envs_ok(
                            g,
                            cand.id,
                            &cand.environments,
                            &def.environments,
                            &w.shape,
                            span,
                        )
                    } else {
                        check.envs_ok(g, cand.id, &cand.environments, &w.shape, span.0, span.1)
                    };
                    if cand_matches
                        && !(cand.is_bound && lone_bound_root(&sorted, m.allomorph, distinct_count))
                        && earlier_stem_name_may_block(
                            g,
                            allos,
                            ci,
                            idx as usize,
                            stem_name_scope(w, m),
                            check.stats(),
                        )
                        && allomorph_co_occurrence_ok(
                            &cand.co_occurrence,
                            m.allomorph,
                            &morph_list_allomorphs,
                        )
                    {
                        return fail_allomorph_blocked(
                            g,
                            owner_id.unwrap_or(m.allomorph),
                            (m.allomorph, cand.id),
                            trace,
                            parent,
                            w,
                        );
                    }
                }
            }
            AllomorphOwner::Affix(mr, idx) => {
                // Shared by `AffixProcessRule` and `RealizationalAffixProcessRule` allomorphs; `affix_allomorphs` centralizes the lookup.
                let allos = g.mrules[mr.0 as usize].affix_allomorphs().expect(
                    "compounding rules mint no AllomorphId (no per-allomorph registry entry)",
                );
                let def = &allos[idx as usize];
                if !observe_syn(
                    g,
                    check.stats(),
                    def.id,
                    def.required_syn_fs,
                    pg_featstruct::subsumes(g.fs_interner.get(def.required_syn_fs), &w.syn_fs),
                ) {
                    return fail_with_context(
                        g,
                        owner_id.unwrap_or(m.allomorph),
                        trace,
                        parent,
                        w,
                        FailureReason::RequiredSyntacticFeatureStruct,
                        || crate::trace::FailureContext {
                            required: Some(format!("{:?}", g.fs_interner.get(def.required_syn_fs))),
                            actual: Some(format!("{:?}", w.syn_fs)),
                            environment: None,
                            evidence: Some(RejectionEvidence::SyntacticFeatures {
                                object: TraceObject::Allomorph(m.allomorph),
                                required: g.fs_interner.get(def.required_syn_fs).clone(),
                                actual: w.syn_fs.clone(),
                            }),
                        },
                    );
                }
                // Same allomorph-then-morpheme co-occurrence ordering as the root arm above.
                if let Some(rule_index) = first_failed_allomorph_co_occurrence_rule(
                    &def.co_occurrence,
                    m.allomorph,
                    &morph_list_allomorphs,
                ) {
                    return fail_with_context(
                        g,
                        owner_id.unwrap_or(m.allomorph),
                        trace,
                        parent,
                        w,
                        FailureReason::AllomorphCoOccurrenceRules,
                        || crate::trace::FailureContext {
                            evidence: Some(allomorph_co_occurrence_evidence(
                                &def.co_occurrence,
                                rule_index,
                                m.allomorph,
                                m.allomorph,
                                &morph_list_allomorphs,
                            )),
                            ..Default::default()
                        },
                    );
                }
                let morpheme_rules = &g.morphemes[m.morpheme.0 as usize].co_occurrence;
                if let Some(rule_index) = first_failed_morpheme_co_occurrence_rule(
                    morpheme_rules,
                    m.morpheme,
                    &morph_list_morphemes,
                ) {
                    return fail_with_context(
                        g,
                        owner_id.unwrap_or(m.allomorph),
                        trace,
                        parent,
                        w,
                        FailureReason::MorphemeCoOccurrenceRules,
                        || crate::trace::FailureContext {
                            evidence: Some(morpheme_co_occurrence_evidence(
                                morpheme_rules,
                                rule_index,
                                m.morpheme,
                                m.morpheme,
                                &morph_list_morphemes,
                            )),
                            ..Default::default()
                        },
                    );
                }
                let span = application_span(w, &layout, m, (start, end));
                if let Err(alternatives) = check.evaluate(
                    g,
                    m.allomorph,
                    &def.environments,
                    &w.shape,
                    span,
                    environment_capture,
                ) {
                    return fail_with_environment_context(
                        g,
                        trace,
                        parent,
                        w,
                        EnvironmentRejection {
                            object: m.allomorph,
                            constraint_owner: m.allomorph,
                            span,
                            alternatives,
                        },
                        || format!("{:?}", def.environments),
                    );
                }
                // Same disjunctive re-check shape as the root arm above (see its comment).
                for ci in disjunctive_candidates(m, idx as usize) {
                    let _candidate_owner = check.time_owner(g, allos[ci].id);
                    if !pg_fst::work::consume() {
                        return false;
                    }
                    let cand = &allos[ci];
                    if crate::morph::synthesis_affix::affix_free_fluctuates(
                        g,
                        allos,
                        ci,
                        idx as usize,
                    ) {
                        continue;
                    }
                    let cand_matches = if crate::morph::synthesis_affix::affix_overlap_exempt(
                        g,
                        allos,
                        ci,
                        idx as usize,
                    ) {
                        check.blocking_envs_ok(
                            g,
                            cand.id,
                            &cand.environments,
                            &def.environments,
                            &w.shape,
                            span,
                        )
                    } else {
                        check.envs_ok(g, cand.id, &cand.environments, &w.shape, span.0, span.1)
                    };
                    if cand_matches
                        && observe_syn(
                            g,
                            check.stats(),
                            cand.id,
                            cand.required_syn_fs,
                            pg_featstruct::subsumes(
                                g.fs_interner.get(cand.required_syn_fs),
                                &w.syn_fs,
                            ),
                        )
                        && allomorph_co_occurrence_ok(
                            &cand.co_occurrence,
                            m.allomorph,
                            &morph_list_allomorphs,
                        )
                    {
                        return fail_allomorph_blocked(
                            g,
                            owner_id.unwrap_or(m.allomorph),
                            (m.allomorph, cand.id),
                            trace,
                            parent,
                            w,
                        );
                    }
                }
            }
        }
    }
    true
}

fn observe_allomorph(
    g: &Grammar,
    stats: Option<&StatsCollector>,
    id: AllomorphId,
    feature: crate::stats::GateFeature,
    passed: bool,
) -> bool {
    if let Some(stats) = stats {
        let (kind, index) = match g.allomorph_owners[id.0 as usize] {
            AllomorphOwner::Root(entry, _) => (ObjectKind::LexEntry, entry.0),
            AllomorphOwner::Affix(rule, _) => (ObjectKind::MorphRule, rule.0),
        };
        stats.record_gate(kind, index, feature, passed);
    }
    passed
}

fn observe_syn(
    g: &Grammar,
    stats: Option<&StatsCollector>,
    id: AllomorphId,
    fs: pg_featstruct::FsId,
    passed: bool,
) -> bool {
    if stats.is_some() && !g.fs_interner.get(fs).is_empty() {
        observe_allomorph(
            g,
            stats,
            id,
            crate::stats::GateFeature::Syntactic(fs.0),
            passed,
        );
    }
    passed
}

/// Whether a bound root is the word's lone morph: one distinct allomorph in the word and one morph of it. A root compounded with itself through one allomorph has two morphs of it, which the fixed reference accepts (`sillsdev/machine#695`).
fn lone_bound_root(sorted: &[&MorphRecord], allomorph: AllomorphId, distinct_count: usize) -> bool {
    if distinct_count != 1 {
        return false;
    }
    let mut applications: Vec<u8> = Vec::new();
    let mut unshared = 0usize;
    for m in sorted.iter().filter(|m| m.allomorph == allomorph) {
        if m.application == crate::word::NO_APPLICATION {
            unshared += 1;
        } else if !applications.contains(&m.application) {
            applications.push(m.application);
        }
    }
    applications.len() + unshared <= 1
}
