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

use pg_grammar_model::model::{
    CompoundingRuleDef, Grammar, LexEntryDef, MRuleId, MorphRuleDef, RootAllomorphDef, StratumId,
    TemplateId,
};
use pg_shape::Shape;
use rustc_hash::FxHashSet as HashSet;

use super::analysis_non_head::lexicon_non_head_word;
use super::analysis_syntactic::{compound_gate, observed_syn_unifiable};
use super::{analyze_cached, analyze_stats};
use crate::cache::RuleCache;
use crate::stratum::{NonHeadRootFilter, RuleRef};
use crate::word::key::WordKey;
use crate::word::{ResolvedRoot, Word};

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

/// The rule cache and the compounding rule's id in it: the compiled matchers the pass reuses and the plan built with them.
#[derive(Clone, Copy)]
pub(crate) struct Ctx<'a> {
    pub(crate) cache: &'a RuleCache,
    pub(crate) mrid: MRuleId,
}

/// The rules `rule`'s options let a non-head of one stratum take: the derivational rules, and the slot rules of its non-final templates.
pub(crate) struct Allowed {
    derivational: Vec<MRuleId>,
    inflectional: Vec<MRuleId>,
}

/// One `Allowed` per stratum, worked out once when the rule cache is built; `None` for a rule that sets neither option.
pub(crate) fn build_plans(g: &Grammar, rule: &CompoundingRuleDef) -> Option<Vec<Allowed>> {
    rule_takes_affixed_non_head(rule).then(|| {
        (0..g.strata.len())
            .map(|i| allowed(g, rule, StratumId(i as u8)))
            .collect()
    })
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
    Allowed {
        derivational,
        inflectional,
    }
}

/// The non-final templates of `stratum` that take `synthesis_order` (the inflectional rules of one reading, innermost first): every rule sits in a slot of the template, the slots rise in the order synthesis applies them, and no required slot is left empty. Empty when no template does; every rule fits "no template" when there are none.
pub(crate) fn fitting_templates(
    g: &Grammar,
    stratum: StratumId,
    synthesis_order: &[MRuleId],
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
                    .all(|(i, slot)| slot.optional || chosen.contains(&i))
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
    filter: NonHeadRootFilter,
    w: &Word,
) -> bool {
    let inflectional: Vec<MRuleId> = w
        .trail
        .rules()
        .into_iter()
        .flatten()
        .filter(|id| allowed.inflectional.contains(id))
        .collect();
    // Synthesis applies the innermost unapplication first, so the slots must rise along the reversed trail.
    let synthesis_order: Vec<MRuleId> = inflectional.iter().rev().copied().collect();
    synthesis_order.is_empty()
        || fitting_templates(g, stratum, &synthesis_order)
            .into_iter()
            .any(|tid| filter.admits_rule(RuleRef::Template(tid)))
}

/// The rules of `plan` the selector admits; a slot rule also needs an admitted non-final template that holds it.
fn selected(g: &Grammar, stratum: StratumId, plan: &Allowed, filter: NonHeadRootFilter) -> Allowed {
    let admitted = |id: &MRuleId| filter.admits_rule(RuleRef::MRule(*id));
    let in_admitted_template = |id: &MRuleId| {
        g.strata[stratum.0 as usize].templates.iter().any(|&tid| {
            let template = &g.templates[tid.0 as usize];
            !template.is_final
                && filter.admits_rule(RuleRef::Template(tid))
                && template.slots.iter().any(|slot| slot.rules.contains(id))
        })
    };
    Allowed {
        derivational: plan.derivational.iter().copied().filter(admitted).collect(),
        inflectional: plan
            .inflectional
            .iter()
            .copied()
            .filter(|id| admitted(id) && in_admitted_template(id))
            .collect(),
    }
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
    allo_id: pg_grammar_model::model::AllomorphId,
    allo: &RootAllomorphDef,
    analysed: &Word,
) -> Word {
    let mut nh = lexicon_non_head_word(g, entry, allo_id, allo);
    let rules = analysed.trail.rules();
    let allomorphs = analysed.trail.allomorphs();
    for (rule, allomorph) in rules.into_iter().zip(allomorphs) {
        nh.trail.push(rule, allomorph);
    }
    nh.mrule_app_index = nh.trail.len() as i32 - 1;
    nh
}

/// The unapplications of one level: every allowed rule applied to every word of `frontier`.
fn unapply_level(
    g: &Grammar,
    ctx: Option<Ctx<'_>>,
    frontier: &[Word],
    allowed: &Allowed,
    seen: &mut HashSet<WordKey>,
    unchanged: &mut HashSet<WordKey>,
) -> Option<Vec<Word>> {
    let mut next = Vec::new();
    for w in frontier {
        for &id in allowed.derivational.iter().chain(&allowed.inflectional) {
            if !pg_fst::work::consume() {
                return None;
            }
            let def = &g.mrules[id.0 as usize];
            if w.trail.count_of(id) >= u32::from(def.max_apps()) {
                continue;
            }
            // The cached path reuses the matchers compiled when the rule cache was built; the uncached one recompiles them per call.
            let unapplied = match ctx {
                Some(Ctx { cache, .. }) => analyze_cached(g, id, w, def, cache, None, false, None),
                None => analyze_stats(g, w, def, None, false),
            };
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
                    next.push(o);
                }
            }
        }
    }
    Some(next)
}

/// Each root `filter` finds for `w`'s shape that the rule keeps (its non-head productivity restriction and required features, as for a bare root), as a non-head word carrying `w`'s trail. Returns the kept roots' allomorphs.
fn readings_of(
    g: &Grammar,
    rule: &CompoundingRuleDef,
    stratum: StratumId,
    w: &Word,
    filter: NonHeadRootFilter,
    out: &mut Vec<Word>,
) -> Vec<pg_grammar_model::model::AllomorphId> {
    let derived = w
        .trail
        .rules()
        .into_iter()
        .flatten()
        .any(|id| !matches!(&g.mrules[id.0 as usize], MorphRuleDef::AffixProcess(def) if def.is_template_rule));
    let mut kept = Vec::new();
    for root in filter.search(stratum, &w.shape, None) {
        let ResolvedRoot::Grammar(allo_id, le_id) = root else {
            continue;
        };
        let entry = &g.entries[le_id.0 as usize];
        // A derivational rule can change the part of speech or the productivity restriction, so for a derived non-head the rule's tests are made on the finished member in synthesis (`affixed_non_head_variants`); the root's own values are a sound filter only when inflection alone applied.
        if !derived
            && (!observed_syn_unifiable(
                g,
                None,
                rule.non_head_required_syn_fs,
                g.fs_interner.get(entry.syn_fs),
            ) || !compound_gate(None, &rule.non_head_prod_restrictions_mpr, &entry.mpr))
        {
            continue;
        }
        let Some(allo) = entry.allomorphs.iter().find(|a| a.id == allo_id) else {
            continue;
        };
        kept.push(allo_id);
        out.push(non_head_with_trail(g, entry, allo_id, allo, w));
    }
    kept
}

/// The non-head words `rule` lets the split `nh_shape` have beyond a bare root: root readings of shapes reached by 1 to `MAX_AFFIXES` unapplications. Empty when none. Notes the word as capped when a further unapplication would still have found a root that the shallower ones had not.
pub(super) fn resolve_affixed_non_head(
    g: &Grammar,
    rule: &CompoundingRuleDef,
    ctx: Option<Ctx<'_>>,
    stratum: StratumId,
    nh_shape: &Shape,
    filter: NonHeadRootFilter,
) -> Vec<Word> {
    ENTRIES.with(|c| c.set(c.get() + 1));
    let built;
    let allowed = match ctx
        .and_then(|c| c.cache.compound(c.mrid).affixed.as_deref())
        .and_then(|plans| plans.get(stratum.0 as usize))
    {
        Some(plan) => plan,
        None => {
            built = allowed(g, rule, stratum);
            &built
        }
    };
    let chosen = selected(g, stratum, allowed, filter);
    let allowed = &chosen;
    if allowed.derivational.is_empty() && allowed.inflectional.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut found_roots = Vec::new();
    let mut seen: HashSet<WordKey> = HashSet::default();
    let mut unchanged: HashSet<WordKey> = HashSet::default();
    let mut frontier = vec![Word::new(nh_shape.clone(), stratum)];
    for _level in 0..MAX_AFFIXES {
        let Some(next) = unapply_level(g, ctx, &frontier, allowed, &mut seen, &mut unchanged)
        else {
            return Vec::new();
        };
        for w in &next {
            if template_order_holds(g, stratum, allowed, filter, w) {
                found_roots.extend(readings_of(g, rule, stratum, w, filter, &mut out));
            }
        }
        if next.is_empty() {
            return out;
        }
        frontier = next;
    }
    // The bound: is there a reading with one more application? Only one that repeats a root already found AND holds a step that left the shape alone (a null affix) is no loss.
    let Some(beyond) = unapply_level(g, ctx, &frontier, allowed, &mut seen, &mut unchanged) else {
        return out;
    };
    let mut probe = Vec::new();
    if beyond.iter().any(|w| {
        let null_step = unchanged.contains(&w.dedup_key());
        template_order_holds(g, stratum, allowed, filter, w)
            && readings_of(g, rule, stratum, w, filter, &mut probe)
                .iter()
                .any(|root| !null_step || !found_roots.contains(root))
    }) {
        pg_fst::work::note_depth_capped();
    }
    out
}
