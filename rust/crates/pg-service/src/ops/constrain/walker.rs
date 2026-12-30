//! Morphosyntactic and template state walker backing `constrain` (`phonologyChecked: false`).

use std::collections::{HashMap, HashSet, VecDeque};

use pg_featstruct::{
    is_unifiable, priority_union, subsumes, unify, FeatId, FeatureStruct, FeatureValue, FsId,
};
use pg_grammar::model::{
    CoOccurrenceAdjacency, Grammar, MRuleId, MorphRuleDef, MorphRuleOrder, MorphemeId,
    MorphemeInfo, MprSet, StemNameId, StratumId, TemplateSlotZone,
};
use pg_grammar::trace_identity::TraceRuleIdentities;
use pg_rules::validity::candidate_morpheme_co_occurrence_ok;
use pg_snapshot::FwClass;

use crate::bounds::Bounds;
use crate::envelope::ErrorBody;
use crate::ops::templates::{affix_kind, clean_text, constraint, PosEntry};
use crate::StopReason;

const MAX_ACTIVE_STATES: usize = 256;
const PENDING_TEMPLATE_PREFIX_MAX_STATES: usize = 64;

pub(super) type SlotRef = (usize, usize);
pub(super) type RulePlacement = (MRuleId, Option<SlotPlacement>);

/// Resolved rule placement metadata cached for the duration of one `constrain` request.
#[derive(Clone, Debug)]
pub(super) struct SlotPlacement {
    pub(super) template_idx: usize,
    pub(super) slot_idx: usize,
    pub(super) zone: TemplateSlotZone,
}

/// Precomputed immutable grammar indices reused across `constrain` requests for one loaded grammar.
pub(crate) struct ConstrainGrammarCache {
    pub(super) identities: TraceRuleIdentities,
    pub(super) key_to_rule: HashMap<String, MRuleId>,
    rule_strata: HashMap<u32, usize>,
    rule_slot_placements: HashMap<u32, Vec<SlotPlacement>>,
    rule_is_prefix: HashMap<u32, bool>,
    first_sense_by_entry_msa: HashMap<String, HashMap<String, (String, Option<String>)>>,
}

impl ConstrainGrammarCache {
    pub(crate) fn build(grammar: &Grammar) -> Self {
        let identities = TraceRuleIdentities::build(grammar);
        let mut key_to_rule = HashMap::with_capacity(grammar.mrules.len());
        let mut rule_strata: HashMap<u32, usize> = HashMap::new();
        let mut rule_slot_placements: HashMap<u32, Vec<SlotPlacement>> = HashMap::new();
        let mut rule_is_prefix: HashMap<u32, bool> = HashMap::new();

        for (s_idx, stratum) in grammar.strata.iter().enumerate() {
            for &mrid in &stratum.mrules {
                rule_strata.entry(mrid.0).or_insert(s_idx);
            }
            for &tid in &stratum.templates {
                if let Some(tmpl) = grammar.templates.get(tid.0 as usize) {
                    for (slot_idx, slot) in tmpl.slots.iter().enumerate() {
                        for &mrid in &slot.rules {
                            rule_strata.entry(mrid.0).or_insert(s_idx);
                            rule_slot_placements
                                .entry(mrid.0)
                                .or_default()
                                .push(SlotPlacement {
                                    template_idx: tid.0 as usize,
                                    slot_idx,
                                    zone: slot.zone,
                                });
                        }
                    }
                }
            }
        }

        // Also record template slots not listed directly on a stratum (defensive for synthetic XML).
        for (t_idx, tmpl) in grammar.templates.iter().enumerate() {
            for (slot_idx, slot) in tmpl.slots.iter().enumerate() {
                for &mrid in &slot.rules {
                    let entry = rule_slot_placements.entry(mrid.0).or_default();
                    if !entry
                        .iter()
                        .any(|p| p.template_idx == t_idx && p.slot_idx == slot_idx)
                    {
                        let s_idx = rule_strata
                            .get(&mrid.0)
                            .copied()
                            .or_else(|| {
                                grammar.mrules.get(mrid.0 as usize).and_then(|def| {
                                    def.morpheme()
                                        .and_then(|m| grammar.morphemes.get(m.0 as usize))
                                        .map(|info| info.stratum.0 as usize)
                                })
                            })
                            .unwrap_or(0);
                        rule_strata.entry(mrid.0).or_insert(s_idx);
                        entry.push(SlotPlacement {
                            template_idx: t_idx,
                            slot_idx,
                            zone: slot.zone,
                        });
                    }
                }
            }
        }

        for (idx, def) in grammar.mrules.iter().enumerate() {
            let mrid = MRuleId(idx as u32);
            let key = identities.morph_rule(mrid).key.clone();
            key_to_rule.insert(key, mrid);
            if let Some(m) = def.morpheme() {
                if let Some(info) = grammar.morphemes.get(m.0 as usize) {
                    rule_strata.entry(mrid.0).or_insert(info.stratum.0 as usize);
                }
            }
            let is_prefix = match def {
                MorphRuleDef::Compounding(_) => false,
                MorphRuleDef::AffixProcess(d) => {
                    let from_slot = rule_slot_placements
                        .get(&mrid.0)
                        .is_some_and(|ps| ps.iter().any(|p| p.zone == TemplateSlotZone::Prefix));
                    from_slot || affix_kind(grammar, &d.allomorphs).as_deref() == Some("prefix")
                }
                MorphRuleDef::Realizational(d) => {
                    let from_slot = rule_slot_placements
                        .get(&mrid.0)
                        .is_some_and(|ps| ps.iter().any(|p| p.zone == TemplateSlotZone::Prefix));
                    from_slot || affix_kind(grammar, &d.allomorphs).as_deref() == Some("prefix")
                }
            };
            rule_is_prefix.insert(mrid.0, is_prefix);
        }

        // Preserve BTreeMap iteration order so the first matching sense wins identically to a linear scan.
        let mut first_sense_by_entry_msa: HashMap<
            String,
            HashMap<String, (String, Option<String>)>,
        > = HashMap::new();
        for (sense_guid, (entry_guid, msa_guid)) in &grammar.sense_msas {
            let rep = grammar.representative_msa(msa_guid);
            first_sense_by_entry_msa
                .entry(entry_guid.clone())
                .or_default()
                .entry(rep.to_string())
                .or_insert_with(|| {
                    (
                        sense_guid.clone(),
                        clean_text(grammar.sense_gloss(sense_guid)),
                    )
                });
        }

        Self {
            identities,
            key_to_rule,
            rule_strata,
            rule_slot_placements,
            rule_is_prefix,
            first_sense_by_entry_msa,
        }
    }

    pub(super) fn first_sense_and_gloss(
        &self,
        info: &MorphemeInfo,
    ) -> (Option<String>, Option<String>) {
        if let (Some(owner), Some(msa)) = (info.owner.as_ref(), info.source_msa_guid.as_deref()) {
            if let Some((sense_guid, gloss)) = self
                .first_sense_by_entry_msa
                .get(owner.entry_guid.as_str())
                .and_then(|by_msa| by_msa.get(msa))
            {
                return (Some(sense_guid.clone()), gloss.clone());
            }
        }
        (None, clean_text(info.gloss.as_deref()))
    }
}

pub(super) struct GrammarIndex<'a> {
    pub(super) grammar: &'a Grammar,
    pub(super) cache: &'a ConstrainGrammarCache,
}

impl<'a> GrammarIndex<'a> {
    pub(super) fn new(grammar: &'a Grammar, cache: &'a ConstrainGrammarCache) -> Self {
        Self { grammar, cache }
    }

    pub(super) fn rule_is_prefix(&self, mrid: MRuleId) -> bool {
        self.cache
            .rule_is_prefix
            .get(&mrid.0)
            .copied()
            .unwrap_or(false)
    }

    pub(super) fn rule_stratum(&self, mrid: MRuleId) -> Option<usize> {
        self.cache.rule_strata.get(&mrid.0).copied()
    }

    pub(super) fn rule_in_any_slot(&self, mrid: MRuleId) -> bool {
        match self.grammar.mrules.get(mrid.0 as usize) {
            Some(MorphRuleDef::AffixProcess(d)) if d.is_template_rule => true,
            _ => self.cache.rule_slot_placements.contains_key(&mrid.0),
        }
    }

    pub(super) fn is_synthetic_null_affix(&self, info: &MorphemeInfo) -> bool {
        info.source_infl_type_guid.is_some() && info.source_msa_guid.is_none()
    }

    pub(super) fn is_derivational_or_non_template(&self, mrid: MRuleId) -> bool {
        let Some(def) = self.grammar.mrules.get(mrid.0 as usize) else {
            return false;
        };
        let Some(morpheme) = def.morpheme() else {
            return false;
        };
        let Some(info) = self.grammar.morphemes.get(morpheme.0 as usize) else {
            return false;
        };
        if info.source_msa_class == Some(FwClass::MoDerivAffMsa) {
            return true;
        }
        !self.rule_in_any_slot(mrid)
    }

    pub(super) fn rule_allowed_by_flags(
        &self,
        mrid: MRuleId,
        include_derivation: bool,
        include_compounding: bool,
    ) -> bool {
        match self.grammar.mrules.get(mrid.0 as usize) {
            Some(MorphRuleDef::Compounding(_)) => include_compounding,
            Some(MorphRuleDef::AffixProcess(_) | MorphRuleDef::Realizational(_)) => {
                if self.is_derivational_or_non_template(mrid) {
                    include_derivation
                } else {
                    true
                }
            }
            None => false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct ActiveTemplate {
    pub(super) template_idx: usize,
    pub(super) next_slot: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct WalkState {
    pub(super) stratum: usize,
    pub(super) syn_fs: FeatureStruct,
    pub(super) mpr: MprSet,
    pub(super) stem_name: Option<StemNameId>,
    pub(super) root_partial: bool,
    pub(super) word_partial: bool,
    pub(super) root_is_bound: bool,
    pub(super) is_last_applied_rule_final: Option<bool>,
    pub(super) active_template: Option<ActiveTemplate>,
    pub(super) obligatory_features: Vec<FeatId>,
    pub(super) required_allomorph_fs: Vec<FsId>,
    /// Applied morphemes (prefix morphemes prepended in surface order, non-prefixes appended).
    pub(super) applied_morphemes: Vec<(MorphemeId, bool)>,
    pub(super) rule_counts: Vec<(u32, u16)>,
    pub(super) stratum_linear_cursor: Option<usize>,
    pub(super) has_compounded: bool,
    pub(super) has_root: bool,
}

impl WalkState {
    pub(super) fn from_root(
        stratum: usize,
        syn_fs: FeatureStruct,
        mpr: MprSet,
        stem_name: Option<StemNameId>,
        root_partial: bool,
    ) -> Self {
        Self {
            stratum,
            syn_fs,
            mpr,
            stem_name,
            root_partial,
            word_partial: root_partial,
            root_is_bound: false,
            is_last_applied_rule_final: None,
            active_template: None,
            obligatory_features: Vec::new(),
            required_allomorph_fs: Vec::new(),
            applied_morphemes: Vec::new(),
            rule_counts: Vec::new(),
            stratum_linear_cursor: None,
            has_compounded: false,
            has_root: true,
        }
    }

    pub(super) fn with_root_morpheme(mut self, morpheme: MorphemeId) -> Self {
        self.applied_morphemes.push((morpheme, false));
        self
    }

    pub(super) fn with_root_bound(mut self, is_bound: bool) -> Self {
        self.root_is_bound = is_bound;
        self
    }

    fn count_of(&self, mrid: MRuleId) -> u16 {
        self.rule_counts
            .iter()
            .find_map(|&(id, c)| (id == mrid.0).then_some(c))
            .unwrap_or(0)
    }

    fn inc_count(&mut self, mrid: MRuleId) {
        if let Some((_, c)) = self.rule_counts.iter_mut().find(|(id, _)| *id == mrid.0) {
            *c = c.saturating_add(1);
        } else {
            self.rule_counts.push((mrid.0, 1));
            self.rule_counts.sort_unstable_by_key(|&(id, _)| id);
        }
    }

    fn push_morpheme(&mut self, morpheme: MorphemeId, is_prefix: bool) {
        self.applied_morphemes.push((morpheme, is_prefix));
    }

    pub(super) fn record_obligatory_features(&mut self, feats: &[FeatId]) {
        if feats.is_empty() {
            return;
        }
        self.obligatory_features.extend_from_slice(feats);
        self.obligatory_features.sort_unstable_by_key(|f| f.0);
        self.obligatory_features.dedup();
    }

    fn record_required_allomorph_fs(&mut self, grammar: &Grammar, fs_id: FsId) {
        if !grammar.fs_interner.get(fs_id).is_empty()
            && !self.required_allomorph_fs.contains(&fs_id)
        {
            self.required_allomorph_fs.push(fs_id);
            self.required_allomorph_fs.sort_unstable_by_key(|f| f.0);
        }
    }

    fn surface_morpheme_ids(&self) -> Vec<MorphemeId> {
        let mut prefixes: Vec<MorphemeId> = self
            .applied_morphemes
            .iter()
            .filter_map(|&(m, is_pre)| is_pre.then_some(m))
            .collect();
        prefixes.reverse();
        prefixes.extend(
            self.applied_morphemes
                .iter()
                .filter_map(|&(m, is_pre)| (!is_pre).then_some(m)),
        );
        prefixes
    }
}

fn contains_feature(fs: &FeatureStruct, feat: FeatId) -> bool {
    if fs.get(feat).is_some() {
        return true;
    }
    fs.entries().iter().any(|(_, v)| match v {
        FeatureValue::Complex(inner) => contains_feature(inner, feat),
        FeatureValue::Symbolic(_) => false,
    })
}

pub(super) fn has_anywhere_exclude_conflict(grammar: &Grammar, morphemes: &[MorphemeId]) -> bool {
    for (i, &m) in morphemes.iter().enumerate() {
        let Some(info) = grammar.morphemes.get(m.0 as usize) else {
            continue;
        };
        for rule in &info.co_occurrence {
            if !rule.require && rule.adjacency == CoOccurrenceAdjacency::Anywhere {
                let mut pool: Vec<MorphemeId> = morphemes
                    .iter()
                    .enumerate()
                    .filter_map(|(j, &id)| (j != i).then_some(id))
                    .collect();
                let all_others_present = rule.others.iter().all(|target| {
                    if let Some(pos) = pool.iter().position(|x| x == target) {
                        pool.remove(pos);
                        true
                    } else {
                        false
                    }
                });
                if all_others_present {
                    return true;
                }
            }
        }
    }
    false
}

fn rule_is_clitic(grammar: &Grammar, def: &MorphRuleDef) -> bool {
    matches!(def, MorphRuleDef::AffixProcess(d) if grammar.affix_rule_is_clitic(d))
}

fn final_template_prohibits(template_gated: bool, state: &WalkState, rule_partial: bool) -> bool {
    template_gated
        && matches!(state.is_last_applied_rule_final, Some(true))
        && !state.word_partial
        && !rule_partial
}

fn non_final_template_prohibits(
    template_gated: bool,
    state: &WalkState,
    rule_partial: bool,
) -> bool {
    template_gated
        && matches!(state.is_last_applied_rule_final, Some(false))
        && !state.word_partial
        && rule_partial
}

fn remaining_slots_optional(grammar: &Grammar, tmpl_idx: usize, from_slot: usize) -> bool {
    grammar
        .templates
        .get(tmpl_idx)
        .is_some_and(|t| t.slots.iter().skip(from_slot).all(|s| s.optional))
}

fn stratum_blocks_empty_passthrough(grammar: &Grammar, state: &WalkState) -> bool {
    if state.root_partial || state.is_last_applied_rule_final.is_some() {
        return false;
    }
    let Some(sd) = grammar.strata.get(state.stratum) else {
        return false;
    };
    let mut saw_applicable = false;
    for &tid in &sd.templates {
        let Some(tmpl) = grammar.templates.get(tid.0 as usize) else {
            continue;
        };
        let req = grammar.fs_interner.get(tmpl.required_syn_fs);
        if is_unifiable(&state.syn_fs, req) {
            saw_applicable = true;
            if tmpl.slots.iter().all(|s| s.optional) {
                return false;
            }
        }
    }
    saw_applicable
}

pub(super) fn state_can_end(grammar: &Grammar, state: &WalkState) -> bool {
    if !state.has_root {
        return false;
    }
    if state.root_is_bound && !state.has_compounded && state.rule_counts.is_empty() {
        return false;
    }
    if let Some(at) = &state.active_template {
        if !remaining_slots_optional(grammar, at.template_idx, at.next_slot) {
            return false;
        }
        if let Some(tmpl) = grammar.templates.get(at.template_idx) {
            if !tmpl.is_final && !state.word_partial {
                return false;
            }
        }
    } else {
        if state.is_last_applied_rule_final == Some(false) {
            return false;
        }
        if stratum_blocks_empty_passthrough(grammar, state) {
            return false;
        }
    }
    if state
        .obligatory_features
        .iter()
        .any(|&feat| !contains_feature(&state.syn_fs, feat))
    {
        return false;
    }
    if state
        .required_allomorph_fs
        .iter()
        .any(|&fs_id| !subsumes(grammar.fs_interner.get(fs_id), &state.syn_fs))
    {
        return false;
    }
    let morphemes = state.surface_morpheme_ids();
    if !candidate_morpheme_co_occurrence_ok(grammar, &morphemes) {
        return false;
    }
    true
}

fn close_active_template(grammar: &Grammar, state: &WalkState) -> Option<WalkState> {
    let at = state.active_template.as_ref()?;
    if !remaining_slots_optional(grammar, at.template_idx, at.next_slot) {
        return None;
    }
    let tmpl = grammar.templates.get(at.template_idx)?;
    let mut next = state.clone();
    next.active_template = None;
    next.is_last_applied_rule_final = Some(next.word_partial || tmpl.is_final);
    Some(next)
}

/// Closes any satisfiable active template and yields reachable states at `state.stratum` and outer strata.
pub(super) fn stratum_entries(grammar: &Grammar, state: &WalkState) -> Vec<WalkState> {
    let mut base = Vec::new();
    base.push(state.clone());
    if let Some(closed) = close_active_template(grammar, state) {
        base.push(closed);
    }

    let mut out = Vec::new();
    for s in base {
        let can_exit_current =
            s.active_template.is_none() && !stratum_blocks_empty_passthrough(grammar, &s);
        out.push(s.clone());
        if !can_exit_current {
            continue;
        }
        let mut carried = s;
        while carried.stratum + 1 < grammar.strata.len() {
            let exiting = carried.stratum;
            let blocking = grammar.is_blocking_stratum(StratumId(exiting as u8), |_| true);
            // Matches `pg-rules/src/stratum.rs:732`: a blocking stratum rejects `is_last_applied_rule_final == Some(false)`.
            if blocking && carried.is_last_applied_rule_final == Some(false) {
                break;
            }
            carried.stratum = exiting + 1;
            carried.stratum_linear_cursor = None;
            if blocking {
                carried.is_last_applied_rule_final = None;
            }
            out.push(carried.clone());
            if stratum_blocks_empty_passthrough(grammar, &carried) {
                break;
            }
        }
    }
    dedup_states(out)
}

pub(super) fn dedup_states(states: Vec<WalkState>) -> Vec<WalkState> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for st in states {
        if out.len() >= MAX_ACTIVE_STATES {
            break;
        }
        if seen.insert(st.clone()) {
            out.push(st);
        }
    }
    out
}

#[derive(Clone, Debug)]
pub(super) struct CandidateTransition {
    pub(super) mrid: MRuleId,
    pub(super) slot_placement: Option<SlotPlacement>,
    pub(super) next_state: WalkState,
}

pub(super) fn apply_rule_to_state(
    idx: &GrammarIndex<'_>,
    state: &WalkState,
    mrid: MRuleId,
    slot_placement: Option<&SlotPlacement>,
    include_derivation: bool,
    include_compounding: bool,
) -> Vec<CandidateTransition> {
    let g = idx.grammar;
    let Some(def) = g.mrules.get(mrid.0 as usize) else {
        return Vec::new();
    };
    if !idx.rule_allowed_by_flags(mrid, include_derivation, include_compounding) {
        return Vec::new();
    }
    let max_apps = def.max_apps();
    if state.count_of(mrid) >= max_apps {
        return Vec::new();
    }
    let in_template_slot = slot_placement.is_some();
    let is_clitic = rule_is_clitic(g, def);
    let template_gated = !in_template_slot && !is_clitic;

    match def {
        MorphRuleDef::AffixProcess(rule) => {
            if final_template_prohibits(template_gated, state, rule.is_partial())
                || non_final_template_prohibits(template_gated, state, rule.is_partial())
            {
                return Vec::new();
            }
            if rule
                .required_stem_name
                .is_some_and(|sn| Some(sn) != state.stem_name)
            {
                return Vec::new();
            }
            let req_fs = g.fs_interner.get(rule.required_syn_fs);
            let Some(unified) = unify(req_fs, &state.syn_fs) else {
                return Vec::new();
            };
            let new_syn = priority_union(&unified, g.fs_interner.get(rule.out_syn_fs));
            let is_prefix = idx.rule_is_prefix(mrid);

            let mut out = Vec::new();
            let mut next_morphemes = state.surface_morpheme_ids();
            if is_prefix {
                next_morphemes.insert(0, rule.morpheme);
            } else {
                next_morphemes.push(rule.morpheme);
            }
            if has_anywhere_exclude_conflict(g, &next_morphemes) {
                return Vec::new();
            }
            if rule.allomorphs.is_empty() {
                return Vec::new();
            }
            for allo in &rule.allomorphs {
                if !g.mpr_group_ok(&allo.required_mpr, &allo.excluded_mpr, &state.mpr) {
                    continue;
                }
                let mut next = state.clone();
                next.syn_fs = new_syn.clone();
                next.mpr = g.mpr_add_output(&state.mpr, &allo.out_mpr);
                // Matches `pg-rules/src/morph/synthesis_process.rs:309-314`: partial is sticky; non-partial clears final flag.
                if !is_clitic {
                    if rule.is_partial() {
                        next.word_partial = true;
                    } else {
                        next.is_last_applied_rule_final = None;
                    }
                }
                next.record_obligatory_features(&rule.obligatory_features);
                next.record_required_allomorph_fs(g, allo.required_syn_fs);
                next.push_morpheme(rule.morpheme, is_prefix);
                next.inc_count(mrid);
                if let Some(sp) = slot_placement {
                    next.active_template = Some(ActiveTemplate {
                        template_idx: sp.template_idx,
                        next_slot: sp.slot_idx + 1,
                    });
                }
                out.push(CandidateTransition {
                    mrid,
                    slot_placement: slot_placement.cloned(),
                    next_state: next,
                });
            }
            out
        }
        MorphRuleDef::Realizational(rule) => {
            // `synth_realizational` does not gate on `final_template_prohibits`.
            let req_fs = g.fs_interner.get(rule.required_syn_fs);
            let Some(unified) = unify(req_fs, &state.syn_fs) else {
                return Vec::new();
            };
            let real_fs = g.fs_interner.get(rule.real_fs);
            let new_syn = priority_union(&unified, real_fs);
            let is_prefix = idx.rule_is_prefix(mrid);
            let mut next_morphemes = state.surface_morpheme_ids();
            if is_prefix {
                next_morphemes.insert(0, rule.morpheme);
            } else {
                next_morphemes.push(rule.morpheme);
            }
            if has_anywhere_exclude_conflict(g, &next_morphemes) {
                return Vec::new();
            }
            if rule.allomorphs.is_empty() {
                return Vec::new();
            }
            let mut out = Vec::new();
            for allo in &rule.allomorphs {
                if !g.mpr_group_ok(&allo.required_mpr, &allo.excluded_mpr, &state.mpr) {
                    continue;
                }
                let mut next = state.clone();
                next.syn_fs = new_syn.clone();
                next.record_required_allomorph_fs(g, allo.required_syn_fs);
                next.push_morpheme(rule.morpheme, is_prefix);
                next.inc_count(mrid);
                if let Some(sp) = slot_placement {
                    next.active_template = Some(ActiveTemplate {
                        template_idx: sp.template_idx,
                        next_slot: sp.slot_idx + 1,
                    });
                }
                out.push(CandidateTransition {
                    mrid,
                    slot_placement: slot_placement.cloned(),
                    next_state: next,
                });
            }
            out
        }
        MorphRuleDef::Compounding(rule) => {
            if final_template_prohibits(template_gated, state, false) {
                return Vec::new();
            }
            if !rule.head_prod_restrictions_mpr.compound_match(&state.mpr) {
                return Vec::new();
            }
            let head_req = g.fs_interner.get(rule.head_required_syn_fs);
            let Some(unified) = unify(head_req, &state.syn_fs) else {
                return Vec::new();
            };
            let new_syn = priority_union(&unified, g.fs_interner.get(rule.out_syn_fs));
            let mut out = Vec::new();
            if rule.subrules.is_empty() {
                let mut next = state.clone();
                next.syn_fs = new_syn;
                next.mpr = g.mpr_add_output(&state.mpr, &rule.output_prod_restrictions_mpr);
                next.record_obligatory_features(&rule.obligatory_features);
                next.is_last_applied_rule_final = None;
                next.has_compounded = true;
                next.inc_count(mrid);
                if let Some(sp) = slot_placement {
                    next.active_template = Some(ActiveTemplate {
                        template_idx: sp.template_idx,
                        next_slot: sp.slot_idx + 1,
                    });
                }
                out.push(CandidateTransition {
                    mrid,
                    slot_placement: slot_placement.cloned(),
                    next_state: next,
                });
            } else {
                for sr in &rule.subrules {
                    if !g.mpr_group_ok(&sr.required_mpr, &sr.excluded_mpr, &state.mpr) {
                        continue;
                    }
                    let mut next = state.clone();
                    next.syn_fs = new_syn.clone();
                    let after_sr = g.mpr_add_output(&state.mpr, &sr.out_mpr);
                    next.mpr = g.mpr_add_output(&after_sr, &rule.output_prod_restrictions_mpr);
                    next.record_obligatory_features(&rule.obligatory_features);
                    next.is_last_applied_rule_final = None;
                    next.has_compounded = true;
                    next.inc_count(mrid);
                    if let Some(sp) = slot_placement {
                        next.active_template = Some(ActiveTemplate {
                            template_idx: sp.template_idx,
                            next_slot: sp.slot_idx + 1,
                        });
                    }
                    out.push(CandidateTransition {
                        mrid,
                        slot_placement: slot_placement.cloned(),
                        next_state: next,
                    });
                }
            }
            out
        }
    }
}

/// Enumerate every legal single-step rule transition from `state` (within `state.stratum` and reachable outer strata).
pub(super) fn legal_transitions(
    idx: &GrammarIndex<'_>,
    state: &WalkState,
    include_derivation: bool,
    include_compounding: bool,
    surface_post_root_only: bool,
) -> (Vec<CandidateTransition>, Vec<SlotRef>) {
    let g = idx.grammar;
    let mut transitions = Vec::new();
    let mut reachable_slots = Vec::new();

    for st in stratum_entries(g, state) {
        if let Some(at) = &st.active_template {
            let Some(tmpl) = g.templates.get(at.template_idx) else {
                continue;
            };
            for slot_idx in at.next_slot..tmpl.slots.len() {
                let slot = &tmpl.slots[slot_idx];
                if surface_post_root_only && slot.zone == TemplateSlotZone::Prefix {
                    if !slot.optional {
                        break;
                    }
                    continue;
                }
                reachable_slots.push((at.template_idx, slot_idx));
                let sp = SlotPlacement {
                    template_idx: at.template_idx,
                    slot_idx,
                    zone: slot.zone,
                };
                for &mrid in &slot.rules {
                    transitions.extend(apply_rule_to_state(
                        idx,
                        &st,
                        mrid,
                        Some(&sp),
                        include_derivation,
                        include_compounding,
                    ));
                }
                if !slot.optional {
                    break;
                }
            }
            continue;
        }

        let Some(sd) = g.strata.get(st.stratum) else {
            continue;
        };

        let start_pos = match sd.mrule_order {
            MorphRuleOrder::Linear => st.stratum_linear_cursor.unwrap_or(0),
            MorphRuleOrder::Unordered => 0,
        };
        for (pos, &mrid) in sd.mrules.iter().enumerate().skip(start_pos) {
            if surface_post_root_only && idx.rule_is_prefix(mrid) {
                continue;
            }
            let mut next_ts = apply_rule_to_state(
                idx,
                &st,
                mrid,
                None,
                include_derivation,
                include_compounding,
            );
            if matches!(sd.mrule_order, MorphRuleOrder::Linear) {
                for t in &mut next_ts {
                    t.next_state.stratum_linear_cursor = Some(pos + 1);
                }
            }
            transitions.extend(next_ts);
        }

        // Templates are gated on `!root_partial` (not `!word_partial`), matching `pg-rules/src/stratum/synthesis.rs:272`.
        if !st.root_partial && st.is_last_applied_rule_final.is_none() {
            for &tid in &sd.templates {
                let Some(tmpl) = g.templates.get(tid.0 as usize) else {
                    continue;
                };
                if !is_unifiable(&st.syn_fs, g.fs_interner.get(tmpl.required_syn_fs)) {
                    continue;
                }
                for (slot_idx, slot) in tmpl.slots.iter().enumerate() {
                    if surface_post_root_only && slot.zone == TemplateSlotZone::Prefix {
                        if !slot.optional {
                            break;
                        }
                        continue;
                    }
                    reachable_slots.push((tid.0 as usize, slot_idx));
                    let sp = SlotPlacement {
                        template_idx: tid.0 as usize,
                        slot_idx,
                        zone: slot.zone,
                    };
                    for &mrid in &slot.rules {
                        transitions.extend(apply_rule_to_state(
                            idx,
                            &st,
                            mrid,
                            Some(&sp),
                            include_derivation,
                            include_compounding,
                        ));
                    }
                    if !slot.optional {
                        break;
                    }
                }
            }
        }
    }

    (transitions, reachable_slots)
}

/// Apply `mrid` across `states`, returning deduplicated successors or `Ok(None)` when illegal at every state.
pub(super) fn step_rule(
    idx: &GrammarIndex<'_>,
    states: &[WalkState],
    mrid: MRuleId,
    include_derivation: bool,
    include_compounding: bool,
    bounds: &Bounds,
    work: &mut usize,
) -> Result<Option<Vec<WalkState>>, StopReason> {
    let mut next_states = Vec::new();
    for st in states {
        *work += 1;
        if let Some(reason) = bounds.stop_now(*work) {
            return Err(reason);
        }
        let (ts, _) = legal_transitions(idx, st, include_derivation, include_compounding, false);
        for t in ts {
            if t.mrid == mrid {
                next_states.push(t.next_state);
            }
        }
    }
    let next_states = dedup_states(next_states);
    if next_states.is_empty() {
        Ok(None)
    } else {
        Ok(Some(next_states))
    }
}

/// Apply `seq` step by step across `initial`, returning `Ok(None)` when any step produces no successors.
pub(super) fn run_sequence(
    idx: &GrammarIndex<'_>,
    initial: &[WalkState],
    seq: &[MRuleId],
    include_derivation: bool,
    include_compounding: bool,
    bounds: &Bounds,
    work: &mut usize,
) -> Result<Option<Vec<WalkState>>, StopReason> {
    let mut states = initial.to_vec();
    for &mrid in seq {
        match step_rule(
            idx,
            &states,
            mrid,
            include_derivation,
            include_compounding,
            bounds,
            work,
        )? {
            Some(next) => states = next,
            None => return Ok(None),
        }
    }
    Ok(Some(states))
}

pub(super) struct PendingTemplateStates {
    pub(super) states: Vec<WalkState>,
    pub(super) capped: bool,
}

fn template_prefixes_match_structurally(
    tmpl: &pg_grammar::model::AffixTemplateDef,
    first_prefix_slot: usize,
    prefixes_rev: &[MRuleId],
) -> bool {
    let mut cursors: Vec<usize> = vec![first_prefix_slot];
    for &mrid in prefixes_rev {
        let mut next_cursors = Vec::new();
        for cursor in cursors {
            for (slot_idx, slot) in tmpl.slots.iter().enumerate().skip(cursor) {
                if slot.zone != TemplateSlotZone::Prefix {
                    break;
                }
                if slot.rules.contains(&mrid) && !next_cursors.contains(&(slot_idx + 1)) {
                    next_cursors.push(slot_idx + 1);
                }
                if !slot.optional {
                    break;
                }
            }
        }
        if next_cursors.is_empty() {
            return false;
        }
        cursors = next_cursors;
    }
    true
}

fn prefix_slots_are_reachable_without_more_suffixes(
    tmpl: &pg_grammar::model::AffixTemplateDef,
    from_slot: usize,
    first_prefix_slot: usize,
) -> bool {
    tmpl.slots[from_slot..first_prefix_slot]
        .iter()
        .all(|s| s.zone == TemplateSlotZone::Prefix || s.optional)
}

#[allow(clippy::too_many_arguments)]
fn template_prefixes_apply(
    idx: &GrammarIndex<'_>,
    state: &WalkState,
    t_idx: usize,
    first_prefix_slot: usize,
    prefixes_rev: &[MRuleId],
    include_derivation: bool,
    include_compounding: bool,
    bounds: &Bounds,
    work: &mut usize,
) -> Result<(bool, bool), StopReason> {
    let tmpl = &idx.grammar.templates[t_idx];
    let mut cur: Vec<(WalkState, usize)> = vec![(state.clone(), first_prefix_slot)];
    let mut capped = false;
    for &mrid in prefixes_rev {
        let mut next_cur = Vec::new();
        let mut seen: HashSet<(WalkState, usize)> = HashSet::new();
        for (cur_st, cursor) in &cur {
            *work += 1;
            if let Some(reason) = bounds.stop_now(*work) {
                return Err(reason);
            }
            for (slot_idx, slot) in tmpl.slots.iter().enumerate().skip(*cursor) {
                if slot.zone != TemplateSlotZone::Prefix {
                    break;
                }
                if slot.rules.contains(&mrid) {
                    let sp = SlotPlacement {
                        template_idx: t_idx,
                        slot_idx,
                        zone: slot.zone,
                    };
                    for t in apply_rule_to_state(
                        idx,
                        cur_st,
                        mrid,
                        Some(&sp),
                        include_derivation,
                        include_compounding,
                    ) {
                        let key = (t.next_state, slot_idx + 1);
                        if seen.contains(&key) {
                            continue;
                        }
                        if next_cur.len() >= PENDING_TEMPLATE_PREFIX_MAX_STATES {
                            capped = true;
                            break;
                        }
                        seen.insert(key.clone());
                        next_cur.push(key);
                    }
                }
                if capped || !slot.optional {
                    break;
                }
            }
            if capped {
                break;
            }
        }
        if next_cur.is_empty() {
            return Ok((false, capped));
        }
        cur = next_cur;
    }
    Ok((true, capped))
}

#[allow(clippy::too_many_arguments)]
fn template_can_enable_prefixes(
    idx: &GrammarIndex<'_>,
    state: &WalkState,
    t_idx: usize,
    start_slot: usize,
    first_prefix_slot: usize,
    prefixes_rev: &[MRuleId],
    include_derivation: bool,
    include_compounding: bool,
    bounds: &Bounds,
    work: &mut usize,
) -> Result<(bool, bool), StopReason> {
    let tmpl = &idx.grammar.templates[t_idx];
    if !template_prefixes_match_structurally(tmpl, first_prefix_slot, prefixes_rev) {
        return Ok((false, false));
    }
    let mut capped = false;
    // Fast path only when no mandatory non-prefix slot stands between `start_slot` and `first_prefix_slot`.
    if prefix_slots_are_reachable_without_more_suffixes(tmpl, start_slot, first_prefix_slot) {
        let (matched, apply_capped) = template_prefixes_apply(
            idx,
            state,
            t_idx,
            first_prefix_slot,
            prefixes_rev,
            include_derivation,
            include_compounding,
            bounds,
            work,
        )?;
        capped |= apply_capped;
        if matched {
            return Ok((true, capped));
        }
        if apply_capped {
            return Ok((true, true));
        }
    }

    // Fallback: traverse pending non-prefix slots inside this template before checking `prefixes_rev`.
    let mut visited: HashSet<WalkState> = HashSet::new();
    let mut queue: VecDeque<(WalkState, usize)> = VecDeque::new();
    visited.insert(state.clone());
    queue.push_back((state.clone(), start_slot));
    while let Some((cur, cur_slot)) = queue.pop_front() {
        if cur_slot >= first_prefix_slot {
            continue;
        }
        for slot_idx in cur_slot..first_prefix_slot {
            let slot = &tmpl.slots[slot_idx];
            if slot.zone == TemplateSlotZone::Prefix {
                break;
            }
            let sp = SlotPlacement {
                template_idx: t_idx,
                slot_idx,
                zone: slot.zone,
            };
            for &mrid in &slot.rules {
                *work += 1;
                if let Some(reason) = bounds.stop_now(*work) {
                    return Err(reason);
                }
                for t in apply_rule_to_state(
                    idx,
                    &cur,
                    mrid,
                    Some(&sp),
                    include_derivation,
                    include_compounding,
                ) {
                    if prefix_slots_are_reachable_without_more_suffixes(
                        tmpl,
                        slot_idx + 1,
                        first_prefix_slot,
                    ) {
                        let (matched, apply_capped) = template_prefixes_apply(
                            idx,
                            &t.next_state,
                            t_idx,
                            first_prefix_slot,
                            prefixes_rev,
                            include_derivation,
                            include_compounding,
                            bounds,
                            work,
                        )?;
                        capped |= apply_capped;
                        if matched {
                            return Ok((true, capped));
                        }
                        if apply_capped {
                            return Ok((true, true));
                        }
                    }
                    if visited.contains(&t.next_state) {
                        continue;
                    }
                    if visited.len() >= PENDING_TEMPLATE_PREFIX_MAX_STATES {
                        return Ok((true, true));
                    }
                    visited.insert(t.next_state.clone());
                    queue.push_back((t.next_state, slot_idx + 1));
                }
            }
            if !slot.optional {
                break;
            }
        }
    }
    Ok((false, capped))
}

/// Returns pre-prefix template states whose remaining non-prefix slots precede `prefixes_rev` (works both before entering and inside a template's suffix zone).
#[allow(clippy::too_many_arguments)]
pub(super) fn run_surface_prefix_before_template_suffix_with_cap(
    idx: &GrammarIndex<'_>,
    initial: &[WalkState],
    prefixes_rev: &[MRuleId],
    include_derivation: bool,
    include_compounding: bool,
    bounds: &Bounds,
    work: &mut usize,
) -> Result<PendingTemplateStates, StopReason> {
    let g = idx.grammar;
    let mut final_states = Vec::new();
    let mut capped = false;

    for init in initial {
        for st in stratum_entries(g, init) {
            if let Some(at) = &st.active_template {
                let t_idx = at.template_idx;
                let Some(tmpl) = g.templates.get(t_idx) else {
                    continue;
                };
                let Some(first_prefix_slot) = tmpl
                    .slots
                    .iter()
                    .position(|s| s.zone == TemplateSlotZone::Prefix)
                else {
                    continue;
                };
                if at.next_slot >= first_prefix_slot {
                    continue;
                }
                let has_non_prefix = tmpl.slots[at.next_slot..first_prefix_slot]
                    .iter()
                    .any(|s| s.zone != TemplateSlotZone::Prefix);
                if !has_non_prefix {
                    continue;
                }
                let (ok, hit_cap) = template_can_enable_prefixes(
                    idx,
                    &st,
                    t_idx,
                    at.next_slot,
                    first_prefix_slot,
                    prefixes_rev,
                    include_derivation,
                    include_compounding,
                    bounds,
                    work,
                )?;
                if hit_cap {
                    capped = true;
                }
                if ok {
                    final_states.push(st);
                }
                continue;
            }
            if st.root_partial || st.is_last_applied_rule_final.is_some() {
                continue;
            }
            let Some(sd) = g.strata.get(st.stratum) else {
                continue;
            };
            for &tid in &sd.templates {
                let t_idx = tid.0 as usize;
                let Some(tmpl) = g.templates.get(t_idx) else {
                    continue;
                };
                let Some(first_prefix_slot) = tmpl
                    .slots
                    .iter()
                    .position(|s| s.zone == TemplateSlotZone::Prefix)
                else {
                    continue;
                };
                let Some(first_pending_slot) = tmpl.slots[..first_prefix_slot]
                    .iter()
                    .position(|s| s.zone != TemplateSlotZone::Prefix)
                else {
                    continue;
                };
                if !is_unifiable(&st.syn_fs, g.fs_interner.get(tmpl.required_syn_fs)) {
                    continue;
                }
                let mut pre_state = st.clone();
                pre_state.active_template = Some(ActiveTemplate {
                    template_idx: t_idx,
                    next_slot: first_pending_slot,
                });
                let (ok, hit_cap) = template_can_enable_prefixes(
                    idx,
                    &pre_state,
                    t_idx,
                    first_pending_slot,
                    first_prefix_slot,
                    prefixes_rev,
                    include_derivation,
                    include_compounding,
                    bounds,
                    work,
                )?;
                if hit_cap {
                    capped = true;
                }
                if ok {
                    final_states.push(pre_state);
                }
            }
        }
    }

    Ok(PendingTemplateStates {
        states: dedup_states(final_states),
        capped,
    })
}

pub(super) struct NextTransitions {
    pub(super) slots: Vec<SlotRef>,
    pub(super) rules: Vec<RulePlacement>,
    pub(super) can_end: bool,
}

pub(super) fn collect_next_for_states(
    idx: &GrammarIndex<'_>,
    states: &[WalkState],
    include_derivation: bool,
    include_compounding: bool,
    surface_post_root_only: bool,
) -> NextTransitions {
    let mut slots = Vec::new();
    let mut rules = Vec::new();
    let mut can_end = false;
    for st in states {
        if state_can_end(idx.grammar, st) {
            can_end = true;
        }
        let (ts, sl) = legal_transitions(
            idx,
            st,
            include_derivation,
            include_compounding,
            surface_post_root_only,
        );
        slots.extend(sl);
        for t in ts {
            rules.push((t.mrid, t.slot_placement));
        }
    }
    NextTransitions {
        slots,
        rules,
        can_end,
    }
}

pub(super) fn current_pos(
    grammar: &Grammar,
    states: &[WalkState],
) -> Result<Option<PosEntry>, ErrorBody> {
    let Some(first) = states.first() else {
        return Ok(None);
    };
    Ok(constraint(grammar, &first.syn_fs)?.pos.into_iter().next())
}
