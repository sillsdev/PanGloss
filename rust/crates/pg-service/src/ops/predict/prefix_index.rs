//! Pure-Rust (`wasm32`-clean, no `pg-foma`) edge-affix prefix index and prefix-chain matcher.

use std::collections::{BTreeSet, HashMap};

use pg_featstruct::{unify, FeatureStruct};
use pg_grammar::model::{
    AffixAllomorphDef, Grammar, MRuleId, MorphRuleDef, OutputAction, PartRef, StratumId,
    TemplateSlotZone,
};
use pg_grammar::trace_identity::TraceRuleIdentities;
use pg_snapshot::FwClass;
use unicode_normalization::UnicodeNormalization;

use super::types::PredictBranchMorpheme;
use crate::ranking::fold_nfc;

/// Maximum number of prefix morphemes chained ahead of a root in Slice C.
pub const MAX_PREFIX_DEPTH: usize = 4;

/// Maximum number of distinct prefix chains explored per request.
const MAX_CHAINS: usize = 128;

/// Slot and side metadata extracted once per grammar rule for fast lookup during prediction.
#[derive(Debug, Clone)]
pub struct RuleSlotMeta {
    pub id: String,
    pub rule_id: String,
    pub msa_guid: Option<String>,
    pub msa_class: Option<String>,
    pub slot: Option<String>,
    pub side: String,
    pub zone: String,
    pub gloss: Option<String>,
    pub forms: Vec<String>,
}

/// One extracted edge-prefix rule allomorph used for prefix-chain matching.
#[derive(Debug, Clone)]
pub struct EdgePrefixRule {
    pub rule: MRuleId,
    pub stratum: StratumId,
    pub template_idx: Option<usize>,
    pub slot_idx: Option<usize>,
    pub surface_nfd: String,
    pub surface_folded: String,
    pub required_syn_fs: FeatureStruct,
    pub required_mpr: pg_grammar::model::MprSet,
    pub excluded_mpr: pg_grammar::model::MprSet,
    pub meta: RuleSlotMeta,
}

/// One matched prefix chain `a_1 ... a_k` (`k == 0` is the empty chain `ε`).
#[derive(Debug, Clone)]
pub struct MatchedChain {
    pub rules: Vec<MRuleId>,
    pub morphemes: Vec<PredictBranchMorpheme>,
    /// Combined surface prefix in NFC.
    pub surface_prefix: String,
    /// Remaining unmatched suffix of the query prefix in NFD (empty when still inside the chain).
    pub residual_nfd: String,
    /// `true` when the query prefix extends past (or equals) this chain so stems can follow `residual_nfd`.
    pub ready_for_stem: bool,
    /// Allowed zones that can legally follow this chain.
    pub next_zones: Vec<String>,
    /// Combined stratum constraint when non-empty.
    pub stratum: Option<StratumId>,
    /// Combined syntactic requirements imposed on the following stem (head unification).
    pub required_syn_fs: FeatureStruct,
    /// Required MPR features from the chain rules.
    pub required_mpr: pg_grammar::model::MprSet,
    /// Excluded MPR features from the chain rules.
    pub excluded_mpr: pg_grammar::model::MprSet,
}

impl MatchedChain {
    /// The empty chain `ε`, always included so bare stems and suffixing grammars pass through identically.
    pub fn empty(query_nfd: &str) -> Self {
        Self {
            rules: Vec::new(),
            morphemes: Vec::new(),
            surface_prefix: String::new(),
            residual_nfd: query_nfd.to_string(),
            ready_for_stem: true,
            next_zones: vec!["stem".to_string()],
            stratum: None,
            required_syn_fs: FeatureStruct::EMPTY,
            required_mpr: pg_grammar::model::MprSet::EMPTY,
            excluded_mpr: pg_grammar::model::MprSet::EMPTY,
        }
    }

    /// True when `syn_fs` and `mpr` on a candidate root are compatible with this prefix chain.
    pub fn accepts_root(&self, syn_fs: &FeatureStruct, mpr: &pg_grammar::model::MprSet) -> bool {
        if self.rules.is_empty() {
            return true;
        }
        if !self.required_syn_fs.is_empty() && unify(&self.required_syn_fs, syn_fs).is_none() {
            return false;
        }
        if !self.required_mpr.is_subset_of(mpr) {
            return false;
        }
        if !self.excluded_mpr.overlaps(mpr) {
            // ok
        } else {
            return false;
        }
        true
    }
}

/// Pure-Rust edge-prefix classification mirroring `AlloShape::Edge`; returns leading NFD segments when `allo` copies all input in order.
pub fn classify_edge_prefix(_grammar: &Grammar, allo: &AffixAllomorphDef) -> Option<String> {
    if allo
        .rhs
        .iter()
        .any(|x| matches!(x, OutputAction::Modify(..) | OutputAction::InsertContext(_)))
    {
        return None;
    }
    let n = allo.lhs.len();
    if n == 0 {
        return None;
    }
    let mut pre = String::new();
    let mut copies: Vec<u16> = Vec::new();
    let mut phase = 0u8;
    for action in &allo.rhs {
        match action {
            OutputAction::InsertSegments { shape, .. } => {
                if phase == 0 {
                    pre.push_str(&shape.text);
                } else {
                    phase = 2;
                }
            }
            OutputAction::Copy(PartRef::Input(k)) => {
                if phase == 2 {
                    return None;
                }
                phase = 1;
                copies.push(*k);
            }
            OutputAction::Copy(_) => return None,
            OutputAction::Modify(..) | OutputAction::InsertContext(_) => return None,
        }
    }
    let in_order = copies.windows(2).all(|w| w[0] < w[1]);
    if !in_order || copies.len() != n || copies.iter().any(|&k| k as usize >= n) {
        return None;
    }
    let nfd: String = pre.nfd().collect();
    (!nfd.is_empty()).then_some(nfd)
}

/// Builds per-rule metadata map (`MRuleId.0 -> RuleSlotMeta`) shared by `prefix_index` and `synthesize`.
pub fn build_rule_meta(
    grammar: &Grammar,
    identities: &TraceRuleIdentities,
) -> HashMap<u32, RuleSlotMeta> {
    let mut slot_of_rule: HashMap<u32, (String, &'static str)> = HashMap::new();
    for template in &grammar.templates {
        for slot in &template.slots {
            let zone = match slot.zone {
                TemplateSlotZone::Prefix => "prefix",
                TemplateSlotZone::Suffix => "suffix",
                TemplateSlotZone::LegacyUnspecified => "unspecified",
            };
            let slot_name = slot
                .name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .or_else(|| slot.source_guid.clone());
            for rule in &slot.rules {
                slot_of_rule
                    .entry(rule.0)
                    .or_insert_with(|| (slot_name.clone().unwrap_or_default(), zone));
            }
        }
    }

    let mut out = HashMap::with_capacity(grammar.mrules.len());
    for (idx, def) in grammar.mrules.iter().enumerate() {
        let Some(morpheme) = def.morpheme() else {
            continue;
        };
        let Some(info) = grammar.morphemes.get(morpheme.0 as usize) else {
            continue;
        };
        let rule_id = identities.morph_rule(MRuleId(idx as u32)).key.clone();
        let id = if info.xml_key.is_empty() {
            rule_id.clone()
        } else {
            info.xml_key.clone()
        };
        let (slot, zone_str) = slot_of_rule
            .get(&(idx as u32))
            .map(|(s, z)| ((!s.is_empty()).then(|| s.clone()), *z))
            .unwrap_or((None, "unspecified"));
        let allomorphs = def.affix_allomorphs().unwrap_or(&[]);
        let mut forms = Vec::new();
        let mut inferred_side: Option<&'static str> = None;
        for allo in allomorphs {
            let (form, kind) = crate::ops::stems::affix_allomorph_display(grammar, allo);
            if inferred_side.is_none() {
                inferred_side = kind;
            }
            if let Some(f) = form {
                if !forms.contains(&f) {
                    forms.push(f);
                }
            }
        }
        let side = match zone_str {
            "prefix" => "prefix",
            "suffix" => "suffix",
            _ => inferred_side.unwrap_or("affix"),
        };
        let zone = if zone_str == "unspecified" && (side == "prefix" || side == "suffix") {
            side
        } else {
            zone_str
        };
        out.insert(
            idx as u32,
            RuleSlotMeta {
                id,
                rule_id,
                msa_guid: info.source_msa_guid.clone(),
                msa_class: info.source_msa_class.map(class_name),
                slot,
                side: side.to_string(),
                zone: zone.to_string(),
                gloss: info
                    .gloss
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string),
                forms,
            },
        );
    }
    out
}

fn class_name(class: FwClass) -> String {
    format!("{class:?}")
}

/// Extracts edge-prefix rules from prefix template slots and stratum affix/realizational rules.
pub fn collect_edge_prefixes(
    grammar: &Grammar,
    rule_meta: &HashMap<u32, RuleSlotMeta>,
    turkish: bool,
) -> Vec<EdgePrefixRule> {
    let mut stratum_of_rule: HashMap<u32, StratumId> = HashMap::new();
    for (s_idx, stratum) in grammar.strata.iter().enumerate() {
        for r in &stratum.mrules {
            stratum_of_rule.entry(r.0).or_insert(StratumId(s_idx as u8));
        }
    }
    let mut template_pos: HashMap<u32, (usize, usize)> = HashMap::new();
    for (t_idx, template) in grammar.templates.iter().enumerate() {
        for (s_idx, slot) in template.slots.iter().enumerate() {
            let is_prefix_slot = slot.zone == TemplateSlotZone::Prefix
                || (slot.zone == TemplateSlotZone::LegacyUnspecified
                    && slot
                        .rules
                        .iter()
                        .any(|r| rule_meta.get(&r.0).is_some_and(|m| m.side == "prefix")));
            if is_prefix_slot {
                for r in &slot.rules {
                    template_pos.entry(r.0).or_insert((t_idx, s_idx));
                }
            }
        }
    }

    let mut out = Vec::new();
    let mut seen: BTreeSet<(u32, String)> = BTreeSet::new();
    for (idx, def) in grammar.mrules.iter().enumerate() {
        let (morpheme, allomorphs, req_fs) = match def {
            MorphRuleDef::AffixProcess(d) => {
                (d.morpheme, d.allomorphs.as_slice(), d.required_syn_fs)
            }
            MorphRuleDef::Realizational(d) => {
                (d.morpheme, d.allomorphs.as_slice(), d.required_syn_fs)
            }
            MorphRuleDef::Compounding(_) => continue,
        };
        let Some(meta) = rule_meta.get(&(idx as u32)) else {
            continue;
        };
        let pos = template_pos.get(&(idx as u32)).copied();
        if pos.is_none() && meta.zone != "prefix" && meta.side != "prefix" {
            continue;
        }
        let stratum = stratum_of_rule
            .get(&(idx as u32))
            .copied()
            .or_else(|| {
                grammar
                    .morphemes
                    .get(morpheme.0 as usize)
                    .map(|m| m.stratum)
            })
            .unwrap_or(StratumId(0));
        let req = grammar.fs_interner.get(req_fs).clone();
        for allo in allomorphs {
            let Some(surface_nfd) = classify_edge_prefix(grammar, allo) else {
                continue;
            };
            if !seen.insert((idx as u32, surface_nfd.clone())) {
                continue;
            }
            let surface_folded = fold_nfc(&surface_nfd, turkish).nfd().collect();
            out.push(EdgePrefixRule {
                rule: MRuleId(idx as u32),
                stratum,
                template_idx: pos.map(|p| p.0),
                slot_idx: pos.map(|p| p.1),
                surface_nfd,
                surface_folded,
                required_syn_fs: req.clone(),
                required_mpr: allo.required_mpr.clone(),
                excluded_mpr: allo.excluded_mpr.clone(),
                meta: meta.clone(),
            });
        }
    }
    out.sort_by(|a, b| {
        a.surface_folded
            .cmp(&b.surface_folded)
            .then_with(|| a.rule.0.cmp(&b.rule.0))
    });
    out
}

/// Matches `query_prefix_nfd` against legal prefix chains up to `MAX_PREFIX_DEPTH`, always returning `ε` first.
pub fn match_prefix_chains(
    grammar: &Grammar,
    prefixes: &[EdgePrefixRule],
    query_prefix_nfd: &str,
    turkish: bool,
) -> Vec<MatchedChain> {
    let mut chains = vec![MatchedChain::empty(query_prefix_nfd)];
    if prefixes.is_empty() || query_prefix_nfd.is_empty() {
        return chains;
    }
    let query_folded: String = fold_nfc(query_prefix_nfd, turkish).nfd().collect();

    struct Frame {
        rules: Vec<MRuleId>,
        morphemes: Vec<PredictBranchMorpheme>,
        surface_nfd: String,
        surface_folded: String,
        last_pos: Option<(usize, usize)>,
        req_fs: FeatureStruct,
        req_mpr: pg_grammar::model::MprSet,
        excl_mpr: pg_grammar::model::MprSet,
    }

    let mut stack = vec![Frame {
        rules: Vec::new(),
        morphemes: Vec::new(),
        surface_nfd: String::new(),
        surface_folded: String::new(),
        last_pos: None,
        req_fs: FeatureStruct::EMPTY,
        req_mpr: pg_grammar::model::MprSet::EMPTY,
        excl_mpr: pg_grammar::model::MprSet::EMPTY,
    }];

    while let Some(frame) = stack.pop() {
        if frame.rules.len() >= MAX_PREFIX_DEPTH || chains.len() >= MAX_CHAINS {
            continue;
        }
        for edge in prefixes {
            if chains.len() >= MAX_CHAINS {
                break;
            }
            // Prefix slots are stored innermost-to-outermost (`hc_xml_export/templates.rs:62`), so outer-to-inner decreases `slot_idx`.
            if let (Some((prev_t, prev_s)), Some((cur_t, cur_s))) =
                (frame.last_pos, edge.template_idx.zip(edge.slot_idx))
            {
                if prev_t != cur_t || cur_s >= prev_s {
                    continue;
                }
            }
            if frame.rules.contains(&edge.rule) {
                continue;
            }
            let cand_folded = format!("{}{}", frame.surface_folded, edge.surface_folded);
            let is_chain_prefix_of_query = query_folded.starts_with(&cand_folded);
            let is_query_prefix_of_chain =
                !is_chain_prefix_of_query && cand_folded.starts_with(&query_folded);
            if !is_chain_prefix_of_query && !is_query_prefix_of_chain {
                continue;
            }

            let mut req_fs = frame.req_fs.clone();
            if !edge.required_syn_fs.is_empty() {
                let Some(u) = unify(&req_fs, &edge.required_syn_fs) else {
                    continue;
                };
                req_fs = u;
            }
            let req_mpr = frame.req_mpr.union(&edge.required_mpr);
            let excl_mpr = frame.excl_mpr.union(&edge.excluded_mpr);

            let mut rules = frame.rules.clone();
            rules.push(edge.rule);
            let mut morphemes = frame.morphemes.clone();
            morphemes.push(PredictBranchMorpheme {
                id: edge.meta.id.clone(),
                rule_id: edge.meta.rule_id.clone(),
                msa_guid: edge.meta.msa_guid.clone(),
                msa_class: edge.meta.msa_class.clone(),
                slot: edge.meta.slot.clone(),
                side: edge.meta.side.clone(),
                zone: edge.meta.zone.clone(),
                gloss: edge.meta.gloss.clone(),
                forms: edge.meta.forms.clone(),
            });
            let surface_nfd = format!("{}{}", frame.surface_nfd, edge.surface_nfd);
            let surface_prefix: String = surface_nfd.nfc().collect();
            let last_pos = edge.template_idx.zip(edge.slot_idx).or(frame.last_pos);
            let next_zones = next_zones_after(grammar, last_pos, rules.len());
            let stratum = Some(edge.stratum);

            let (residual_nfd, ready_for_stem) = if is_chain_prefix_of_query {
                let residual = residual_after_folded(query_prefix_nfd, &cand_folded, turkish);
                (residual, true)
            } else {
                (String::new(), false)
            };

            chains.push(MatchedChain {
                rules: rules.clone(),
                morphemes: morphemes.clone(),
                surface_prefix,
                residual_nfd,
                ready_for_stem,
                next_zones,
                stratum,
                required_syn_fs: req_fs.clone(),
                required_mpr: req_mpr.clone(),
                excluded_mpr: excl_mpr.clone(),
            });

            if is_chain_prefix_of_query && rules.len() < MAX_PREFIX_DEPTH {
                stack.push(Frame {
                    rules,
                    morphemes,
                    surface_nfd,
                    surface_folded: cand_folded,
                    last_pos,
                    req_fs,
                    req_mpr,
                    excl_mpr,
                });
            }
        }
    }
    chains
}

/// Computes the tail of `query_nfd` after matching `matched_folded` characters (preserves NFD segments).
fn residual_after_folded(query_nfd: &str, matched_folded: &str, turkish: bool) -> String {
    let target_chars = matched_folded.chars().count();
    let mut consumed = 0usize;
    let mut byte_idx = 0usize;
    for (idx, ch) in query_nfd.char_indices() {
        if consumed >= target_chars {
            byte_idx = idx;
            break;
        }
        let folded = fold_nfc(&ch.to_string(), turkish);
        let nfd_len = folded.nfd().count();
        consumed += nfd_len.max(1);
        byte_idx = idx + ch.len_utf8();
    }
    if consumed < target_chars {
        String::new()
    } else {
        query_nfd[byte_idx..].to_string()
    }
}

fn next_zones_after(
    grammar: &Grammar,
    last_pos: Option<(usize, usize)>,
    depth: usize,
) -> Vec<String> {
    let mut has_more_prefix = false;
    if let Some((t_idx, s_idx)) = last_pos {
        if let Some(template) = grammar.templates.get(t_idx) {
            has_more_prefix = template.slots[..s_idx].iter().any(|s| {
                s.zone == TemplateSlotZone::Prefix || s.zone == TemplateSlotZone::LegacyUnspecified
            });
        }
    } else if depth < MAX_PREFIX_DEPTH {
        has_more_prefix = true;
    }
    let mut zones = Vec::new();
    if has_more_prefix && depth < MAX_PREFIX_DEPTH {
        zones.push("prefix".to_string());
    }
    zones.push("stem".to_string());
    zones
}
