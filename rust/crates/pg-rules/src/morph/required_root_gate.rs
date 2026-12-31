//! Which affix rules may be refused when no root can give the features they require, decided from the grammar alone.
//!
//! Plain rules copy the whole stem verbatim so the root stays inside the shape before matching; stem-changing rules are checked on each output shape after unapplication once the rule can no longer run again below it.

use pg_featstruct::FeatureValue;
use pg_grammar_model::model::{
    AffixProcessRuleDef, Grammar, MRuleId, MorphRuleDef, MprSet, StratumId, TableId,
};

use super::compound_head_gate::{affix_keeps, compound_keeps_head};
use crate::grammar_facts::GrammarFacts;

/// How a gated affix rule is checked against the roots in the word.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RequiredRootMode {
    /// Every allomorph copies the whole input: check before matching.
    PreUnapply,
    /// At least one allomorph changes the stem: check each output shape after unapplication.
    PostUnapply,
}

/// What [`NonHeadLookup::required_root_gate`](crate::stratum::NonHeadLookup::required_root_gate) says of one stratum.
#[derive(Debug, Default)]
pub struct StratumRootGate {
    /// Each gated rule's compiled entry.
    pub rules: std::collections::HashMap<MRuleId, RequiredRootGateRule>,
    /// Rules of the stratum that can alter a stem beyond slicing when unapplied.
    pub opaque_rules: Vec<MRuleId>,
}

/// Per-rule compiled entry of a [`StratumRootGate`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RequiredRootGateRule {
    pub wanted: u64,
    pub mode: RequiredRootMode,
    pub gate_at_app: u32,
    pub check_trail_shape: bool,
}

/// One affix rule eligible for required-root gating with its root predicate and check mode.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RequiredRootRule {
    pub rule: MRuleId,
    pub sets: Vec<MprSet>,
    pub pos_reach: u64,
    pub mode: RequiredRootMode,
    pub min_apps: u32,
    pub check_trail_shape: bool,
}

/// The affix rules of `stratum` that may be refused, each with its required feature sets, reachable root POS mask, and check mode.
pub fn required_root_rules(
    g: &Grammar,
    facts: &GrammarFacts,
    stratum: StratumId,
) -> Vec<RequiredRootRule> {
    let Some(table) = facts.plain_below(stratum) else {
        return Vec::new();
    };
    let opaque_in_stratum = opaque_rules_in_stratum_with_table(g, facts, stratum, table);
    let mut seen: Vec<MRuleId> = Vec::new();
    let mut out: Vec<RequiredRootRule> = Vec::new();
    for &id in facts.stratum_rules(stratum) {
        if seen.contains(&id) {
            continue;
        }
        seen.push(id);
        let rule = &g.mrules[id.0 as usize];
        let MorphRuleDef::AffixProcess(def) = rule else {
            continue;
        };
        if !needs_features(def) {
            continue;
        }
        let (mode, min_apps) = if is_plain_rule(g, facts, table, id, rule) {
            (RequiredRootMode::PreUnapply, 0)
        } else if is_same_table_affix(facts, table, id, def) {
            (RequiredRootMode::PostUnapply, u32::from(def.max_apps))
        } else {
            continue;
        };
        let pos_reach = pos_reach_for_rule(g, facts, stratum, id, def);
        let Some(given) = given_features_for(g, facts, table, stratum, id, def, mode, pos_reach)
        else {
            continue;
        };
        let sets: Vec<MprSet> = def
            .allomorphs
            .iter()
            .map(|a| a.required_mpr.clone())
            .collect();
        if !sets.iter().all(|set| !set.overlaps(&given)) {
            continue;
        }
        let check_trail_shape = if mode == RequiredRootMode::PreUnapply {
            let pos_fwd = pos_forward_from_rule(g, facts, stratum, id, def);
            opaque_in_stratum.iter().any(|&oid| {
                if oid == id && def.max_apps <= 1 {
                    return false;
                }
                rule_req_pos(g, &g.mrules[oid.0 as usize]).unwrap_or(u64::MAX) & pos_fwd != 0
            })
        } else {
            false
        };
        out.push(RequiredRootRule {
            rule: id,
            sets,
            pos_reach,
            mode,
            min_apps,
            check_trail_shape,
        });
    }
    out
}

/// Rules in `stratum` that can modify a stem beyond slicing when unapplied.
pub fn opaque_rules_in_stratum(
    g: &Grammar,
    facts: &GrammarFacts,
    stratum: StratumId,
) -> Vec<MRuleId> {
    let Some(table) = facts.plain_below(stratum) else {
        return Vec::new();
    };
    opaque_rules_in_stratum_with_table(g, facts, stratum, table)
}

fn opaque_rules_in_stratum_with_table(
    g: &Grammar,
    facts: &GrammarFacts,
    stratum: StratumId,
    table: TableId,
) -> Vec<MRuleId> {
    let mut out = Vec::new();
    for &id in facts.stratum_rules(stratum) {
        if !out.contains(&id) && !is_plain_rule(g, facts, table, id, &g.mrules[id.0 as usize]) {
            out.push(id);
        }
    }
    out
}

fn needs_features(def: &AffixProcessRuleDef) -> bool {
    !def.allomorphs.is_empty() && def.allomorphs.iter().all(|a| !a.required_mpr.is_empty())
}

fn is_plain_rule(
    g: &Grammar,
    facts: &GrammarFacts,
    table: TableId,
    id: MRuleId,
    rule: &MorphRuleDef,
) -> bool {
    let none = MprSet::EMPTY;
    match rule {
        MorphRuleDef::Compounding(def) => compound_keeps_head(g, table, &none, def),
        MorphRuleDef::AffixProcess(_) | MorphRuleDef::Realizational(_) => {
            affix_keeps(facts, id, table, &none, rule, false)
        }
    }
}

fn is_same_table_affix(
    facts: &GrammarFacts,
    table: TableId,
    id: MRuleId,
    def: &AffixProcessRuleDef,
) -> bool {
    let allo_facts = facts.rule_affixes(id);
    allo_facts.len() == def.allomorphs.len()
        && allo_facts
            .iter()
            .all(|af| af.inserted_material.is_none() || af.table == table)
}

pub(super) fn pos_of(g: &Grammar, id: pg_featstruct::FsId) -> Option<u64> {
    pos_of_fs(g, g.fs_interner.get(id))
}

pub(super) fn pos_of_fs(g: &Grammar, fs: &pg_featstruct::FeatureStruct) -> Option<u64> {
    match fs.get(g.syn_features.pos) {
        Some(FeatureValue::Symbolic(bits)) => Some(bits.0),
        _ => None,
    }
}

pub(super) fn rule_pos_move(g: &Grammar, rule: &MorphRuleDef) -> (Option<u64>, Option<u64>) {
    match rule {
        MorphRuleDef::AffixProcess(r) => (pos_of(g, r.required_syn_fs), pos_of(g, r.out_syn_fs)),
        MorphRuleDef::Compounding(r) => {
            (pos_of(g, r.head_required_syn_fs), pos_of(g, r.out_syn_fs))
        }
        // Realizational features live under the head feature and never change POS.
        MorphRuleDef::Realizational(_) => (None, None),
    }
}

fn rule_req_pos(g: &Grammar, rule: &MorphRuleDef) -> Option<u64> {
    rule_pos_move(g, rule).0
}

pub(super) fn rule_out_pos(g: &Grammar, rule: &MorphRuleDef) -> Option<u64> {
    let (req, out) = rule_pos_move(g, rule);
    out.or(req)
}

/// Root POS bits from which synthesis rules in `0..=stratum` can reach `req_syn_fs`.
pub(super) fn pos_reach_for(
    g: &Grammar,
    facts: &GrammarFacts,
    stratum: StratumId,
    id: MRuleId,
    req_syn_fs: pg_featstruct::FsId,
    max_apps: u16,
) -> u64 {
    let Some(mut reach) = pos_of(g, req_syn_fs) else {
        return u64::MAX;
    };
    let mut moves = Vec::new();
    for s in 0..=stratum.0 as usize {
        for &qid in facts.stratum_rules(StratumId(s as u8)) {
            if qid == id && max_apps <= 1 {
                continue;
            }
            let (req, out) = rule_pos_move(g, &g.mrules[qid.0 as usize]);
            if let Some(out) = out {
                moves.push((req.unwrap_or(u64::MAX), out));
            }
        }
    }
    loop {
        let before = reach;
        for &(req, out) in &moves {
            if out & reach != 0 {
                reach |= req;
            }
        }
        if reach == before || reach == u64::MAX {
            return reach;
        }
    }
}

/// Root POS bits from which synthesis rules in `0..=stratum` can reach `def.required_syn_fs`.
fn pos_reach_for_rule(
    g: &Grammar,
    facts: &GrammarFacts,
    stratum: StratumId,
    id: MRuleId,
    def: &AffixProcessRuleDef,
) -> u64 {
    pos_reach_for(g, facts, stratum, id, def.required_syn_fs, def.max_apps)
}

/// POS bits reachable in synthesis after `def` using rules in `stratum`.
fn pos_forward_from_rule(
    g: &Grammar,
    facts: &GrammarFacts,
    stratum: StratumId,
    id: MRuleId,
    def: &AffixProcessRuleDef,
) -> u64 {
    let Some(mut reach) = pos_of(g, def.out_syn_fs).or_else(|| pos_of(g, def.required_syn_fs))
    else {
        return u64::MAX;
    };
    let mut moves = Vec::new();
    for &qid in facts.stratum_rules(stratum) {
        if qid == id && def.max_apps <= 1 {
            continue;
        }
        let (req, out) = rule_pos_move(g, &g.mrules[qid.0 as usize]);
        if let Some(out) = out {
            moves.push((req.unwrap_or(u64::MAX), out));
        }
    }
    loop {
        let before = reach;
        for &(req, out) in &moves {
            if req & reach != 0 {
                reach |= out;
            }
        }
        if reach == before || reach == u64::MAX {
            return reach;
        }
    }
}

/// Every feature a reachable rule at or below `stratum` can give a word entering `id`, or `None` when one can alter the stem.
#[allow(clippy::too_many_arguments)]
fn given_features_for(
    g: &Grammar,
    facts: &GrammarFacts,
    table: TableId,
    stratum: StratumId,
    id: MRuleId,
    def: &AffixProcessRuleDef,
    mode: RequiredRootMode,
    pos_reach: u64,
) -> Option<MprSet> {
    // Post-unapplication only checks after the rule's final allowed app, so it cannot run below itself.
    let skip_self = mode == RequiredRootMode::PostUnapply || def.max_apps <= 1;
    let mut given = MprSet::EMPTY;
    for s in 0..=stratum.0 as usize {
        for &qid in facts.stratum_rules(StratumId(s as u8)) {
            if skip_self && qid == id {
                continue;
            }
            let rule = &g.mrules[qid.0 as usize];
            if rule_out_pos(g, rule).unwrap_or(u64::MAX) & pos_reach == 0 {
                continue;
            }
            if !is_plain_rule(g, facts, table, qid, rule) {
                return None;
            }
            match rule {
                MorphRuleDef::Compounding(cdef) => {
                    given = given.union(&cdef.output_prod_restrictions_mpr);
                    for sr in &cdef.subrules {
                        given = given.union(&sr.out_mpr);
                    }
                }
                MorphRuleDef::AffixProcess(adef) => {
                    for allo in &adef.allomorphs {
                        given = given.union(&allo.out_mpr);
                    }
                }
                MorphRuleDef::Realizational(rdef) => {
                    for allo in &rdef.allomorphs {
                        given = given.union(&allo.out_mpr);
                    }
                }
            }
        }
    }
    Some(given)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cache::RuleCache;

    fn base_xml(extra_rules: &str, rule_ids: &str) -> String {
        format!(
            r#"<?xml version="1.0" encoding="utf-8"?>
<!DOCTYPE HermitCrabInput SYSTEM "HermitCrabInput.dtd">
<HermitCrabInput><Language><Name>RRG</Name>
<PartsOfSpeech><PartOfSpeech id="v"><Name>v</Name></PartOfSpeech><PartOfSpeech id="n"><Name>n</Name></PartOfSpeech></PartsOfSpeech>
<HeadFeatures/>
<MorphologicalPhonologicalRuleFeatures>
<MorphologicalPhonologicalRuleFeature id="mv">V</MorphologicalPhonologicalRuleFeature>
<MorphologicalPhonologicalRuleFeature id="mn">N</MorphologicalPhonologicalRuleFeature>
</MorphologicalPhonologicalRuleFeatures>
<CharacterDefinitionTable id="t"><Name>t</Name><SegmentDefinitions>
<SegmentDefinition id="c_k"><Representations><Representation>k</Representation></Representations></SegmentDefinition>
<SegmentDefinition id="c_s"><Representations><Representation>s</Representation></Representations></SegmentDefinition>
<SegmentDefinition id="c_a"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
</SegmentDefinitions><BoundaryDefinitions><BoundaryDefinition id="nul"><Representations><Representation>^0</Representation></Representations></BoundaryDefinition></BoundaryDefinitions></CharacterDefinitionTable>
<NaturalClasses>
<FeatureNaturalClass id="any"><Name>Any</Name></FeatureNaturalClass>
<SegmentNaturalClass id="vel"><Name>K</Name><Segment segment="c_k"/></SegmentNaturalClass>
<SegmentNaturalClass id="sib"><Name>S</Name><Segment segment="c_s"/></SegmentNaturalClass>
</NaturalClasses>
<Strata><Stratum characterDefinitionTable="t" morphologicalRuleOrder="unordered" morphologicalRules="{rule_ids}"><Name>M</Name>
<MorphologicalRuleDefinitions>{extra_rules}</MorphologicalRuleDefinitions>
<LexicalEntries>
<LexicalEntry id="rv" partOfSpeech="v" ruleFeatures="mv"><Allomorphs><Allomorph id="rv_a"><PhoneticShape>ka</PhoneticShape></Allomorph></Allomorphs><Gloss>rv</Gloss></LexicalEntry>
<LexicalEntry id="rn" partOfSpeech="n" ruleFeatures="mn"><Allomorphs><Allomorph id="rn_a"><PhoneticShape>sa</PhoneticShape></Allomorph></Allomorphs><Gloss>rn</Gloss></LexicalEntry>
</LexicalEntries></Stratum></Strata></Language></HermitCrabInput>"#
        )
    }

    fn copy_rule(id: &str, req_pos: &str, out_pos: &str, in_mpr: &str, out_mpr: &str) -> String {
        let out_p = if out_pos.is_empty() {
            String::new()
        } else {
            format!(r#" outputPartOfSpeech="{out_pos}""#)
        };
        let in_m = if in_mpr.is_empty() {
            String::new()
        } else {
            format!(r#" requiredMPRFeatures="{in_mpr}""#)
        };
        let out_m = if out_mpr.is_empty() {
            String::new()
        } else {
            format!(r#" MPRFeatures="{out_mpr}""#)
        };
        format!(
            r#"<MorphologicalRule id="{id}" requiredPartsOfSpeech="{req_pos}"{out_p}><Name>{id}</Name><MorphologicalSubrules><MorphologicalSubrule id="{id}_a"><MorphologicalInput{in_m}><PhoneticSequence id="{id}_s"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="any"/></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput><MorphologicalOutput{out_m}><CopyFromInput index="{id}_s"/><InsertSegments><PhoneticShape>^0</PhoneticShape></InsertSegments></MorphologicalOutput></MorphologicalSubrule></MorphologicalSubrules><Gloss>{id}</Gloss></MorphologicalRule>"#
        )
    }

    fn mod_rule(id: &str, req_pos: &str, out_pos: &str, in_mpr: &str, max_apps: u32) -> String {
        let out_p = if out_pos.is_empty() {
            String::new()
        } else {
            format!(r#" outputPartOfSpeech="{out_pos}""#)
        };
        let mult = if max_apps > 1 {
            format!(r#" multipleApplication="{max_apps}""#)
        } else {
            String::new()
        };
        format!(
            r#"<MorphologicalRule id="{id}" requiredPartsOfSpeech="{req_pos}"{out_p}{mult}><Name>{id}</Name><MorphologicalSubrules><MorphologicalSubrule id="{id}_a"><MorphologicalInput requiredMPRFeatures="{in_mpr}"><PhoneticSequence id="{id}_s"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="any"/></OptionalSegmentSequence></PhoneticSequence><PhoneticSequence id="{id}_c"><SimpleContext naturalClass="vel"/></PhoneticSequence></MorphologicalInput><MorphologicalOutput><CopyFromInput index="{id}_s"/><ModifyFromInput index="{id}_c"><SimpleContext naturalClass="sib"/></ModifyFromInput></MorphologicalOutput></MorphologicalSubrule></MorphologicalSubrules><Gloss>{id}</Gloss></MorphologicalRule>"#
        )
    }

    fn id_of(g: &Grammar, name: &str) -> MRuleId {
        g.mrules
            .iter()
            .position(|r| match r {
                MorphRuleDef::AffixProcess(d) => d.name.as_deref() == Some(name),
                MorphRuleDef::Compounding(d) => d.xml_id == name,
                MorphRuleDef::Realizational(d) => d.name.as_deref() == Some(name),
            })
            .map(|i| MRuleId(i as u32))
            .expect("rule present")
    }

    fn pos_bit(g: &Grammar, sym: &str) -> u64 {
        let pg_grammar_model::model::SynFeatureKind::Symbolic { symbols, .. } =
            &g.syn_features.features[g.syn_features.pos.0 as usize].kind
        else {
            panic!("pos must be symbolic");
        };
        1u64 << symbols.iter().position(|(id, _)| id == sym).expect("pos")
    }

    #[test]
    fn per_rule_mode_pos_reach_and_trail_shape() {
        let rules = copy_rule("zv", "v", "", "mv", "")
            + &copy_rule("zn", "n", "", "mn", "")
            + &copy_rule("ng", "n", "", "", "mv")
            + &mod_rule("vn", "v", "n", "mv", 2);
        let g = pg_grammar::load(&base_xml(&rules, "zv zn ng vn")).expect("fixture");
        let cache = RuleCache::build(&g);
        let gated = required_root_rules(&g, cache.facts(), StratumId(0));
        let opaque = opaque_rules_in_stratum(&g, cache.facts(), StratumId(0));
        let (v_bit, n_bit) = (pos_bit(&g, "v"), pos_bit(&g, "n"));
        assert_eq!(opaque, vec![id_of(&g, "vn")]);

        // `zv` stays PreUnapply (neither `ng` nor `vn` outputs `v`), and `vn` can run above it.
        let zv = gated
            .iter()
            .find(|r| r.rule == id_of(&g, "zv"))
            .expect("zv gated");
        assert_eq!(zv.mode, RequiredRootMode::PreUnapply);
        assert_eq!(zv.pos_reach, v_bit);
        assert!(zv.check_trail_shape);

        // `vn` is PostUnapply with `min_apps == 2`, and `pos_reach` is only `v`.
        let vn = gated
            .iter()
            .find(|r| r.rule == id_of(&g, "vn"))
            .expect("vn gated");
        assert_eq!(vn.mode, RequiredRootMode::PostUnapply);
        assert_eq!(vn.min_apps, 2);
        assert_eq!(vn.pos_reach, v_bit);

        // `zn` is blocked because `vn` outputs `n` and alters the stem.
        assert!(gated.iter().all(|r| r.rule != id_of(&g, "zn")));

        // Adding an N->V rule expands `zv.pos_reach` and lets `ng` supply `mv` to `zv`.
        let with_nv = rules + &copy_rule("nv", "n", "v", "", "");
        let g2 = pg_grammar::load(&base_xml(&with_nv, "zv zn ng vn nv")).expect("fixture 2");
        let cache2 = RuleCache::build(&g2);
        let gated2 = required_root_rules(&g2, cache2.facts(), StratumId(0));
        assert!(gated2.iter().all(|r| r.rule != id_of(&g2, "zv")));
        let g3 = pg_grammar::load(&base_xml(
            &(copy_rule("zv", "v", "", "mv", "") + &copy_rule("nv", "n", "v", "", "")),
            "zv nv",
        ))
        .expect("fixture 3");
        let cache3 = RuleCache::build(&g3);
        let zv3 = required_root_rules(&g3, cache3.facts(), StratumId(0));
        assert_eq!(zv3.len(), 1);
        assert_eq!(zv3[0].pos_reach, v_bit | n_bit);
    }
}
