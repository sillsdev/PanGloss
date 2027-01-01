//! The bounded pass that lets a compound rule's non-head carry affixes: the engine of the per-rule options
//! `inflectBeforeCompounding` (FieldWorks LT-22721) and `deriveBeforeCompounding` (sillsdev/machine#676), PanGloss #905,
//! docs/divergences/143.
//!
//! hc.dll keeps a compounding split only when its non-head is a bare root. For a rule that sets an option, a split whose
//! non-head is no bare root gets ONE pass here: at most `MAX_AFFIXES` affix applications, unapplied by the rules the options
//! allow, then the same root lookup. The pass names candidates only. Each one still goes through forward synthesis: before
//! the compound applies, `crate::stratum::guided_synth` replays the non-head's own trail, so the rules' patterns, MPR, stem
//! names and environments confirm it as they confirm any affix.
//!
//! Allowed: derivational rules when `deriveBeforeCompounding` is set; the rules of the stratum's non-final templates when
//! `inflectBeforeCompounding` is set, from one template, in slot order, with every required slot filled. Not allowed: a rule of
//! a final template alone, a compounding rule inside the non-head, a third application. A rule of neither option's kind never
//! enters. When a third application would still have found a root, the word reports itself capped.
//!
//! A rule with both options off never reaches this module (`rule_takes_affixed_non_head`); `entries()` counts the calls so a
//! test can prove it.

use std::cell::Cell;
use std::rc::Rc;

use pg_grammar_model::model::{
    AllomorphId, CompoundingRuleDef, Grammar, LexEntryDef, MRuleId, MorphRuleDef, MorphemeId,
    RootAllomorphDef, StratumId, TemplateId,
};
use pg_shape::Shape;
use rustc_hash::FxHashSet as HashSet;

use super::affixed_filter::{
    stem_takes_root, stem_takes_root_need, step_mpr_back, AffixTable, Chains, IndexSet, MprNeed,
    BARE,
};
pub use super::affixed_memo::NonHeadSpec;
use super::affixed_memo::{AffixedMemo, Members};
use super::analysis_non_head::lexicon_non_head_word;
use super::transfer::segs_of;
use super::{analyze_cached_non_head, analyze_stats};
use crate::cache::RuleCache;
use crate::grammar_facts::GrammarFacts;
use crate::stratum::synthesis_slots::member_can_finish;
use crate::stratum::{RootEnds, RuleRef, SelectedLookup};
use crate::word::key::WordKey;
use crate::word::{MorphRecord, ResolvedRoot, RuntimeRoot, Word};

/// The fixed bound on affix applications on one non-head. It has no knob.
pub const MAX_AFFIXES: usize = 2;

thread_local! {
    static ENTRIES: Cell<u64> = const { Cell::new(0) };
}

/// How many times this thread entered the pass; a test reads it before and after a parse to prove an off rule never enters.
pub fn entries() -> u64 {
    ENTRIES.with(Cell::get)
}

/// Whether `rule` asks for the bounded pass. Everything that enters this module is behind this one test.
pub(crate) fn rule_takes_affixed_non_head(rule: &CompoundingRuleDef) -> bool {
    rule.inflect_before_compounding || rule.derive_before_compounding
}

/// The rule cache, compounding rule id, and optional per-parse affixed memo.
#[derive(Clone, Copy)]
pub(crate) struct Ctx<'a> {
    pub(crate) cache: &'a RuleCache,
    pub(crate) mrid: MRuleId,
    pub(crate) memo: Option<&'a AffixedMemo>,
}

/// The rules `rule`'s options let a non-head of one stratum take: the derivational rules, and the slot rules of its non-final templates.
pub(crate) struct Allowed {
    derivational: Vec<MRuleId>,
    inflectional: Vec<MRuleId>,
    /// The rules compiled for the lexicon filter; `None` for a list made on the spot, which has no rule cache either.
    lexicon: Option<LexiconPlan>,
    /// The most applications a chain that is ever read can hold, counting the one past `MAX_AFFIXES` that only tells whether the bound cut something: without derivational rules, one per slot of one template.
    longest: usize,
}

/// The allowed rules as the lexicon filter reads them: their shapes, and the features each chain of them leaves the stem.
struct LexiconPlan {
    affixes: AffixTable,
    chains: Chains,
}

impl Allowed {
    /// The allowed rules in the order the pass tries them; the filter names a rule by its place here.
    fn rules(&self) -> impl Iterator<Item = &MRuleId> {
        self.derivational.iter().chain(&self.inflectional)
    }
}

/// One `Allowed` per stratum, worked out once when the rule cache is built; `None` for a rule that sets neither option.
pub(crate) fn build_plans(
    g: &Grammar,
    facts: &GrammarFacts,
    rule: &CompoundingRuleDef,
) -> Option<Vec<Allowed>> {
    rule_takes_affixed_non_head(rule).then(|| {
        (0..g.strata.len())
            .map(|i| {
                let stratum = StratumId(i as u8);
                let mut plan = allowed(g, rule, stratum);
                let rules: Vec<MRuleId> = plan.rules().copied().collect();
                plan.lexicon = Some(LexiconPlan {
                    affixes: AffixTable::build(g, facts, stratum, rules.iter()),
                    chains: Chains::build(
                        g,
                        facts.family_below(stratum),
                        stratum,
                        rule,
                        &rules,
                        plan.longest,
                    ),
                });
                plan
            })
            .collect()
    })
}

/// The affix rules a compounding rule's options allow on a non-head in `stratum`, in the order
/// the bounded pass tries them (derivational rules, then deduplicated slot rules of non-final
/// templates).
pub fn allowed_rule_ids(
    g: &Grammar,
    rule: &CompoundingRuleDef,
    stratum: StratumId,
) -> Vec<MRuleId> {
    allowed(g, rule, stratum).rules().copied().collect()
}

/// Backward syntactic-feature closure for a flagged compounding rule's non-head candidates over
/// `0..=MAX_AFFIXES` allowed affix unapplications, reusing `Chains`.
///
/// Returns `None` when the rule sets neither option or when the closure hits `Chains`'s state cap,
/// in which case callers must admit all entries in strata `0..=stratum`.
pub fn non_head_syn_closure(
    g: &Grammar,
    rule: &CompoundingRuleDef,
    stratum: StratumId,
) -> Option<Vec<pg_featstruct::FeatureStruct>> {
    if !rule_takes_affixed_non_head(rule) {
        return None;
    }
    let rules = allowed_rule_ids(g, rule, stratum);
    let family_below = (0..=stratum.0 as usize).any(|i| {
        g.strata[i]
            .entries
            .iter()
            .any(|e| g.entries[e.0 as usize].family.is_some())
    });
    let chains = Chains::build(g, family_below, stratum, rule, &rules, MAX_AFFIXES);
    if chains.is_coarse() {
        return None;
    }
    let mask = chains.within(0, MAX_AFFIXES);
    Some(chains.syn_states_in(mask))
}

fn allowed(g: &Grammar, rule: &CompoundingRuleDef, stratum: StratumId) -> Allowed {
    let sd = &g.strata[stratum.0 as usize];
    let affix = |id: &MRuleId| matches!(g.mrules[id.0 as usize], MorphRuleDef::AffixProcess(_));
    let mut derivational = Vec::new();
    if rule.derive_before_compounding {
        derivational.extend(sd.mrules.iter().filter(|id| affix(id)).copied());
    }
    let mut inflectional = Vec::new();
    if rule.inflect_before_compounding {
        for &tid in &sd.templates {
            let template = &g.templates[tid.0 as usize];
            if template.is_final {
                continue;
            }
            for slot in &template.slots {
                for id in slot.rules.iter().filter(|id| affix(id)) {
                    if !inflectional.contains(id) && !derivational.contains(id) {
                        inflectional.push(*id);
                    }
                }
            }
        }
    }
    let slots = sd
        .templates
        .iter()
        .map(|tid| &g.templates[tid.0 as usize])
        .filter(|template| !template.is_final)
        .map(|template| template.slots.len())
        .max();
    let longest = if derivational.is_empty() {
        slots.unwrap_or(0).min(MAX_AFFIXES + 1)
    } else {
        MAX_AFFIXES + 1
    };
    Allowed {
        derivational,
        inflectional,
        lexicon: None,
        longest,
    }
}

/// The non-final templates of `stratum` that take `synthesis_order` (the inflectional rules of one reading, innermost first): every rule sits in a slot of the template, the slots rise in the order synthesis applies them, and no required slot is left empty. Empty when no template does; every rule fits "no template" when there are none.
pub(crate) fn fitting_templates(
    g: &Grammar,
    stratum: StratumId,
    synthesis_order: &[MRuleId],
) -> Vec<TemplateId> {
    templates_taking(g, stratum, synthesis_order, true)
}

/// `fitting_templates`, or with `complete` off the templates that take the rules in slot order whatever required slot is still empty: a chain none takes so is taken by none however many rules are added below it.
fn templates_taking(
    g: &Grammar,
    stratum: StratumId,
    synthesis_order: &[MRuleId],
    complete: bool,
) -> Vec<TemplateId> {
    g.strata[stratum.0 as usize]
        .templates
        .iter()
        .copied()
        .filter(|&tid| {
            let template = &g.templates[tid.0 as usize];
            if template.is_final {
                return false;
            }
            let options: Vec<Vec<usize>> = synthesis_order
                .iter()
                .map(|&id| {
                    template
                        .slots
                        .iter()
                        .enumerate()
                        .filter(|(_, slot)| slot.rules.contains(&id))
                        .map(|(i, _)| i)
                        .collect()
                })
                .collect();
            if options.iter().any(Vec::is_empty) {
                return false;
            }
            // A required slot nothing fills would leave the template unsatisfied in synthesis, so the filled slots must cover them.
            let covers = |chosen: &[usize]| {
                template
                    .slots
                    .iter()
                    .enumerate()
                    .all(|(i, slot)| !complete || slot.optional || chosen.contains(&i))
            };
            fn any_cover(
                options: &[Vec<usize>],
                at: usize,
                floor: Option<usize>,
                chosen: &mut Vec<usize>,
                covers: &dyn Fn(&[usize]) -> bool,
            ) -> bool {
                let Some(slots) = options.get(at) else {
                    return covers(chosen);
                };
                for &slot in slots {
                    if floor.is_some_and(|f| slot <= f) {
                        continue;
                    }
                    chosen.push(slot);
                    if any_cover(options, at + 1, Some(slot), chosen, covers) {
                        return true;
                    }
                    chosen.pop();
                }
                false
            }
            any_cover(&options, 0, None, &mut Vec::new(), &covers)
        })
        .collect()
}

/// Whether the inflectional rules `w` unapplied sit in one non-final template in slot order with its required slots filled.
fn template_order_holds(
    g: &Grammar,
    stratum: StratumId,
    allowed: &Allowed,
    filter: SelectedLookup,
    w: &Word,
) -> bool {
    let synthesis_order = inflectional_order(allowed, w);
    synthesis_order.is_empty()
        || fitting_templates(g, stratum, &synthesis_order)
            .into_iter()
            .any(|tid| filter.admits_rule(RuleRef::Template(tid)))
}

/// Whether the parse's rule selector admits each of `plan`'s rules, by its place there; a slot rule also needs an admitted non-final template that holds it.
fn selected(g: &Grammar, stratum: StratumId, plan: &Allowed, filter: SelectedLookup) -> Vec<bool> {
    let in_admitted_template = |id: &MRuleId| {
        g.strata[stratum.0 as usize].templates.iter().any(|&tid| {
            let template = &g.templates[tid.0 as usize];
            !template.is_final
                && filter.admits_rule(RuleRef::Template(tid))
                && template.slots.iter().any(|slot| slot.rules.contains(id))
        })
    };
    plan.rules()
        .enumerate()
        .map(|(at, id)| {
            filter.admits_rule(RuleRef::MRule(*id))
                && (at < plan.derivational.len() || in_admitted_template(id))
        })
        .collect()
}

/// The inflectional rules `w` unapplied, in the order synthesis applies them.
fn inflectional_order(allowed: &Allowed, w: &Word) -> Vec<MRuleId> {
    let inflectional: Vec<MRuleId> = w
        .trail
        .rules()
        .into_iter()
        .flatten()
        .filter(|id| allowed.inflectional.contains(id))
        .collect();
    // Synthesis applies the innermost unapplication first, so the slots must rise along the reversed trail.
    inflectional.iter().rev().copied().collect()
}

/// Whether the inflectional rule `id`, unapplied next from `w`, could still be part of a chain one template takes.
fn slot_is_left(g: &Grammar, stratum: StratumId, allowed: &Allowed, w: &Word, id: MRuleId) -> bool {
    let mut synthesis_order = vec![id];
    synthesis_order.extend(inflectional_order(allowed, w));
    !templates_taking(g, stratum, &synthesis_order, false).is_empty()
}

/// The lexicon filter of one rule in one stratum: what `AffixTable::outermost` needs to ask about a shape.
#[derive(Clone, Copy)]
struct Filter<'a> {
    g: &'a Grammar,
    stratum: StratumId,
    active_strata: &'a [StratumId],
    mrid: MRuleId,
    allowed: &'a Allowed,
    plan: &'a LexiconPlan,
    lookup: SelectedLookup<'a>,
}

impl<'a> Filter<'a> {
    /// `None` when the filter is switched off, or there is no compiled plan to run it from.
    fn new(
        g: &'a Grammar,
        ctx: Option<Ctx<'a>>,
        stratum: StratumId,
        active_strata: &'a [StratumId],
        lookup: SelectedLookup<'a>,
    ) -> Option<Self> {
        let Ctx { cache, mrid, .. } = ctx?;
        let allowed = plan(cache, mrid, stratum)?;
        let compiled = allowed.lexicon.as_ref()?;
        cache.switches().affixed_non_head_filter.then_some(Filter {
            g,
            stratum,
            active_strata,
            mrid,
            allowed,
            plan: compiled,
            lookup,
        })
    }

    fn root_ends(&self, shape: &Shape, start: usize, wanted: u64) -> Option<RootEnds> {
        let (&first, rest) = self.active_strata.split_first()?;
        if !rest.is_empty() {
            let target_table = self.g.strata[self.stratum.0 as usize].table;
            if self
                .active_strata
                .iter()
                .any(|&s| self.g.strata[s.0 as usize].table != target_table)
            {
                return None;
            }
        }
        let mut merged = self
            .lookup
            .root_ends(first, self.mrid, shape, start, wanted)?;
        for &s in rest {
            let more = self.lookup.root_ends(s, self.mrid, shape, start, wanted)?;
            if more.ends.len() != merged.ends.len() {
                return None;
            }
            for (a, b) in merged.ends.iter_mut().zip(more.ends) {
                *a |= b;
            }
            merged.all_roots &= more.all_roots;
        }
        Some(merged)
    }

    /// For each end of a slice of `shape` from its left edge, the allowed rules that can come off first in a chain of at most `depth` that reaches a root, when the slice is in `state`; `first` is the walk from the left edge when the caller has it. `None` when there is no answer.
    fn outermost(
        &self,
        shape: &Shape,
        state: usize,
        depth: usize,
        first: Option<&RootEnds>,
    ) -> Option<Vec<IndexSet>> {
        if !self.plan.chains.leads_on(state, depth) {
            let seg_count = (0..shape.len())
                .filter(|&i| shape.kind(i) == pg_shape::NodeKind::Segment)
                .count();
            return Some(vec![IndexSet::default(); seg_count + 1]);
        }
        let (segs, _) = segs_of(self.g, self.plan.affixes.table, shape, false);
        self.plan.affixes.outermost(
            &segs,
            (&self.plan.chains, state),
            depth,
            &mut |start, wanted| match first.filter(|_| start == 0) {
                Some(first) => Some(first.ends.clone()),
                None => self
                    .root_ends(shape, start, wanted)
                    .filter(|found| found.all_roots)
                    .map(|found| found.ends),
            },
        )
    }

    /// The rules worth unapplying from `w`, which is in `state`, when at most `depth` more can follow, or `None` for all of them.
    fn worth_undoing(&self, w: &Word, state: usize, depth: usize) -> Option<IndexSet> {
        if !self.plan.chains.leads_on(state, depth) {
            return Some(IndexSet::default());
        }
        self.outermost(&w.shape, state, depth, None)?.pop()
    }
}

/// What one walk of a compounding rule's input says about its first members, by where they end.
pub(super) struct FirstMemberEnds {
    /// The allowed rules that can be outermost in an affixed member that ends there.
    pub(super) outermost: Vec<IndexSet>,
    /// Whether a bare root the rule keeps can end there; `None` when roots the grammar does not own are in play, and only the search knows.
    pub(super) bare: Option<Vec<bool>>,
}

impl FirstMemberEnds {
    /// The heap bytes held, for the memo's limit.
    pub(super) fn bytes(&self) -> usize {
        let sets = self.outermost.iter().map(IndexSet::heap_bytes);
        sets.sum::<usize>()
            + self.outermost.capacity() * std::mem::size_of::<IndexSet>()
            + self.bare.as_ref().map_or(0, Vec::capacity)
            + std::mem::size_of::<Self>()
    }
}

/// `FirstMemberEnds` for the input whose segments are `probe`; `None` when there is no answer and every split must be tried.
pub(super) fn first_member_ends(
    g: &Grammar,
    rule: &CompoundingRuleDef,
    ctx: Option<Ctx<'_>>,
    stratum: StratumId,
    active_strata: &[StratumId],
    probe: &Shape,
    lookup: SelectedLookup,
) -> Option<Rc<FirstMemberEnds>> {
    let filter = Filter::new(g, ctx, stratum, active_strata, lookup)?;
    let memo = ctx.and_then(|c| c.memo);
    let key = memo.map(|_| (NonHeadSpec::from_rule(rule), stratum, probe.clone()));
    if let Some(kept) = memo
        .zip(key.as_ref())
        .and_then(|(memo, key)| memo.ends(key))
    {
        return pg_fst::work::consume().then_some(kept);
    }
    let wanted = filter.plan.chains.within(0, filter.allowed.longest)
        | if rule.require_affixed_non_head {
            0
        } else {
            1u64 << BARE
        };
    let found = filter.root_ends(probe, 0, wanted)?;
    let outermost = found
        .all_roots
        .then(|| filter.outermost(probe, 0, filter.allowed.longest, Some(&found)))
        .flatten()?;
    let bare = |mask: &u64| mask >> BARE & 1 != 0;
    let ends = Rc::new(FirstMemberEnds {
        outermost,
        bare: if rule.require_affixed_non_head {
            Some(vec![false; found.ends.len()])
        } else {
            Some(found.ends.iter().map(bare).collect())
        },
    });
    if let Some((memo, key)) = memo.zip(key) {
        memo.keep_ends(key, &ends);
    }
    Some(ends)
}

/// The kinds of root an affixed non-head of one compounding rule asks its lexicon about, one bit of `RootEnds::ends` each.
pub struct RootKinds<'a> {
    g: &'a Grammar,
    rule: &'a CompoundingRuleDef,
    chains: &'a Chains,
}

impl RootKinds<'_> {
    /// Non-head specification identifying which `KindNodes` mask this rule computes.
    pub fn spec(&self) -> NonHeadSpec {
        NonHeadSpec::from_rule(self.rule)
    }

    /// The kinds `entry` is.
    pub fn of(&self, entry: &LexEntryDef) -> u64 {
        let bare = (
            self.g.fs_interner.get(self.rule.non_head_required_syn_fs),
            false,
        );
        let mask = (0..self.chains.len())
            .filter(|&state| self.chains.takes(self.g, self.rule, state, entry))
            .fold(0, |mask, state| mask | 1 << state);
        if self.rule.require_affixed_non_head {
            mask
        } else {
            mask | u64::from(stem_takes_root(self.g, self.rule, bare, entry)) << BARE
        }
    }
}

/// The root kinds of rule `mrid` in `stratum`; `None` for a rule whose non-heads are bare roots.
pub(crate) fn root_kinds<'a>(
    g: &'a Grammar,
    cache: &'a RuleCache,
    mrid: MRuleId,
    stratum: StratumId,
) -> Option<RootKinds<'a>> {
    let MorphRuleDef::Compounding(rule) = &g.mrules[mrid.0 as usize] else {
        return None;
    };
    let chains = &plan(cache, mrid, stratum)?.lexicon.as_ref()?.chains;
    Some(RootKinds { g, rule, chains })
}

/// The compiled plan of rule `mrid` for `stratum`.
fn plan(cache: &RuleCache, mrid: MRuleId, stratum: StratumId) -> Option<&Allowed> {
    cache
        .compound(mrid)
        .affixed
        .as_deref()?
        .get(stratum.0 as usize)
}

/// The template `member`'s inflection re-applied in, and the slot each of its slot rules fills; `None` when it took none.
pub(crate) fn slot_fills(
    g: &Grammar,
    stratum: StratumId,
    member: &Word,
    fired: &[MRuleId],
) -> Option<(TemplateId, Vec<Option<u16>>)> {
    let slot_rules: Vec<MRuleId> = fired
        .iter()
        .copied()
        .filter(|id| {
            matches!(&g.mrules[id.0 as usize], MorphRuleDef::AffixProcess(def) if def.is_template_rule)
        })
        .collect();
    if slot_rules.is_empty() {
        return None;
    }
    let tid = fitting_templates(g, stratum, &slot_rules)
        .into_iter()
        .find(|&tid| {
            let required = g
                .fs_interner
                .get(g.templates[tid.0 as usize].required_syn_fs);
            pg_featstruct::is_unifiable(&member.syn_fs, required)
        })?;
    let slots = &g.templates[tid.0 as usize].slots;
    let mut floor = 0;
    let fills = fired
        .iter()
        .map(|id| {
            let at = (floor..slots.len()).find(|&i| slots[i].rules.contains(id))?;
            floor = at + 1;
            u16::try_from(at).ok()
        })
        .collect();
    Some((tid, fills))
}

/// Whether ONE non-final template takes everything `member`'s trail holds of inflection: its slots and required slots (`fitting_templates`) and its own required syntactic features (its part of speech) against `member` as it stands where the template begins. Both tests are of the same template, so a part of speech one template needs cannot be satisfied by another's slots.
pub(crate) fn template_admits(g: &Grammar, stratum: StratumId, member: &Word) -> bool {
    let synthesis_order: Vec<MRuleId> = (0..=member.mrule_app_index.max(-1))
        .rev()
        .filter_map(|i| member.trail.rule(i as usize).flatten())
        .filter(|id| {
            matches!(&g.mrules[id.0 as usize], MorphRuleDef::AffixProcess(def) if def.is_template_rule)
        })
        .collect();
    fitting_templates(g, stratum, &synthesis_order)
        .into_iter()
        .any(|tid| {
            let required = g
                .fs_interner
                .get(g.templates[tid.0 as usize].required_syn_fs);
            pg_featstruct::is_unifiable(&member.syn_fs, required)
        })
}

/// A non-head word for root allomorph `allo` of `entry`, carrying the unapplied rules of `analysed` as its own trail, ready for `guided_synth` to replay.
fn non_head_with_trail(
    g: &Grammar,
    entry: &LexEntryDef,
    allo_id: AllomorphId,
    allo: &RootAllomorphDef,
    analysed: &Word,
) -> Word {
    let mut nh = lexicon_non_head_word(g, entry, allo_id, allo);
    attach_trail(&mut nh, analysed);
    nh
}

fn attach_trail(nh: &mut Word, analysed: &Word) {
    let rules = analysed.trail.rules();
    let allomorphs = analysed.trail.allomorphs();
    for (rule, allomorph) in rules.into_iter().zip(allomorphs) {
        nh.trail.push(rule, allomorph);
    }
    nh.mrule_app_index = nh.trail.len() as i32 - 1;
}

#[derive(PartialEq, Eq)]
enum FoundRoot {
    Grammar(AllomorphId),
    Supplied(String),
}

/// The unapplications of one level: every allowed rule applied to every word of `frontier` (each with its state in `Chains`), or with a `filter` only those that can still lead to a root in `depth` applications; `given` is the filter's answer for the split itself.
#[allow(clippy::too_many_arguments)]
fn unapply_level(
    g: &Grammar,
    ctx: Option<Ctx<'_>>,
    frontier: &[(Word, usize)],
    allowed: &Allowed,
    seen: &mut HashSet<WordKey>,
    chosen: &[bool],
    unchanged: &mut HashSet<WordKey>,
    (filter, depth): (Option<Filter<'_>>, usize),
    given: Option<&IndexSet>,
) -> Option<Vec<(Word, usize)>> {
    let mut next = Vec::new();
    for (w, state) in frontier {
        let asked = match given {
            Some(_) => None,
            None => filter.and_then(|f| f.worth_undoing(w, *state, depth)),
        };
        let worth = given.or(asked.as_ref());
        for (at, &id) in allowed.rules().enumerate() {
            if !chosen[at] || worth.is_some_and(|worth| !worth.contains(at)) {
                continue;
            }
            if let Some(f) = filter.filter(|_| at >= allowed.derivational.len()) {
                if !slot_is_left(g, f.stratum, allowed, w, id) {
                    continue;
                }
            }
            if !pg_fst::work::consume() {
                return None;
            }
            let def = &g.mrules[id.0 as usize];
            if w.trail.count_of(id) >= u32::from(def.max_apps()) {
                continue;
            }
            // The cached path reuses the matchers compiled when the rule cache was built; the uncached one recompiles them per call.
            let unapplied = match ctx {
                Some(Ctx { cache, .. }) => analyze_cached_non_head(g, id, w, def, cache),
                None => analyze_stats(g, w, def, None, false),
            };
            let left = filter
                .and_then(|f| f.plan.chains.after(*state, at))
                .unwrap_or_default();
            for mut o in unapplied {
                if !pg_fst::work::consume() {
                    return None;
                }
                let selected = o.analysis_allomorph.take();
                o.trail.push(Some(id), selected);
                o.mrule_app_index = o.trail.len() as i32 - 1;
                if o.shape == w.shape || unchanged.contains(&w.dedup_key()) {
                    unchanged.insert(o.dedup_key());
                }
                if seen.insert(o.dedup_key()) {
                    next.push((o, left));
                }
            }
        }
    }
    Some(next)
}

/// Each root `filter` finds in `active_strata` for `w`'s shape that can be the stem the chain left, as a non-head word carrying `w`'s trail. Returns the kept roots' allomorphs.
fn readings_of(
    g: &Grammar,
    rule: &CompoundingRuleDef,
    active_strata: &[StratumId],
    w: &Word,
    filter: SelectedLookup,
    out: &mut Vec<Word>,
) -> Vec<FoundRoot> {
    let rules: Vec<MRuleId> = w.trail.rules().into_iter().flatten().collect();
    let initial_need = MprNeed::for_restrictions(&rule.non_head_prod_restrictions_mpr);
    let any_blockable = rules.iter().any(|&id| g.mrules[id.0 as usize].blockable());
    let step_all = |allow_overwrite_kill: bool| -> Option<MprNeed> {
        rules.iter().try_fold(initial_need.clone(), |need, &id| {
            let MorphRuleDef::AffixProcess(def) = &g.mrules[id.0 as usize] else {
                return Some(need);
            };
            step_mpr_back(g, &need, def, allow_overwrite_kill)
        })
    };
    let need_unblocked = step_all(true);
    let need_blocked =
        any_blockable.then(|| step_all(false).expect("non-overwriting step cannot kill"));
    if need_unblocked.is_none() && need_blocked.is_none() {
        return Vec::new();
    }
    let mut kept = Vec::new();
    let multi = active_strata.len() > 1;
    let mut seen_grammar = Vec::new();
    let mut seen_supplied = Vec::new();
    for &stratum in active_strata {
        for root in filter.search(stratum, &w.shape, None) {
            let (allo_id, le_id) = match root {
                ResolvedRoot::Grammar(allo_id, le_id) => (allo_id, le_id),
                ResolvedRoot::Supplied(root) => {
                    if multi {
                        if seen_supplied.contains(&root.realization_id) {
                            continue;
                        }
                        seen_supplied.push(root.realization_id.clone());
                    }
                    let Some(need) = need_unblocked.as_ref() else {
                        continue;
                    };
                    if !pg_featstruct::is_unifiable(&w.syn_fs, &root.syn_fs) {
                        continue;
                    }
                    let mpr_ok = match need {
                        MprNeed::Satisfied => true,
                        MprNeed::Need(s) => s.overlaps(&root.mpr),
                    };
                    if !mpr_ok {
                        continue;
                    }
                    let table = &g.char_tables[g.strata[root.stratum.0 as usize].table.0 as usize];
                    let Ok(shape) =
                        crate::shape_feat::segment_with_features(g, table, &root.lexical_spelling)
                    else {
                        continue;
                    };
                    kept.push(FoundRoot::Supplied(root.realization_id.clone()));
                    let mut nh = Word::new(shape, root.stratum);
                    nh.syn_fs = root.syn_fs.clone();
                    nh.mpr = root.mpr.clone();
                    nh.root_allomorph = Some(AllomorphId::GUESSED);
                    nh.set_root_runtime_id(Some(root.realization_id.clone()));
                    nh.morphs =
                        vec![
                            MorphRecord::new(AllomorphId::GUESSED, MorphemeId::GUESSED, 0)
                                .with_runtime_root(RuntimeRoot::Supplied(root)),
                        ];
                    attach_trail(&mut nh, w);
                    out.push(nh);
                    continue;
                }
            };
            if multi {
                let pair = (allo_id, le_id);
                if seen_grammar.contains(&pair) {
                    continue;
                }
                seen_grammar.push(pair);
            }
            let entry = &g.entries[le_id.0 as usize];
            let may_block = any_blockable && entry.family.is_some();
            let need = if may_block {
                need_blocked.as_ref().expect("computed when any_blockable")
            } else {
                let Some(need) = need_unblocked.as_ref() else {
                    continue;
                };
                need
            };
            // The compounding rule's own tests of a derived member are made on the finished member in synthesis.
            if !stem_takes_root_need(g, rule, (&w.syn_fs, need, may_block), entry) {
                continue;
            }
            let Some(allo) = entry.allomorphs.iter().find(|a| a.id == allo_id) else {
                continue;
            };
            kept.push(FoundRoot::Grammar(allo_id));
            out.push(non_head_with_trail(g, entry, allo_id, allo, w));
        }
    }
    kept
}

/// The non-head words `rule` lets the split `nh_shape` have beyond a bare root: root readings of shapes reached by 1 to `MAX_AFFIXES` unapplications. Empty when none. Notes the word as capped when a further unapplication would still have found a root that the shallower ones had not.
/// `given` is the lexicon filter's answer for the split when the walk of the rule's input has it (`first_member_ends`).
#[allow(clippy::too_many_arguments)]
pub(super) fn resolve_affixed_non_head(
    g: &Grammar,
    rule: &CompoundingRuleDef,
    ctx: Option<Ctx<'_>>,
    stratum: StratumId,
    active_strata: &[StratumId],
    nh_shape: &Shape,
    filter: SelectedLookup,
    given: Option<&IndexSet>,
) -> Rc<[Word]> {
    if given.is_some_and(IndexSet::is_empty) {
        return Rc::default();
    }
    ENTRIES.with(|c| c.set(c.get() + 1));
    // With the lexicon filter off every split is worked out in full, so a test can hold the two to each other.
    let fast = ctx.filter(|ctx| ctx.cache.switches().affixed_non_head_filter);
    let kept = fast.and_then(|ctx| {
        ctx.memo
            .map(|memo| (memo, (ctx.mrid, stratum, nh_shape.clone())))
    });
    let known = kept.as_ref().and_then(|(memo, key)| memo.members(key));
    let members = match known {
        Some(known) => {
            // A hit costs its reading, as a hit in the root search cache does.
            if !(0..=known.words.len()).all(|_| pg_fst::work::consume()) {
                return Rc::default();
            }
            known
        }
        None => {
            let (words, cut) = search_members(
                g,
                rule,
                ctx,
                stratum,
                active_strata,
                nh_shape,
                filter,
                given,
            );
            let words = words.into();
            let found = Members { words, cut };
            if let Some((memo, key)) = kept {
                memo.keep_members(key, &found);
            }
            found
        }
    };
    if members.cut {
        pg_fst::work::note_depth_capped();
    }
    members.words
}

/// The pass itself, for `resolve_affixed_non_head`: the members, and whether a further unapplication would still have found a root.
#[allow(clippy::too_many_arguments)]
fn search_members(
    g: &Grammar,
    rule: &CompoundingRuleDef,
    ctx: Option<Ctx<'_>>,
    stratum: StratumId,
    active_strata: &[StratumId],
    nh_shape: &Shape,
    filter: SelectedLookup,
    given: Option<&IndexSet>,
) -> (Vec<Word>, bool) {
    let built;
    let allowed = match ctx.and_then(|c| plan(c.cache, c.mrid, stratum)) {
        Some(plan) => plan,
        None => {
            built = allowed(g, rule, stratum);
            &built
        }
    };
    let chosen = selected(g, stratum, allowed, filter);
    if !chosen.contains(&true) {
        return (Vec::new(), false);
    }
    let lexicon = Filter::new(g, ctx, stratum, active_strata, filter);
    let mut out = Vec::new();
    let mut found_roots = Vec::new();
    let mut seen: HashSet<WordKey> = HashSet::default();
    let mut unchanged: HashSet<WordKey> = HashSet::default();
    // The finished member must have the features the rule asks of its non-head, so the unapplications start from them.
    let mut whole = Word::new(nh_shape.clone(), stratum);
    whole.syn_fs = g.fs_interner.get(rule.non_head_required_syn_fs).clone();
    let mut frontier = vec![(whole, 0)];
    let cache = ctx.map(|ctx| ctx.cache);
    for level in 0..MAX_AFFIXES {
        let left = (lexicon, allowed.longest.saturating_sub(level));
        let given = given.filter(|_| level == 0);
        let Some(next) = unapply_level(
            g,
            ctx,
            &frontier,
            allowed,
            &mut seen,
            &chosen,
            &mut unchanged,
            left,
            given,
        ) else {
            return (Vec::new(), false);
        };
        for (w, _) in &next {
            if template_order_holds(g, stratum, allowed, filter, w) {
                let before = out.len();
                let roots = readings_of(g, rule, active_strata, w, filter, &mut out);
                // Synthesis replays the member alone before compounding, so drop unfinishable candidates here.
                if let Some(cache) = cache {
                    let found = out.split_off(before);
                    for (root, nh) in roots.into_iter().zip(found) {
                        if member_can_finish(g, stratum, rule, &nh, cache) {
                            found_roots.push(root);
                            out.push(nh);
                        }
                    }
                } else {
                    found_roots.extend(roots);
                }
            }
        }
        if next.is_empty() {
            return (out, false);
        }
        frontier = next;
    }
    // The bound: is there a finishable reading with one more application that a null step did not already find?
    let left = (lexicon, allowed.longest.saturating_sub(MAX_AFFIXES));
    let Some(beyond) = unapply_level(
        g,
        ctx,
        &frontier,
        allowed,
        &mut seen,
        &chosen,
        &mut unchanged,
        left,
        None,
    ) else {
        return (out, false);
    };
    let mut probe = Vec::new();
    let cut = beyond.iter().any(|(w, _)| {
        let null_step = unchanged.contains(&w.dedup_key());
        template_order_holds(g, stratum, allowed, filter, w) && {
            probe.clear();
            let roots = readings_of(g, rule, active_strata, w, filter, &mut probe);
            roots.iter().zip(&probe).any(|(root, nh)| {
                (!null_step || !found_roots.contains(root))
                    && cache.is_none_or(|cache| member_can_finish(g, stratum, rule, nh, cache))
            })
        }
    });
    (out, cut)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stats::StatsCollector;
    use crate::stratum::{NonHeadLookup, RootOracle};
    use crate::word::{SuppliedAuthorityData, SuppliedRootData};
    use pg_featstruct::FeatureStruct;
    use pg_grammar_model::model::{MprId, MprSet};

    const XML: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<!DOCTYPE HermitCrabInput SYSTEM "HermitCrabInput.dtd">
<HermitCrabInput>
  <Language>
    <Name>SuppliedAffixedNonHeadInvented</Name>
    <PartsOfSpeech>
      <PartOfSpeech id="posN"><Name>N</Name></PartOfSpeech>
      <PartOfSpeech id="posV"><Name>V</Name></PartOfSpeech>
    </PartsOfSpeech>
    <MorphologicalPhonologicalRuleFeatures>
      <MorphologicalPhonologicalRuleFeature id="mA">classA</MorphologicalPhonologicalRuleFeature>
    </MorphologicalPhonologicalRuleFeatures>
    <CharacterDefinitionTable id="table1">
      <Name>Main</Name>
      <SegmentDefinitions>
        <SegmentDefinition id="c0"><Representations><Representation>-</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="c1"><Representations><Representation>m</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="c2"><Representations><Representation>p</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="c3"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="c4"><Representations><Representation>t</Representation></Representations></SegmentDefinition>
      </SegmentDefinitions>
    </CharacterDefinitionTable>
    <NaturalClasses><FeatureNaturalClass id="ncAny"><Name>Any</Name></FeatureNaturalClass></NaturalClasses>
    <Strata>
      <Stratum characterDefinitionTable="table1" morphologicalRuleOrder="unordered" morphologicalRules="cr1">
        <Name>Main</Name>
        <MorphologicalRuleDefinitions>
          <CompoundingRule id="cr1" inflectBeforeCompounding="true" headPartsOfSpeech="posN" nonHeadPartsOfSpeech="posN" outputPartOfSpeech="posN">
            <Name>NN</Name>
            <CompoundingSubrules>
              <CompoundingSubrule>
                <HeadMorphologicalInput><PhoneticSequence id="h0"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></HeadMorphologicalInput>
                <NonHeadMorphologicalInput><PhoneticSequence id="n0"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></NonHeadMorphologicalInput>
                <MorphologicalOutput><CopyFromInput index="h0" /><InsertSegments><PhoneticShape>-</PhoneticShape></InsertSegments><CopyFromInput index="n0" /></MorphologicalOutput>
              </CompoundingSubrule>
            </CompoundingSubrules>
          </CompoundingRule>
          <MorphologicalRule id="rcA" requiredPartsOfSpeech="posN">
            <Name>rcA</Name>
            <MorphologicalSubrules>
              <MorphologicalSubrule id="s_rcA">
                <MorphologicalInput requiredMPRFeatures="mA"><PhoneticSequence id="st_rcA"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
                <MorphologicalOutput><InsertSegments><PhoneticShape>m</PhoneticShape></InsertSegments><CopyFromInput index="st_rcA" /></MorphologicalOutput>
              </MorphologicalSubrule>
            </MorphologicalSubrules>
            <MorphemeId>CMPA</MorphemeId>
          </MorphologicalRule>
        </MorphologicalRuleDefinitions>
        <AffixTemplates>
          <AffixTemplate requiredPartsOfSpeech="posN" final="false"><Name>Cmp</Name><Slot morphologicalRules="rcA"><Name>NC.cmp</Name></Slot></AffixTemplate>
        </AffixTemplates>
        <LexicalEntries>
          <LexicalEntry id="epat" partOfSpeech="posN" ruleFeatures="mA">
            <Allomorphs><Allomorph id="apat"><PhoneticShape>pat</PhoneticShape></Allomorph></Allomorphs>
            <MorphemeId>PAT</MorphemeId>
          </LexicalEntry>
          <LexicalEntry id="epv" partOfSpeech="posV">
            <Allomorphs><Allomorph id="apv"><PhoneticShape>tat</PhoneticShape></Allomorph></Allomorphs>
            <MorphemeId>TAT</MorphemeId>
          </LexicalEntry>
        </LexicalEntries>
      </Stratum>
    </Strata>
  </Language>
</HermitCrabInput>"#;

    struct SuppliedOnlyLookup {
        target: Vec<u32>,
        roots: Vec<SuppliedRootData>,
        report_all_roots: bool,
    }

    impl RootOracle for SuppliedOnlyLookup {
        fn search(
            &self,
            _stratum: StratumId,
            shape: &Shape,
            _stats: Option<&StatsCollector>,
        ) -> Vec<ResolvedRoot> {
            let cds: Vec<u32> = shape.interior().map(|(_, _, cd, _)| cd).collect();
            if cds == self.target {
                self.roots
                    .iter()
                    .cloned()
                    .map(ResolvedRoot::Supplied)
                    .collect()
            } else {
                Vec::new()
            }
        }
    }

    impl NonHeadLookup for SuppliedOnlyLookup {
        fn root_ends(
            &self,
            _stratum: StratumId,
            _rule: MRuleId,
            shape: &Shape,
            _start: usize,
            _wanted: u64,
        ) -> Option<RootEnds> {
            Some(RootEnds {
                ends: vec![0; shape.len() + 1],
                all_roots: self.report_all_roots,
            })
        }
    }

    fn supplied(id: &str, syn_fs: FeatureStruct, mpr: MprSet) -> SuppliedRootData {
        SuppliedRootData {
            entry_id: id.into(),
            realization_id: format!("{id}:r"),
            authority: SuppliedAuthorityData::Supplied,
            lexical_spelling: "pat".into(),
            gloss: id.into(),
            syn_fs,
            mpr,
            stratum: StratumId(0),
        }
    }

    #[test]
    fn supplied_root_is_resolved_in_affixed_non_head_and_respects_syn_and_mpr_gates() {
        let g = pg_grammar::load(XML).expect("synthetic grammar loads");
        let rule = match &g.mrules[0] {
            MorphRuleDef::Compounding(def) => def,
            other => panic!("expected compounding rule, got {other:?}"),
        };
        let table = &g.char_tables[g.strata[0].table.0 as usize];
        let pat_shape = crate::shape_feat::segment_with_features(&g, table, "pat").unwrap();
        let mpat_shape = crate::shape_feat::segment_with_features(&g, table, "mpat").unwrap();
        let pat_cds: Vec<u32> = pat_shape.interior().map(|(_, _, cd, _)| cd).collect();
        let n_fs = g.fs_interner.get(g.entries[0].syn_fs).clone();
        let bad_syn_fs = g.fs_interner.get(g.entries[1].syn_fs).clone();
        let mut m_a = MprSet::EMPTY;
        m_a.insert(MprId(0));
        let v_fs = g.fs_interner.get(rule.non_head_required_syn_fs).clone();
        assert!(pg_featstruct::is_unifiable(&v_fs, &n_fs));
        assert!(!pg_featstruct::is_unifiable(&v_fs, &bad_syn_fs));

        let good = supplied("good", n_fs.clone(), m_a.clone());
        let bad_mpr = supplied("bad_mpr", n_fs, MprSet::EMPTY);
        let bad_syn = supplied("bad_syn", bad_syn_fs, m_a);
        let lookup = SuppliedOnlyLookup {
            target: pat_cds.clone(),
            roots: vec![good.clone(), bad_mpr, bad_syn],
            report_all_roots: false,
        };
        let selected = SelectedLookup {
            lookup: &lookup,
            rule_filter: None,
        };
        let cache = RuleCache::build(&g);
        let ctx = Ctx {
            cache: &cache,
            mrid: MRuleId(0),
            memo: None,
        };
        // With supplied roots in play, `first_member_ends` must not prune splits via the grammar-only index.
        assert!(first_member_ends(
            &g,
            rule,
            Some(ctx),
            StratumId(0),
            &[StratumId(0)],
            &mpat_shape,
            selected,
        )
        .is_none());

        let words = resolve_affixed_non_head(
            &g,
            rule,
            Some(ctx),
            StratumId(0),
            &[StratumId(0)],
            &mpat_shape,
            selected,
            None,
        );
        assert_eq!(
            words.len(),
            1,
            "only the syn_fs- and MPR-matching supplied root survives"
        );
        let nh = &words[0];
        assert_eq!(nh.root_allomorph, Some(AllomorphId::GUESSED));
        assert!(matches!(
            nh.root_runtime(),
            Some(RuntimeRoot::Supplied(data)) if data.realization_id == good.realization_id
        ));
        assert!(
            nh.trail.rules().into_iter().flatten().count() >= 1,
            "supplied non-head must carry the unapplied affix trail"
        );
    }
}
