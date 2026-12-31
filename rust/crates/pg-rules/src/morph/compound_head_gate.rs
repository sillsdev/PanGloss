//! Which compounding rules may drop a split whose head no root can start (#1812, #1874), decided from the grammar alone.
//!
//! Under the conditions here, the head shape a split leaves in a word C# accepts starts with a root: the head root, which must have one of the rule's head features, or the left member of a head-last rule, which must fit that rule's restrictions on it.

use pg_featstruct::{FeatureStruct, FsId};
use pg_grammar_model::model::{
    CompoundingRuleDef, CompoundingSubruleDef, Grammar, MRuleId, MorphRuleDef, MprSet,
    OutputAction, PartRef, StratumId, TableId,
};

use super::affixed_filter::root_fits;
use super::affixed_non_head::rule_takes_affixed_non_head;
use super::merge_captures::empty_capture_restores_nothing;
use super::required_root_gate::{pos_of_fs, pos_reach_for, rule_out_pos};
use crate::grammar_facts::GrammarFacts;

/// The roots that may start the head shape a gated split leaves.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct EdgeRoots {
    /// The gated rule's head features.
    head: MprSet,
    /// POS bits from which rules in `0..=stratum` can reach the gated rule's head POS.
    pos_reach: u64,
    /// What each head-last rule that can come first asks of its left member: required syntactic features and productivity restrictions.
    left: Vec<(FsId, MprSet)>,
}

impl EdgeRoots {
    /// Only roots with one of `head`'s features: a grammar with no head-last rule to add others.
    pub fn of_head(head: MprSet) -> Self {
        Self {
            head,
            pos_reach: u64::MAX,
            left: Vec::new(),
        }
    }

    /// Whether a root with these features may start the head shape.
    pub fn admits(&self, g: &Grammar, syn_fs: &FeatureStruct, mpr: &MprSet) -> bool {
        let head_ok = self.head.overlaps(mpr)
            && (self.pos_reach == u64::MAX
                || pos_of_fs(g, syn_fs).unwrap_or(u64::MAX) & self.pos_reach != 0);
        head_ok
            || self.left.iter().any(|(required, restrictions)| {
                let asked = (g.fs_interner.get(*required), false);
                root_fits(restrictions, asked, syn_fs, mpr)
            })
    }

    /// Whether any root whose exception features are all among `have` could be admitted.
    pub fn may_admit_of(&self, have: &MprSet) -> bool {
        self.head.overlaps(have)
            || self
                .left
                .iter()
                .any(|(_, asked)| asked.is_empty() || asked.overlaps(have))
    }
}

/// Why a compounding rule with head productivity restrictions cannot use `compound_head_gate`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum HeadGateRefusal {
    /// An earlier stratum has phonological rules, or strata up to this rule differ in character table.
    NonPlainStratumBelow,
    /// The given rule can add one of the gated rule's head productivity features.
    RuleGivesHeadFeature(MRuleId),
    /// The given compounding rule does not copy every head part once, in order, unchanged, and without a break.
    CompoundChangesHead(MRuleId),
    /// A head-last compounding rule accepts an affixed non-head member.
    HeadLastTakesAffixedNonHead(MRuleId),
    /// A head-last compounding rule places no syntactic or productivity restriction on its non-head member.
    HeadLastUnrestrictedNonHead(MRuleId),
    /// A head-last compounding rule does not begin its output with every non-head part unchanged and in order.
    HeadLastChangesLeftMember(MRuleId),
    /// An affix rule belongs to a different character table or lacks precomputed facts.
    AffixTableMismatch(MRuleId),
    /// An affix rule inserts material before the stem.
    AffixPrependsToHead(MRuleId),
    /// An affix rule does not copy its whole input unchanged.
    AffixChangesStem(MRuleId),
}

impl HeadGateRefusal {
    /// Human-readable reason the gate stays off.
    pub fn reason(self) -> &'static str {
        match self {
            HeadGateRefusal::NonPlainStratumBelow => {
                "an earlier stratum has phonology or strata differ in character table"
            }
            HeadGateRefusal::RuleGivesHeadFeature(_) => {
                "a rule can add one of the gated rule's head productivity features"
            }
            HeadGateRefusal::CompoundChangesHead(_) => {
                "a compounding rule does not copy its head unchanged and in order"
            }
            HeadGateRefusal::HeadLastTakesAffixedNonHead(_) => {
                "a head-last compounding rule accepts an affixed non-head member"
            }
            HeadGateRefusal::HeadLastUnrestrictedNonHead(_) => {
                "a head-last compounding rule does not restrict its non-head member"
            }
            HeadGateRefusal::HeadLastChangesLeftMember(_) => {
                "a head-last compounding rule does not copy its left member unchanged at the start"
            }
            HeadGateRefusal::AffixTableMismatch(_) => {
                "an affix rule uses a different character table or lacks precomputed facts"
            }
            HeadGateRefusal::AffixPrependsToHead(_) => {
                "an affix rule inserts material before the stem"
            }
            HeadGateRefusal::AffixChangesStem(_) => {
                "an affix rule does not copy its whole input unchanged"
            }
        }
    }
}

/// The roots one of which must start the head `rule`'s split in `stratum` leaves for it to lead to a word, or `None` when the grammar lets something else stand there, or lets the head get its feature some other way.
pub fn head_gate(
    g: &Grammar,
    facts: &GrammarFacts,
    stratum: StratumId,
    rule: MRuleId,
) -> Option<EdgeRoots> {
    head_gate_checked(g, facts, stratum, rule).and_then(Result::ok)
}

/// Result of checking whether `rule` in `stratum` may use `compound_head_gate`; `None` when `rule` is not a compounding rule with head productivity restrictions.
pub fn head_gate_checked(
    g: &Grammar,
    facts: &GrammarFacts,
    stratum: StratumId,
    rule: MRuleId,
) -> Option<Result<EdgeRoots, HeadGateRefusal>> {
    let MorphRuleDef::Compounding(def) = &g.mrules[rule.0 as usize] else {
        return None;
    };
    let head = &def.head_prod_restrictions_mpr;
    if head.is_empty() {
        return None;
    }
    let Some(table) = facts.plain_below(stratum) else {
        return Some(Err(HeadGateRefusal::NonPlainStratumBelow));
    };
    let pos_reach = pos_reach_for(
        g,
        facts,
        stratum,
        rule,
        def.head_required_syn_fs,
        def.max_apps,
    );
    let mut left = Vec::new();
    for s in 0..=stratum.0 as usize {
        for &id in facts.stratum_rules(StratumId(s as u8)) {
            let mrule = &g.mrules[id.0 as usize];
            let reachable_pos = rule_out_pos(g, mrule).unwrap_or(u64::MAX) & pos_reach != 0;
            match mrule {
                MorphRuleDef::Compounding(other) => {
                    if !reachable_pos {
                        if id == rule {
                            if let Some(why) = compound_head_refusal(g, table, id, head, other) {
                                return Some(Err(why));
                            }
                        }
                        continue;
                    }
                    match compound_refusal(g, table, id, head, other, id == rule) {
                        Ok(Some(asked)) => {
                            if !left.contains(&asked) {
                                left.push(asked);
                            }
                        }
                        Ok(None) => {}
                        Err(why) => return Some(Err(why)),
                    }
                }
                affix => {
                    if !reachable_pos {
                        continue;
                    }
                    if let Some(why) = affix_refusal(facts, id, table, head, affix, true) {
                        return Some(Err(why));
                    }
                }
            }
        }
    }
    Some(Ok(EdgeRoots {
        head: head.clone(),
        pos_reach,
        left,
    }))
}

/// Whether an affix rule can neither give a word a feature of `features` nor, undone, change anything inside the stem, or with `stem_at_start` put anything left of it.
pub(super) fn affix_keeps(
    facts: &GrammarFacts,
    id: MRuleId,
    table: TableId,
    features: &MprSet,
    rule: &MorphRuleDef,
    stem_at_start: bool,
) -> bool {
    affix_refusal(facts, id, table, features, rule, stem_at_start).is_none()
}

fn affix_refusal(
    facts: &GrammarFacts,
    id: MRuleId,
    table: TableId,
    features: &MprSet,
    rule: &MorphRuleDef,
    stem_at_start: bool,
) -> Option<HeadGateRefusal> {
    let allomorphs = match rule {
        MorphRuleDef::AffixProcess(def) => &def.allomorphs,
        MorphRuleDef::Realizational(def) => &def.allomorphs,
        MorphRuleDef::Compounding(_) => return Some(HeadGateRefusal::AffixChangesStem(id)),
    };
    let allo_facts = facts.rule_affixes(id);
    for (idx, allo) in allomorphs.iter().enumerate() {
        if features.overlaps(&allo.out_mpr) {
            return Some(HeadGateRefusal::RuleGivesHeadFeature(id));
        }
        let Some(af) = allo_facts.get(idx) else {
            return Some(HeadGateRefusal::AffixTableMismatch(id));
        };
        if af.table != table {
            return Some(HeadGateRefusal::AffixTableMismatch(id));
        }
        // An allomorph whose pattern does not compile is never undone.
        let Some(material) = af.inserted_material.as_ref() else {
            continue;
        };
        if stem_at_start && material.pre != 0 {
            return Some(HeadGateRefusal::AffixPrependsToHead(id));
        }
        if !af.copies_whole_input {
            return Some(HeadGateRefusal::AffixChangesStem(id));
        }
    }
    None
}

/// Refusal reason when `rule` gives a head feature, changes its head, or can put anything but an unchanged bare root of a restricted kind left of the gated head; otherwise what it asks of a left member that can stand there, if it can have one.
fn compound_refusal(
    g: &Grammar,
    table: TableId,
    id: MRuleId,
    head: &MprSet,
    rule: &CompoundingRuleDef,
    gated: bool,
) -> Result<Option<(FsId, MprSet)>, HeadGateRefusal> {
    if let Some(why) = compound_head_refusal(g, table, id, head, rule) {
        return Err(why);
    }
    // Applied once, the gated rule never meets its own output as a head.
    let once = gated && rule.max_apps <= 1;
    if once || rule.subrules.iter().all(head_first) {
        return Ok(None);
    }
    // An affixed left member is tested after its affixes, which can change both kinds of feature.
    if rule_takes_affixed_non_head(rule) {
        return Err(HeadGateRefusal::HeadLastTakesAffixedNonHead(id));
    }
    let required = rule.non_head_required_syn_fs;
    let restrictions = &rule.non_head_prod_restrictions_mpr;
    // Any root at all: the walk would turn down next to nothing.
    if g.fs_interner.get(required).is_empty() && restrictions.is_empty() {
        return Err(HeadGateRefusal::HeadLastUnrestrictedNonHead(id));
    }
    if rule
        .subrules
        .iter()
        .all(|sr| head_first(sr) || copies_left_member(g, table, sr))
    {
        Ok(Some((required, restrictions.clone())))
    } else {
        Err(HeadGateRefusal::HeadLastChangesLeftMember(id))
    }
}

/// Whether a compounding rule can neither give a word a feature of `features` nor, undone, change its head.
pub(super) fn compound_keeps_head(
    g: &Grammar,
    table: TableId,
    features: &MprSet,
    rule: &CompoundingRuleDef,
) -> bool {
    compound_head_refusal(g, table, MRuleId(0), features, rule).is_none()
}

fn compound_head_refusal(
    g: &Grammar,
    table: TableId,
    id: MRuleId,
    features: &MprSet,
    rule: &CompoundingRuleDef,
) -> Option<HeadGateRefusal> {
    if features.overlaps(&rule.output_prod_restrictions_mpr) {
        return Some(HeadGateRefusal::RuleGivesHeadFeature(id));
    }
    for sr in &rule.subrules {
        if features.overlaps(&sr.out_mpr) {
            return Some(HeadGateRefusal::RuleGivesHeadFeature(id));
        }
        if !copies_head(g, table, sr) {
            return Some(HeadGateRefusal::CompoundChangesHead(id));
        }
    }
    None
}

fn is_head(action: &OutputAction) -> bool {
    matches!(
        action,
        OutputAction::Copy(PartRef::Head(_)) | OutputAction::Modify(PartRef::Head(_), _)
    )
}

/// Whether the output holds every head part once, in order, unchanged and without a break.
fn copies_head(g: &Grammar, table: TableId, sr: &CompoundingSubruleDef) -> bool {
    let Some(first) = sr.rhs.iter().position(is_head) else {
        return false;
    };
    sr.rhs.iter().filter(|a| is_head(a)).count() == sr.head_lhs.len()
        && sr.head_lhs.iter().enumerate().all(|(i, part)| {
            matches!(sr.rhs.get(first + i), Some(OutputAction::Copy(PartRef::Head(at))) if *at as usize == i)
                && empty_capture_restores_nothing(g, table, part)
        })
}

/// Whether the output begins with every non-head part, once, in order, unchanged and without a break.
fn copies_left_member(g: &Grammar, table: TableId, sr: &CompoundingSubruleDef) -> bool {
    let of_non_head = |a: &&OutputAction| {
        matches!(
            a,
            OutputAction::Copy(PartRef::NonHead(_)) | OutputAction::Modify(PartRef::NonHead(_), _)
        )
    };
    !sr.non_head_lhs.is_empty()
        && sr.rhs.iter().filter(of_non_head).count() == sr.non_head_lhs.len()
        && sr.non_head_lhs.iter().enumerate().all(|(i, part)| {
            matches!(sr.rhs.get(i), Some(OutputAction::Copy(PartRef::NonHead(at))) if *at as usize == i)
                && empty_capture_restores_nothing(g, table, part)
        })
}

/// Whether nothing comes before the head in the output.
fn head_first(sr: &CompoundingSubruleDef) -> bool {
    sr.rhs.first().is_some_and(is_head)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cache::RuleCache;

    fn compound_xml(extra_rules: &str, rule_ids: &str, head_mpr: &str) -> String {
        let head_attr = if head_mpr.is_empty() {
            String::new()
        } else {
            format!(r#" headProdRestrictionsMprFeatures="{head_mpr}""#)
        };
        format!(
            r#"<?xml version="1.0" encoding="utf-8"?>
<!DOCTYPE HermitCrabInput SYSTEM "HermitCrabInput.dtd">
<HermitCrabInput><Language><Name>CHG</Name>
<PartsOfSpeech><PartOfSpeech id="n"><Name>n</Name></PartOfSpeech><PartOfSpeech id="v"><Name>v</Name></PartOfSpeech></PartsOfSpeech>
<HeadFeatures/>
<MorphologicalPhonologicalRuleFeatures>
<MorphologicalPhonologicalRuleFeature id="mh">H</MorphologicalPhonologicalRuleFeature>
</MorphologicalPhonologicalRuleFeatures>
<CharacterDefinitionTable id="t"><Name>t</Name><SegmentDefinitions>
<SegmentDefinition id="c_k"><Representations><Representation>k</Representation></Representations></SegmentDefinition>
<SegmentDefinition id="c_a"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
</SegmentDefinitions><BoundaryDefinitions><BoundaryDefinition id="nul"><Representations><Representation>^0</Representation></Representations></BoundaryDefinition></BoundaryDefinitions></CharacterDefinitionTable>
<NaturalClasses><FeatureNaturalClass id="any"><Name>Any</Name></FeatureNaturalClass></NaturalClasses>
<Strata><Stratum characterDefinitionTable="t" morphologicalRuleOrder="unordered" morphologicalRules="{rule_ids}"><Name>M</Name>
<MorphologicalRuleDefinitions>
<CompoundingRule id="cr1" headPartsOfSpeech="n" nonHeadPartsOfSpeech="n" outputPartOfSpeech="n"{head_attr}>
<Name>cr1</Name><CompoundingSubrules><CompoundingSubrule id="cr1_s">
<HeadMorphologicalInput><PhoneticSequence id="h"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="any"/></OptionalSegmentSequence></PhoneticSequence></HeadMorphologicalInput>
<NonHeadMorphologicalInput><PhoneticSequence id="nh"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="any"/></OptionalSegmentSequence></PhoneticSequence></NonHeadMorphologicalInput>
<MorphologicalOutput><CopyFromInput index="h"/><CopyFromInput index="nh"/></MorphologicalOutput>
</CompoundingSubrule></CompoundingSubrules></CompoundingRule>
{extra_rules}
</MorphologicalRuleDefinitions>
<LexicalEntries>
<LexicalEntry id="rn" partOfSpeech="n" ruleFeatures="mh"><Allomorphs><Allomorph id="rn_a"><PhoneticShape>ka</PhoneticShape></Allomorph></Allomorphs><Gloss>rn</Gloss></LexicalEntry>
<LexicalEntry id="rv" partOfSpeech="v" ruleFeatures="mh"><Allomorphs><Allomorph id="rv_a"><PhoneticShape>ka</PhoneticShape></Allomorph></Allomorphs><Gloss>rv</Gloss></LexicalEntry>
</LexicalEntries></Stratum></Strata></Language></HermitCrabInput>"#
        )
    }

    fn prefix_rule(id: &str, req_pos: &str, out_pos: &str, out_mpr: &str) -> String {
        let out_p = if out_pos.is_empty() {
            String::new()
        } else {
            format!(r#" outputPartOfSpeech="{out_pos}""#)
        };
        let out_m = if out_mpr.is_empty() {
            String::new()
        } else {
            format!(r#" MPRFeatures="{out_mpr}""#)
        };
        format!(
            r#"<MorphologicalRule id="{id}" requiredPartsOfSpeech="{req_pos}"{out_p}><Name>{id}</Name><MorphologicalSubrules><MorphologicalSubrule id="{id}_a"><MorphologicalInput><PhoneticSequence id="{id}_s"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="any"/></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput><MorphologicalOutput{out_m}><InsertSegments><PhoneticShape>k</PhoneticShape></InsertSegments><CopyFromInput index="{id}_s"/></MorphologicalOutput></MorphologicalSubrule></MorphologicalSubrules><Gloss>{id}</Gloss></MorphologicalRule>"#
        )
    }

    #[test]
    fn unrelated_pos_rule_does_not_refuse_head_gate() {
        let v_prefix = prefix_rule("vp", "v", "v", "mh");
        let g = pg_grammar::load(&compound_xml(&v_prefix, "cr1 vp", "mh")).expect("loads");
        let cache = RuleCache::build(&g);
        let cr = MRuleId(
            g.mrules
                .iter()
                .position(|r| matches!(r, MorphRuleDef::Compounding(_)))
                .unwrap() as u32,
        );
        let edge = head_gate_checked(&g, cache.facts(), StratumId(0), cr)
            .expect("head-gated")
            .expect("unrelated POS prefix must not refuse");
        let rn = &g.entries[0];
        let rv = &g.entries[1];
        assert!(edge.admits(&g, g.fs_interner.get(rn.syn_fs), &rn.mpr));
        assert!(!edge.admits(&g, g.fs_interner.get(rv.syn_fs), &rv.mpr));
    }

    #[test]
    fn pos_changing_rule_into_head_pos_keeps_source_pos_sound() {
        let v_to_n = prefix_rule("v2n", "v", "n", "");
        let g = pg_grammar::load(&compound_xml(&v_to_n, "cr1 v2n", "mh")).expect("loads");
        let cache = RuleCache::build(&g);
        let cr = MRuleId(
            g.mrules
                .iter()
                .position(|r| matches!(r, MorphRuleDef::Compounding(_)))
                .unwrap() as u32,
        );
        let refused = head_gate_checked(&g, cache.facts(), StratumId(0), cr)
            .expect("head-gated")
            .expect_err("prefix feeding head POS must still refuse");
        assert!(matches!(refused, HeadGateRefusal::AffixPrependsToHead(_)));
    }

    #[test]
    fn pos_changing_copy_rule_admits_backward_reachable_root_pos() {
        let copy_v_to_n = r#"<MorphologicalRule id="v2n" requiredPartsOfSpeech="v" outputPartOfSpeech="n"><Name>v2n</Name><MorphologicalSubrules><MorphologicalSubrule id="v2n_a"><MorphologicalInput><PhoneticSequence id="v2n_s"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="any"/></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput><MorphologicalOutput><CopyFromInput index="v2n_s"/><InsertSegments><PhoneticShape>^0</PhoneticShape></InsertSegments></MorphologicalOutput></MorphologicalSubrule></MorphologicalSubrules><Gloss>v2n</Gloss></MorphologicalRule>"#;
        let g = pg_grammar::load(&compound_xml(copy_v_to_n, "cr1 v2n", "mh")).expect("loads");
        let cache = RuleCache::build(&g);
        let cr = MRuleId(
            g.mrules
                .iter()
                .position(|r| matches!(r, MorphRuleDef::Compounding(_)))
                .unwrap() as u32,
        );
        let edge = head_gate_checked(&g, cache.facts(), StratumId(0), cr)
            .expect("head-gated")
            .expect("copying v->n rule keeps gate on");
        let rn = &g.entries[0];
        let rv = &g.entries[1];
        assert!(edge.admits(&g, g.fs_interner.get(rn.syn_fs), &rn.mpr));
        assert!(edge.admits(&g, g.fs_interner.get(rv.syn_fs), &rv.mpr));
    }
}
