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
};
use pg_shape::Shape;
use rustc_hash::FxHashSet as HashSet;

use super::{analyze_stats, lexicon_non_head_word};
use crate::stratum::NonHeadRootFilter;
use crate::word::{ResolvedRoot, Word, WordKey};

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

/// The rules `rule`'s options let a non-head of `stratum` take, with the non-final templates whose slots hold the inflectional ones.
struct Allowed {
    derivational: Vec<MRuleId>,
    inflectional: Vec<MRuleId>,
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

/// One template accepts the inflectional rules of `outer_to_inner` (a trail, outermost first): every one sits in a slot of it, the slots rise in the order synthesis applies them, and no required slot is left empty.
fn one_template_accepts(g: &Grammar, stratum: StratumId, inflectional: &[MRuleId]) -> bool {
    if inflectional.is_empty() {
        return true;
    }
    // Synthesis applies the innermost unapplication first, so the slots must rise along the reversed trail.
    let synthesis_order: Vec<MRuleId> = inflectional.iter().rev().copied().collect();
    g.strata[stratum.0 as usize].templates.iter().any(|&tid| {
        let template = &g.templates[tid.0 as usize];
        if template.is_final {
            return false;
        }
        let slots_of = |id: MRuleId| -> Vec<usize> {
            template
                .slots
                .iter()
                .enumerate()
                .filter(|(_, slot)| slot.rules.contains(&id))
                .map(|(i, _)| i)
                .collect()
        };
        let options: Vec<Vec<usize>> = synthesis_order.iter().map(|&id| slots_of(id)).collect();
        if options.iter().any(Vec::is_empty) {
            return false;
        }
        // A required slot nothing fills would leave the template unsatisfied in synthesis, so the filled slots must cover them.
        let mut cover = |chosen: &[usize]| {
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
            cover: &mut dyn FnMut(&[usize]) -> bool,
        ) -> bool {
            let Some(slots) = options.get(at) else {
                return cover(chosen);
            };
            for &slot in slots {
                if floor.is_some_and(|f| slot <= f) {
                    continue;
                }
                chosen.push(slot);
                if any_cover(options, at + 1, Some(slot), chosen, cover) {
                    return true;
                }
                chosen.pop();
            }
            false
        }
        any_cover(&options, 0, None, &mut Vec::new(), &mut cover)
    })
}

/// Whether the inflectional rules `w` unapplied sit in one non-final template in slot order with its required slots filled.
fn template_order_holds(g: &Grammar, stratum: StratumId, allowed: &Allowed, w: &Word) -> bool {
    let inflectional: Vec<MRuleId> = w
        .trail
        .rules()
        .into_iter()
        .flatten()
        .filter(|id| allowed.inflectional.contains(id))
        .collect();
    one_template_accepts(g, stratum, &inflectional)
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
    frontier: &[Word],
    allowed: &Allowed,
    seen: &mut HashSet<WordKey>,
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
            for mut o in analyze_stats(g, w, def, None, false) {
                let selected = o.analysis_allomorph.take();
                o.trail.push(Some(id), selected);
                o.mrule_app_index = o.trail.len() as i32 - 1;
                if seen.insert(o.dedup_key()) {
                    next.push(o);
                }
            }
        }
    }
    Some(next)
}

/// Each root `filter` finds for `w`'s shape, as a non-head word carrying `w`'s trail; whether there was one.
fn readings_of(
    g: &Grammar,
    stratum: StratumId,
    w: &Word,
    filter: NonHeadRootFilter,
    out: &mut Vec<Word>,
) -> bool {
    let mut found_any = false;
    for root in filter.search(stratum, &w.shape, None) {
        let ResolvedRoot::Grammar(allo_id, le_id) = root else {
            continue;
        };
        let entry = &g.entries[le_id.0 as usize];
        let Some(allo) = entry.allomorphs.iter().find(|a| a.id == allo_id) else {
            continue;
        };
        found_any = true;
        out.push(non_head_with_trail(g, entry, allo_id, allo, w));
    }
    found_any
}

/// The non-head words `rule` lets the split `nh_shape` have beyond a bare root: root readings of shapes reached by 1 to `MAX_AFFIXES` unapplications. Empty when none. Notes the word as capped when a further unapplication would still have found a root.
pub(super) fn resolve_affixed_non_head(
    g: &Grammar,
    rule: &CompoundingRuleDef,
    stratum: StratumId,
    nh_shape: &Shape,
    filter: NonHeadRootFilter,
) -> Vec<Word> {
    ENTRIES.with(|c| c.set(c.get() + 1));
    let allowed = allowed(g, rule, stratum);
    if allowed.derivational.is_empty() && allowed.inflectional.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut seen: HashSet<WordKey> = HashSet::default();
    let mut frontier = vec![Word::new(nh_shape.clone(), stratum)];
    for _level in 0..MAX_AFFIXES {
        let Some(next) = unapply_level(g, &frontier, &allowed, &mut seen) else {
            return Vec::new();
        };
        for w in &next {
            if template_order_holds(g, stratum, &allowed, w) {
                readings_of(g, stratum, w, filter, &mut out);
            }
        }
        if next.is_empty() {
            return out;
        }
        frontier = next;
    }
    // The bound: would one more application still find a root?
    let Some(beyond) = unapply_level(g, &frontier, &allowed, &mut seen) else {
        return out;
    };
    let mut probe = Vec::new();
    if beyond.iter().any(|w| {
        template_order_holds(g, stratum, &allowed, w)
            && readings_of(g, stratum, w, filter, &mut probe)
    }) {
        pg_fst::work::note_depth_capped();
    }
    out
}
