//! Compile-once FST pattern cache.
//!
//! Every matcher the phonological/morphological rule engines use is a pure function of
//! grammar-static data — a rule/subrule/allomorph pattern, a direction, and a char-def table — never
//! of the runtime word/shape being parsed. C# compiles each one exactly once, at `Morpher`
//! construction (`XmlLanguageLoader`/the `Matcher`/`PatternRuleSpec` build pass). This Rust engine
//! historically recompiled the same Thompson-NFA-then-determinize pipeline inside the hot per-word
//! loop instead:
//! - `crate::rewrite`'s `lhs_fst`/`compile_env`/`compile_env_analysis`/`compile_lane_fst`, called
//!   once per phonological-rule-invocation (i.e. once per subrule per `synthesize`/`analyze` call —
//!   see `rewrite::synthesize_with_mpr`/`analyze`'s per-`Kind` compile calls before this cache);
//! - `crate::morph`'s `compile_parts`/`build_analysis_lhs`, called once per allomorph (or
//!   compounding subrule) per morphological-rule application;
//! - `crate::validity`'s allomorph-environment `compile_env` calls, once per environment per morph
//!   per word-validity check.
//!
//! `RuleCache::build` walks `Grammar` once (mirroring the C# constructor's compile pass) and stores
//! every one of those FSTs, indexed by the same identity the grammar already assigns them
//! (`PRuleId` + subrule position, `AllomorphId`, `MRuleId` + subrule position) — no pointer-identity
//! hashing, no mutex. The cache is built once (at `pg-parse::Morpher` construction) and is
//! thereafter read-only, so `pangloss batch --threads=N` shares one `&RuleCache` across every worker
//! with zero contention and no thread-count sensitivity.
//!

pub use crate::rewrite::deletion::{unsound_rules, DeletionTailReport, TailOff};
mod analysis_gates;

pub use analysis_gates::CacheSwitches;

use std::hash::{Hash, Hasher};
use std::sync::Arc;

use crate::rewrite::deletion::{DeletionPlan, StarSets};
use pg_fst::Fst;
use pg_grammar_model::model::{
    AllomorphId, AllomorphOwner, AnchorSide, CompoundingRuleDef, Grammar, MRuleId,
    MetathesisRuleDef, MorphRuleDef, MorphemeId, PRuleId, Pattern, PatternNode, PhonRuleDef,
    TableId,
};
use rustc_hash::FxHashMap;

use crate::metathesis::{self, MetaCache};
use crate::morph;
use crate::morph::analysis_affix::AnalysisLhs;
use crate::morph::analysis_compound::CompoundCache;
use crate::morph::edge_index::EdgeIndex;
use crate::morph::rule_reachability::RuleReachability;

use crate::partial_lookahead::PartialRuleLookAhead;
use crate::required_slots::RequiredSlotTables;
use crate::rewrite;
use crate::rewrite::env::EnvFst;
use crate::rewrite::prule_cache::PruleCache;
use crate::stratum::SlotTrie;

// Owning-table resolution: table zero is never an implicit default, mirroring `pg_foma::replace::owning_table`'s precedent on the compiled-net side.

/// Resolve the table that owns a grammar-resident phonological rule (`g.prules[pid.0]`), by finding
/// which stratum's own `prules` cascade contains it -- mirrors `pg_foma::replace::
/// owning_table_id_for_prule_position`'s identical contract on the compiled-net side. `None` (never
/// a guess) when no stratum's own `prules` list contains `pid`: a real, reachable shape under the
/// XML loader's "unknown/unwired ids are silently skipped" convention (`pg_grammar::load`), not
/// merely a defensive case -- confirmed empirically (see this crate's own sweep notes).
pub(crate) fn owning_table_for_prule(g: &Grammar, pid: PRuleId) -> Option<TableId> {
    g.strata
        .iter()
        .find(|s| s.prules.contains(&pid))
        .map(|s| s.table)
}

/// `owning_table_for_prule`'s sibling for a caller that holds a `MetathesisRuleDef` value but not
/// its `PRuleId` (a standalone, non-`_cached` call site -- `metathesis::analyze_traced`,
/// this crate's own "recompiles every call, also exercised by non-grammar-resident test fixtures"
/// convention, `crate::cache`'s own module doc). Finds the rule's own position in `g.prules` by
/// `xml_id`, then resolves as above. `None` both when the rule isn't grammar-resident at all (never
/// registered into any `Grammar`'s `prules` -- a hand-built fixture, this crate's well-established
/// "standalone rule" pattern) and when it is resident but orphaned (same caveat as
/// `owning_table_for_prule`); callers fall back to `TableId(0)` only in that non-resident case,
/// matching every other standalone entry point in this crate (see call sites' own doc).
pub(crate) fn owning_table_for_metathesis_rule(
    g: &Grammar,
    rule: &MetathesisRuleDef,
) -> Option<TableId> {
    let idx = g
        .prules
        .iter()
        .position(|pr| matches!(pr, PhonRuleDef::Metathesis(r) if r.xml_id == rule.xml_id))?;
    owning_table_for_prule(g, PRuleId(idx as u32))
}

/// Resolve the table a stratum-resident `MorphemeId` belongs to (`morpheme -> its stratum -> that
/// stratum's table`) -- the common tail `owning_table_for_allomorph`'s two `AllomorphOwner` arms
/// both reduce to, factored out so `pg_rules::morph`'s own per-rule (not per-allomorph) call sites
/// can resolve the SAME way directly from an `AffixProcessRuleDef`'s/`RealizationalRuleDef`'s own
/// `morpheme` field, without needing to first reconstruct an `AllomorphId`/`AllomorphOwner` they
/// don't have in hand (`morph::synth_affix`/`ana_affix`/`synth_realizational`/`ana_realizational`
/// and their `_cached` siblings all receive the rule def directly, never an `AllomorphOwner`).
/// `.get()`-based, never a raw index -- see `owning_table_for_allomorph`'s doc for why (hand-built
/// test `Grammar`s with a bare opaque `morpheme` tag and no backing `g.morphemes` entry).
pub(crate) fn owning_table_for_morpheme(g: &Grammar, morpheme: MorphemeId) -> Option<TableId> {
    let stratum = g.morphemes.get(morpheme.0 as usize)?.stratum;
    g.strata.get(stratum.0 as usize).map(|s| s.table)
}

/// Resolve the table that owns an allomorph (root or affix): a `LexEntryDef`'s/
/// `AffixProcessRuleDef`'s/`RealizationalRuleDef`'s own `MorphemeId` names a stratum-resident
/// morpheme for every grammar `pg_grammar::load` produces (that loader's stratum-index-minting
/// discipline never lets this dangle -- confirmed by direct investigation, not merely assumed;
/// mirrors `morph::seed_from_entry`'s identical `entry.morpheme -> stratum -> table` derivation for
/// a root entry). `AllomorphOwner::Affix` never legitimately names a `Compounding` rule (compounding
/// rules mint no `AllomorphId` at all -- `MorphRuleDef::affix_allomorphs`'s own doc), so that arm is
/// `unreachable!()`, a real invariant rather than a test-fixture concern.
pub(crate) fn owning_table_for_allomorph(g: &Grammar, owner: AllomorphOwner) -> Option<TableId> {
    let morpheme = match owner {
        AllomorphOwner::Root(le, _) => g.entries.get(le.0 as usize)?.morpheme,
        AllomorphOwner::Affix(mr, _) => match g.mrules.get(mr.0 as usize)? {
            MorphRuleDef::AffixProcess(def) => def.morpheme,
            MorphRuleDef::Realizational(def) => def.morpheme,
            MorphRuleDef::Compounding(_) => unreachable!(
                "AllomorphOwner::Affix never names a Compounding rule (mints no AllomorphId)"
            ),
        },
    };
    owning_table_for_morpheme(g, morpheme)
}

/// `owning_table_for_prule`'s sibling over `g.strata[..].mrules` instead of `.prules` --
/// `owning_table_for_allomorph` cannot resolve a `MorphRuleDef::Compounding` rule at all (it
/// mints no `AllomorphOwner`, unlike `AffixProcess`/`Realizational`, both of which carry their own
/// `MorphemeId` and so resolve via `owning_table_for_morpheme` instead of needing this). Not a
/// fourth independent resolution strategy: it is `owning_table_for_prule`'s own "which stratum's
/// own cascade contains this id" algorithm, applied to the one `Grammar` list (`mrules`) that
/// algorithm doesn't already cover. `None` under the identical two conditions
/// `owning_table_for_prule`'s doc names (an orphaned-but-resident rule, or a non-loader test
/// fixture with no strata wiring at all).
pub(crate) fn owning_table_for_mrule(g: &Grammar, mrid: MRuleId) -> Option<TableId> {
    g.strata
        .iter()
        .find(|s| s.mrules.contains(&mrid))
        .map(|s| s.table)
}

/// `owning_table_for_mrule`'s sibling for a caller that holds a `CompoundingRuleDef` value but
/// not its `MRuleId` -- `morph::synth_compound`/`ana_compound`, the standalone (uncached,
/// non-grammar-resident-fixture-friendly) entry points reached via `morph::synthesize`/`analyze`
/// with no `MRuleId` in scope at all, exactly mirroring `owning_table_for_metathesis_rule`'s own
/// "resolve by `xml_id`, then delegate" shape for the identical reason (`metathesis::analyze_traced`
/// has the same no-id-in-scope shape one crate module over). `None` both when `rule`
/// isn't grammar-resident (a hand-built fixture) and when it is resident but orphaned; callers fall
/// back to `TableId(0)` only in that non-resident case, matching every other standalone entry point
/// in this crate.
pub(crate) fn owning_table_for_compounding_rule(
    g: &Grammar,
    rule: &CompoundingRuleDef,
) -> Option<TableId> {
    let idx = g
        .mrules
        .iter()
        .position(|mr| matches!(mr, MorphRuleDef::Compounding(def) if def.xml_id == rule.xml_id))?;
    owning_table_for_mrule(g, MRuleId(idx as u32))
}

/// Per-`AllomorphId` precompiled matchers, shared by root and affix allomorphs (both draw from the
/// same global registry, `Grammar::allomorph_owners`). `envs` backs `crate::validity`'s
/// per-environment gate (populated for both owner kinds); `synth_lhs`/`ana_lhs` are
/// `AffixAllomorphDef`-only (a root allomorph has no `MorphologicalInput`/RHS to compile, so both
/// stay `None` for a `AllomorphOwner::Root` entry). Boxing the optional matchers keeps those
/// numerous empty root slots small; populated matchers retain the same owned values.
pub(crate) type EnvPair = (Option<Arc<EnvFst>>, Option<Arc<EnvFst>>);

pub(crate) struct AllomorphCache {
    pub(crate) envs: Vec<EnvPair>,
    pub(crate) synth_lhs: Option<Box<(Fst, Vec<String>)>>,
    pub(crate) ana_lhs: Option<Box<(Fst, AnalysisLhs)>>,
}

/// One `RuleCache::prules` slot: which kind of compiled cache depends on the corresponding
/// `g.prules[pid.0]`'s own `PhonRuleDef` variant — always the matching one, by construction
/// (`RuleCache::build` maps `g.prules` 1:1, in order).
///
/// `clippy::large_enum_variant` is unsatisfiable here in both directions: `Metathesis` is boxed
/// (below), which already shrank this enum from ~440 to 232 bytes per `Vec` slot, and the lint is
/// now the remaining difference between a 232-byte `Rewrite` and an 8-byte boxed `Metathesis`.
/// Boxing `Rewrite` too would silence it only by adding a pointer chase to the hot confirm path
/// (`prule_rewrite` runs per rule per word, and most real-grammar rules are rewrites), a worse
/// trade than a lint warning. Revisit only if this enum grows materially.
#[allow(clippy::large_enum_variant)]
pub(crate) enum PruleCacheEntry {
    Rewrite(PruleCache),
    /// Boxed so a mostly-`Rewrite` `Vec` doesn't pay `MetaCache`'s size on every slot; metathesis rules are rare.
    Metathesis(Box<MetaCache>),
}

/// The whole-grammar compile-once cache. Build once, at `Morpher` construction;
/// share read-only across every `pangloss batch --threads=N` worker.
pub struct RuleCache {
    /// Indexed by `PRuleId.0` (one slot per `g.prules` entry, in order).
    prules: Vec<PruleCacheEntry>,
    /// Which deletions are undone only where the segment can have stood.
    deletion: DeletionPlan,
    /// Indexed by `AllomorphId.0` (root and affix allomorphs share this global id space).
    allomorphs: Vec<AllomorphCache>,
    /// Indexed by `MRuleId.0`; `Some` only for a `MorphRuleDef::Compounding` entry (an `AffixProcess` entry's matchers live in `allomorphs` instead).
    compounds: Vec<Option<CompoundCache>>,
    /// Indexed by `StratumId.0`; each stratum's reversed template slot trie.
    slot_tries: Vec<SlotTrie>,
    /// Whole-grammar summary built once right after `allomorphs` are compiled.
    facts: crate::grammar_facts::GrammarFacts,
    /// Sound static minimum-surface-length lower-bound model.
    min_surface_len: crate::min_surface_len::MinSurfaceLen,
    /// The pruning tables and their switches.
    gates: analysis_gates::AnalysisGates,
}

impl RuleCache {
    /// What the deletion-tail filter does for this grammar.
    pub fn deletion_tail_report(&self) -> &DeletionTailReport {
        self.deletion.report()
    }

    /// Whether a parse that uses the deletion filter (`tails`) holds one star per gap.
    pub(crate) fn star_sets(&self, tails: bool) -> StarSets {
        self.deletion.star_sets(tails)
    }

    /// Whether roots from outside the grammar, which hold the segments `held`, leave every deletion's tail test true.
    pub fn deletion_tails_admit(&self, held: &pg_shape::CdBits) -> bool {
        self.deletion.admits(&self.prules, held)
    }

    /// Compile every matcher this grammar's rules/allomorphs/environments need, exactly once —
    /// the Rust analog of C#'s `Morpher`/`XmlLanguageLoader` compile pass. See the module doc for
    /// the full per-site rationale.
    pub fn build(g: &Grammar) -> RuleCache {
        let tables = OwningTables::build(g);
        let mut env_cache: FxHashMap<EnvPatternKey<'_>, Option<Arc<EnvFst>>> = FxHashMap::default();
        let allomorphs = g
            .allomorph_owners
            .iter()
            .map(|owner| build_allomorph_cache(g, &tables, owner, &mut env_cache))
            .collect::<Vec<_>>();
        drop(env_cache);
        let facts = crate::grammar_facts::GrammarFacts::build(g, &allomorphs);
        let (prules, deletion) = DeletionPlan::build(g, &facts, |star_facts| {
            g.prules
                .iter()
                .enumerate()
                .map(|(idx, rule)| {
                    let pid = PRuleId(idx as u32);
                    // `None` means either an orphaned prule (provably dead code, never walked by `crate::stratum`) or a no-strata test fixture, where `TableId(0)` is the correct, not-a-guess answer.
                    let table = tables.prule(pid).unwrap_or(TableId(0));
                    match rule {
                        PhonRuleDef::Rewrite(r) => PruleCacheEntry::Rewrite(
                            rewrite::prule_cache::build_prule_cache(g, table, r, star_facts),
                        ),
                        PhonRuleDef::Metathesis(r) => PruleCacheEntry::Metathesis(Box::new(
                            metathesis::build_meta_cache(g, table, r),
                        )),
                    }
                })
                .collect()
        });
        let compounds = g
            .mrules
            .iter()
            .enumerate()
            .map(|(idx, mr)| match mr {
                MorphRuleDef::Compounding(def) => {
                    // Compounding mints no `AllomorphOwner` for `owning_table_for_allomorph` to resolve through.
                    let table = tables.mrule(MRuleId(idx as u32)).unwrap_or(TableId(0));
                    Some(morph::analysis_compound::build_compound_cache(
                        g, table, def, &facts,
                    ))
                }
                MorphRuleDef::AffixProcess(_) | MorphRuleDef::Realizational(_) => None,
            })
            .collect();
        let mpr_dead_pairs = crate::pair_gate::MprDeadPairs::build_with_mpr(g, facts.mpr());
        let immutable_syn = crate::immutable_syn::ImmutableSyn::build_from_facts(g, &facts);
        let slot_tries = g
            .strata
            .iter()
            .map(|s| SlotTrie::build(g, &s.templates))
            .collect();
        let partial_lookahead = PartialRuleLookAhead::build(g);
        let gates = analysis_gates::AnalysisGates {
            switches: CacheSwitches::production(),
            edge_index: EdgeIndex::default(),
            mpr_dead_pairs,
            immutable_syn,
            rule_reachability: RuleReachability::default(),
            required_slots: RequiredSlotTables::default(),
            partial_lookahead,
        };
        let min_surface_len = crate::min_surface_len::MinSurfaceLen::build(g);
        let mut cache = RuleCache {
            prules,
            deletion,
            allomorphs,
            compounds,
            slot_tries,
            facts,
            min_surface_len,
            gates,
        };
        cache.gates.required_slots = RequiredSlotTables::build(g, Some(&cache));
        cache.gates.edge_index = EdgeIndex::build(g, &cache);
        cache.gates.rule_reachability = RuleReachability::build(g, &cache.allomorphs, &tables);
        cache
    }

    /// Whole-grammar static minimum-surface-length lower-bound model.
    pub fn min_surface_len(&self) -> &crate::min_surface_len::MinSurfaceLen {
        &self.min_surface_len
    }

    /// Heap bytes retained by the analysis edge index.
    pub fn edge_index_allocated_bytes(&self) -> usize {
        self.gates.edge_index.allocated_bytes()
    }

    pub(crate) fn edge_candidates(
        &self,
        g: &Grammar,
        table: TableId,
        shape: &pg_shape::Shape,
    ) -> Option<crate::morph::edge_index::EdgeCandidates<'_>> {
        self.gates.edge_candidates(g, table, shape)
    }

    /// Replaces every switch; only the rewrite site filter's counted work can change what a word near the work cap does.
    pub fn with_switches(mut self, switches: CacheSwitches) -> Self {
        self.gates.switches = switches;
        self
    }

    /// The switches this cache applies.
    pub fn switches(&self) -> CacheSwitches {
        self.gates.switches
    }

    pub(crate) fn template_tables(&self) -> &RequiredSlotTables {
        &self.gates.required_slots
    }

    pub(crate) fn slot_trie(&self, stratum: pg_grammar_model::model::StratumId) -> &SlotTrie {
        &self.slot_tries[stratum.0 as usize]
    }

    /// Shape-based look-ahead for owed synthesis-partial rules.
    pub fn partial_lookahead(&self) -> &PartialRuleLookAhead {
        &self.gates.partial_lookahead
    }

    /// The kinds of root that compounding rule `mrid` asks its lexicon about for an affixed non-head in `stratum`; `None` for a rule that takes only bare roots.
    pub fn affixed_non_head_roots<'a>(
        &'a self,
        g: &'a Grammar,
        mrid: MRuleId,
        stratum: pg_grammar_model::model::StratumId,
    ) -> Option<crate::morph::affixed_non_head::RootKinds<'a>> {
        crate::morph::affixed_non_head::root_kinds(g, self, mrid, stratum)
    }

    pub(crate) fn dead_rules(
        &self,
        g: &Grammar,
        stratum: pg_grammar_model::model::StratumId,
        shape: &pg_shape::Shape,
        allow_syn_mpr: bool,
    ) -> crate::morph::rule_reachability::DeadRules {
        self.gates.dead_rules(g, stratum, shape, allow_syn_mpr)
    }

    /// Whole-grammar rule summary computed once alongside the compiled allomorph matchers.
    pub fn facts(&self) -> &crate::grammar_facts::GrammarFacts {
        &self.facts
    }

    /// Precomputed immutable projections of affix allomorph `required_syn_fs` constraints.
    pub fn immutable_syn(&self) -> &crate::immutable_syn::ImmutableSyn {
        &self.gates.immutable_syn
    }

    pub(crate) fn rule_immutable_allo_syn(&self, mrid: MRuleId) -> &pg_featstruct::FeatureStruct {
        self.gates.rule_immutable_allo_syn(mrid)
    }

    pub(crate) fn rule_requires_right_seg(&self, mrid: MRuleId) -> bool {
        self.gates.switches.allo_req_syn_prune && self.facts.rule_requires_right_seg(mrid)
    }

    /// Returns the `Exclude + Anywhere` index for analysis on `stratum`, or `None` when a family below can wipe affixes via blocking.
    pub(crate) fn exclude_anywhere_for(
        &self,
        stratum: pg_grammar_model::model::StratumId,
    ) -> Option<&crate::exclude_anywhere::ExcludeAnywhereIndex> {
        (!self.facts.family_below(stratum))
            .then(|| self.facts.exclude_anywhere())
            .flatten()
    }

    pub(crate) fn exclude_anywhere_rule_exclusion(
        &self,
        g: &Grammar,
        stratum: pg_grammar_model::model::StratumId,
        trail: &crate::trail::Trail,
        rule: &pg_grammar_model::model::AffixProcessRuleDef,
    ) -> Option<Option<AllomorphId>> {
        self.exclude_anywhere_for(stratum)
            .and_then(|ex| ex.rule_exclusion(g, trail, rule))
    }

    /// The dead adjacent affix pairs, or `None` when the gate is off or no pair is dead.
    pub(crate) fn mpr_dead_pairs(&self) -> Option<&crate::pair_gate::MprDeadPairs> {
        self.gates.mpr_dead_pairs()
    }

    pub(crate) fn prule_rewrite(&self, pid: PRuleId) -> &PruleCache {
        match &self.prules[pid.0 as usize] {
            PruleCacheEntry::Rewrite(c) => c,
            PruleCacheEntry::Metathesis(_) => {
                unreachable!("pid must identify a PhonRuleDef::Rewrite entry")
            }
        }
    }

    pub(crate) fn prule_metathesis(&self, pid: PRuleId) -> &MetaCache {
        match &self.prules[pid.0 as usize] {
            PruleCacheEntry::Metathesis(c) => c,
            PruleCacheEntry::Rewrite(_) => {
                unreachable!("pid must identify a PhonRuleDef::Metathesis entry")
            }
        }
    }

    pub(crate) fn allomorph(&self, id: AllomorphId) -> &AllomorphCache {
        &self.allomorphs[id.0 as usize]
    }

    #[cfg(test)]
    pub(crate) fn allomorphs(&self) -> &[AllomorphCache] {
        &self.allomorphs
    }

    pub(crate) fn compound(&self, mrid: MRuleId) -> &CompoundCache {
        self.compounds[mrid.0 as usize]
            .as_ref()
            .expect("mrid must identify a MorphRuleDef::Compounding entry")
    }
}

pub(crate) struct OwningTables {
    prules: Vec<Option<TableId>>,
    mrules: Vec<Option<TableId>>,
}

impl OwningTables {
    pub(crate) fn build(g: &Grammar) -> Self {
        let mut prules = vec![None; g.prules.len()];
        let mut mrules = vec![None; g.mrules.len()];
        // One forward pass keeps first-stratum-wins semantics matching `owning_table_for_*`.
        for s in &g.strata {
            for &pid in &s.prules {
                if let Some(slot) = prules.get_mut(pid.0 as usize) {
                    if slot.is_none() {
                        *slot = Some(s.table);
                    }
                }
            }
            for &mrid in &s.mrules {
                if let Some(slot) = mrules.get_mut(mrid.0 as usize) {
                    if slot.is_none() {
                        *slot = Some(s.table);
                    }
                }
            }
        }
        Self { prules, mrules }
    }

    fn prule(&self, pid: PRuleId) -> Option<TableId> {
        self.prules.get(pid.0 as usize).copied().flatten()
    }

    pub(crate) fn mrule(&self, mrid: MRuleId) -> Option<TableId> {
        self.mrules.get(mrid.0 as usize).copied().flatten()
    }

    fn allomorph(&self, g: &Grammar, owner: AllomorphOwner) -> Option<TableId> {
        owning_table_for_allomorph(g, owner)
    }
}

#[derive(Debug, PartialEq, Eq)]
struct EnvPatternKey<'a>(TableId, &'a Pattern);

impl Hash for EnvPatternKey<'_> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.0 .0.hash(state);
        self.1.nodes.len().hash(state);
        for node in &self.1.nodes {
            hash_pattern_node(node, state);
        }
    }
}

fn hash_pattern_node<H: Hasher>(node: &PatternNode, state: &mut H) {
    match node {
        PatternNode::Context(ctx) => {
            0u8.hash(state);
            ctx.nat_class.0.hash(state);
            ctx.vars.len().hash(state);
            for v in &ctx.vars {
                v.feature.0.hash(state);
                v.var.0.hash(state);
                v.plus.hash(state);
            }
        }
        PatternNode::CharDef(cd) => {
            1u8.hash(state);
            cd.0.hash(state);
        }
        PatternNode::Quantifier { min, max, children } => {
            2u8.hash(state);
            min.hash(state);
            max.hash(state);
            children.len().hash(state);
            for child in children {
                hash_pattern_node(child, state);
            }
        }
        PatternNode::Segments { table, shape } => {
            3u8.hash(state);
            table.0.hash(state);
            shape.text.hash(state);
            shape.shape.hash(state);
        }
        PatternNode::Anchor(side) => {
            4u8.hash(state);
            match side {
                AnchorSide::Left => 0u8.hash(state),
                AnchorSide::Right => 1u8.hash(state),
            }
        }
    }
}

fn build_allomorph_cache<'a>(
    g: &'a Grammar,
    tables: &OwningTables,
    owner: &AllomorphOwner,
    env_cache: &mut FxHashMap<EnvPatternKey<'a>, Option<Arc<EnvFst>>>,
) -> AllomorphCache {
    // An allomorph's environments are compiled against its own owning stratum's table, never an implicit table-zero default.
    let table = tables.allomorph(g, *owner).unwrap_or(TableId(0));
    match *owner {
        AllomorphOwner::Root(le, idx) => {
            let def = &g.entries[le.0 as usize].allomorphs[idx as usize];
            AllomorphCache {
                envs: build_env_cache(g, table, &def.environments, env_cache),
                synth_lhs: None,
                ana_lhs: None,
            }
        }
        // `MorphRuleDef::affix_allomorphs` centralizes the AffixProcess/Realizational-both-own-AffixAllomorphDef fact, so this site doesn't need its own three-way match.
        AllomorphOwner::Affix(mr, idx) => {
            let allos = g.mrules[mr.0 as usize]
                .affix_allomorphs()
                .expect("compounding rules mint no AllomorphId (no per-allomorph registry entry)");
            let def = &allos[idx as usize];
            let lhs = morph::analysis_affix::build_allomorph_lhs_cache(g, table, def);
            AllomorphCache {
                envs: build_env_cache(g, table, &def.environments, env_cache),
                synth_lhs: lhs.synth_lhs.map(Box::new),
                ana_lhs: lhs.ana_lhs.map(Box::new),
            }
        }
    }
}

fn compile_env_side<'a>(
    g: &Grammar,
    table: TableId,
    pattern: Option<&'a Pattern>,
    env_cache: &mut FxHashMap<EnvPatternKey<'a>, Option<Arc<EnvFst>>>,
) -> Option<Arc<EnvFst>> {
    let pat = pattern.filter(|p| !p.nodes.is_empty())?;
    let key = EnvPatternKey(table, pat);
    if let Some(cached) = env_cache.get(&key) {
        return cached.clone();
    }
    let compiled = rewrite::env::compile_env_allomorph(g, table, Some(pat)).map(Arc::new);
    env_cache.insert(key, compiled.clone());
    compiled
}

fn build_env_cache<'a>(
    g: &Grammar,
    table: TableId,
    envs: &'a [pg_grammar_model::model::EnvironmentDef],
    env_cache: &mut FxHashMap<EnvPatternKey<'a>, Option<Arc<EnvFst>>>,
) -> Vec<EnvPair> {
    envs.iter()
        .map(|env| {
            (
                compile_env_side(g, table, env.left.as_ref(), env_cache),
                compile_env_side(g, table, env.right.as_ref(), env_cache),
            )
        })
        .collect()
}

// Regression gate: a phonological rule on a non-zero-table stratum must resolve natural classes against its own table, never table 0.

#[cfg(test)]
mod owning_table_tests;
