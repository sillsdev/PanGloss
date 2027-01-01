//! Interior-rule layers and the schedules of a stratum (plan 2.4.3, S.4 a).
//!
//! `H` is `id ∪ ⋃ R_r` built eagerly as a plain disjoint union: from the start state one commit
//! leads to the identity mode (no tag) and one to each machine of Recipe T. The commits are removed
//! at build by copying arcs onto the start state (no subset construction), so no instance is ever
//! made by an epsilon move and one product step is one arc. The tag `rule(r)` sits on every arc
//! that leaves a machine's start by something other than a faithful self-loop (the application's
//! first non-faithful arc). Faithful self-loops of the start state lead to a private waiting state
//! of the machine, untagged, so a rule is tagged only once it has started. An application with no
//! non-faithful arc leaves no tag there, so such a rule has a tagged epsilon self-loop on the start
//! (plan S.4 e): a superset.
//!
//! This is the commit-at-start form of revision 6 with the start condition of S.4 a. An Unordered
//! stratum partitions its interior rules by POS-connected component (`pos_interior_components`)
//! and builds `(Z ∘ H_c) ∘ Z` for `c < max_i A_i`, where `H_c` holds only components with `c < A_i`.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use pg_cascade::{BuildMeter, BuildRefused, Input, NfaBuilder, NfaLayer, Output, Tag, TokenSet};
use pg_featstruct::{FeatureValue, FsId};
use pg_grammar::model::{Grammar, MRuleId, MorphRuleDef};

use super::recipe::{In, Machine, Out};

/// One rule's machines: `(allomorph index, machine)`.
pub struct HRule {
    pub rule: MRuleId,
    pub machines: Vec<(usize, Machine)>,
}

pub struct HBuilt {
    pub layer: NfaLayer,
    /// The rules with a member in this layer.
    pub members: BTreeSet<MRuleId>,
    /// `(rule, allomorph)` of every machine in the layer.
    pub placed: BTreeSet<(MRuleId, usize)>,
}

/// How a rule's `syn_fs` constrains or overwrites the word's `pos` feature.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PosConstraint {
    /// Absent: matches every POS and leaves POS unchanged.
    Any,
    /// Symbolic bitset (`0` matches only absent `pos` during `unify`, and fails against any present `pos`).
    Set(u64),
    /// Non-symbolic POS value: fall back to merging all components.
    Unknown,
}

fn pos_constraint(g: &Grammar, fs_id: FsId) -> PosConstraint {
    let pos_fid = g.syn_features.pos;
    for (fid, val) in g.fs_interner.get(fs_id).entries() {
        if *fid == pos_fid {
            return match val {
                FeatureValue::Symbolic(bits) => PosConstraint::Set(bits.0),
                FeatureValue::Complex(_) => PosConstraint::Unknown,
            };
        }
    }
    PosConstraint::Any
}

fn rule_pos(g: &Grammar, id: MRuleId) -> (PosConstraint, PosConstraint) {
    match &g.mrules[id.0 as usize] {
        MorphRuleDef::AffixProcess(a) => (
            pos_constraint(g, a.required_syn_fs),
            pos_constraint(g, a.out_syn_fs),
        ),
        MorphRuleDef::Realizational(r) => (
            pos_constraint(g, r.required_syn_fs),
            pos_constraint(g, r.real_fs),
        ),
        MorphRuleDef::Compounding(c) => (
            pos_constraint(g, c.head_required_syn_fs),
            pos_constraint(g, c.out_syn_fs),
        ),
    }
}

struct BitUf {
    parent: [u8; 64],
}

impl BitUf {
    fn new() -> Self {
        let mut parent = [0u8; 64];
        for (i, p) in parent.iter_mut().enumerate() {
            *p = i as u8;
        }
        Self { parent }
    }

    fn find(&mut self, mut x: u8) -> u8 {
        while self.parent[x as usize] != x {
            let p = self.parent[x as usize];
            self.parent[x as usize] = self.parent[p as usize];
            x = p;
        }
        x
    }

    fn union(&mut self, a: u8, b: u8) {
        let ra = self.find(a);
        let rb = self.find(b);
        if ra != rb {
            if ra < rb {
                self.parent[rb as usize] = ra;
            } else {
                self.parent[ra as usize] = rb;
            }
        }
    }

    fn union_mask(&mut self, mask: u64) -> Option<u8> {
        if mask == 0 {
            return None;
        }
        let anchor = mask.trailing_zeros() as u8;
        let mut rest = mask & (mask - 1);
        while rest != 0 {
            let bit = rest.trailing_zeros() as u8;
            self.union(anchor, bit);
            rest &= rest - 1;
        }
        Some(anchor)
    }
}

#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ComponentFault {
    /// Drops non-interior rules when building POS-connected components.
    IgnoreNonInteriorBridges,
    /// Drops the merge-all rule for unconstrained interior rules.
    IgnoreUnconstrainedInterior,
}

#[cfg(test)]
std::thread_local! {
    pub(crate) static COMPONENT_FAULT: std::cell::Cell<Option<ComponentFault>> =
        const { std::cell::Cell::new(None) };
}

/// Bit 63 in `BitUf` tracks `Set(0)` (matches only absent `pos`); `MAX_PARTS_OF_SPEECH = 63` keeps real POS bits in `0..=62`.
const EMPTY_REQ_BIT: u8 = 63;
const EMPTY_REQ_MASK: u64 = 1u64 << EMPTY_REQ_BIT;

/// Partitions `interior` into POS-connected components over `stratum_rules ∪ interior`.
/// Sound for any initial POS (including absent POS and supplied roots): `unify` narrows POS within
/// `req` (with `Set(0)` matching only absent `pos`), and `priority_union` overwrites `pos` with `out`.
/// Bit 63 (`EMPTY_REQ_BIT`) tracks absent-POS `Set(0)` entries; any rule setting bit 63, any
/// unconstrained interior rule, and any `Any -> non-empty` rule merge everything into one component.
pub(crate) fn pos_interior_components(
    g: &Grammar,
    stratum_rules: &[MRuleId],
    interior: &[MRuleId],
) -> Vec<Vec<MRuleId>> {
    if interior.len() <= 1 {
        return if interior.is_empty() {
            Vec::new()
        } else {
            vec![interior.to_vec()]
        };
    }
    #[cfg(test)]
    let fault = COMPONENT_FAULT.with(std::cell::Cell::get);
    #[cfg(not(test))]
    let fault: Option<()> = None;
    let ignore_bridges = {
        #[cfg(test)]
        {
            fault == Some(ComponentFault::IgnoreNonInteriorBridges)
        }
        #[cfg(not(test))]
        {
            let _ = fault;
            false
        }
    };
    let ignore_unconstrained = {
        #[cfg(test)]
        {
            fault == Some(ComponentFault::IgnoreUnconstrainedInterior)
        }
        #[cfg(not(test))]
        {
            false
        }
    };
    let mut uf = BitUf::new();
    let mut merge_all = false;
    for &id in stratum_rules.iter().chain(interior.iter()) {
        if ignore_bridges && !interior.contains(&id) {
            continue;
        }
        let (req, out) = rule_pos(g, id);
        match (req, out) {
            (PosConstraint::Unknown, _) | (_, PosConstraint::Unknown) => {
                merge_all = true;
                break;
            }
            (PosConstraint::Set(rm), PosConstraint::Set(om)) if (rm | om) & EMPTY_REQ_MASK != 0 => {
                merge_all = true;
                break;
            }
            (PosConstraint::Set(rm), PosConstraint::Any) if rm & EMPTY_REQ_MASK != 0 => {
                merge_all = true;
                break;
            }
            (PosConstraint::Any, PosConstraint::Set(om)) if om & EMPTY_REQ_MASK != 0 => {
                merge_all = true;
                break;
            }
            (PosConstraint::Any, PosConstraint::Any) => {}
            (PosConstraint::Any, PosConstraint::Set(om)) => {
                if om != 0 {
                    merge_all = true;
                    break;
                }
            }
            (PosConstraint::Set(0), PosConstraint::Any) => {}
            (PosConstraint::Set(0), PosConstraint::Set(om)) => {
                if let Some(oa) = uf.union_mask(om) {
                    uf.union(EMPTY_REQ_BIT, oa);
                }
            }
            (PosConstraint::Set(rm), PosConstraint::Any) => {
                uf.union_mask(rm);
            }
            (PosConstraint::Set(rm), PosConstraint::Set(om)) => {
                if let Some(ra) = uf.union_mask(rm) {
                    if let Some(oa) = uf.union_mask(om) {
                        uf.union(ra, oa);
                    }
                }
            }
        }
    }
    if !merge_all && !ignore_unconstrained {
        for &id in interior {
            if matches!(
                rule_pos(g, id).0,
                PosConstraint::Any | PosConstraint::Unknown
            ) {
                merge_all = true;
                break;
            }
        }
    }
    if merge_all {
        return vec![interior.to_vec()];
    }
    let mut by_root: BTreeMap<u8, Vec<MRuleId>> = BTreeMap::new();
    let mut isolated: Vec<Vec<MRuleId>> = Vec::new();
    for &id in interior {
        match rule_pos(g, id).0 {
            PosConstraint::Set(0) => {
                let root = uf.find(EMPTY_REQ_BIT);
                by_root.entry(root).or_default().push(id);
            }
            PosConstraint::Set(rm) => {
                let root = uf.find(rm.trailing_zeros() as u8);
                by_root.entry(root).or_default().push(id);
            }
            PosConstraint::Any | PosConstraint::Unknown => {
                if ignore_unconstrained {
                    isolated.push(vec![id]);
                } else {
                    unreachable!("merge_all already handled unconstrained interior rules");
                }
            }
        }
    }
    let mut components: Vec<Vec<MRuleId>> = by_root.into_values().collect();
    components.extend(isolated);
    components
}

fn is_loop(arc: &super::recipe::RArc, start: usize, boundaries: &[u32]) -> bool {
    if arc.from != start || arc.to != start {
        return false;
    }
    match (&arc.input, arc.output) {
        (In::Set(_), Out::Same) => true,
        (In::Set(s), Out::Eps) => s.iter().all(|t| boundaries.contains(t)),
        _ => false,
    }
}

pub fn build_h(
    name: &str,
    universe: u32,
    boundaries: &[u32],
    rules: &[HRule],
    meter: &mut BuildMeter,
) -> Result<HBuilt, BuildRefused> {
    let refs: Vec<&HRule> = rules.iter().collect();
    build_h_refs(name, universe, boundaries, &refs, meter)
}

/// `build_h` over borrowed rules so a stratum's per-step layers can share compiled machines.
pub fn build_h_refs(
    name: &str,
    universe: u32,
    boundaries: &[u32],
    rules: &[&HRule],
    meter: &mut BuildMeter,
) -> Result<HBuilt, BuildRefused> {
    let mut b = NfaBuilder::new(name, universe, meter);
    let start = b.add_state(true)?;
    b.set_start(start);
    let id_state = b.add_state(true)?;
    let all = b.add_set(TokenSet::full(universe))?;
    b.add_arc(start, Input::Class(all), Output::Same, id_state, &[], 0, 0)?;
    b.add_arc(
        id_state,
        Input::Class(all),
        Output::Same,
        id_state,
        &[],
        0,
        0,
    )?;
    if !boundaries.is_empty() {
        let bs = b.add_set(TokenSet::from_tokens(universe, boundaries))?;
        b.add_arc(start, Input::Class(bs), Output::Eps, id_state, &[], 0, 0)?;
        b.add_arc(id_state, Input::Class(bs), Output::Eps, id_state, &[], 0, 0)?;
    }
    let mut sets: HashMap<Vec<u32>, u32> = HashMap::new();
    let mut members = BTreeSet::new();
    let mut placed = BTreeSet::new();
    for r in rules {
        let tag = Tag::rule(r.rule.0);
        members.insert(r.rule);
        let mut faithful_only = false;
        for (allomorph, m) in &r.machines {
            placed.insert((r.rule, *allomorph));
            faithful_only |= m.wholly_faithful();
            let states: Vec<u32> = m
                .finals
                .iter()
                .map(|&f| b.add_state(f))
                .collect::<Result<_, _>>()?;
            let waiting = b.add_state(false)?;
            let images: Vec<u32> = m
                .images
                .iter()
                .map(|table| {
                    let mut full = table.clone();
                    full.resize(universe as usize, NfaBuilder::no_image());
                    b.add_image(full)
                })
                .collect::<Result<_, _>>()?;
            let mut class_of = |b: &mut NfaBuilder, v: &Vec<u32>| -> Result<Input, BuildRefused> {
                if let Some(&c) = sets.get(v) {
                    return Ok(Input::Class(c));
                }
                let c = b.add_set(TokenSet::from_tokens(universe, v))?;
                sets.insert(v.clone(), c);
                Ok(Input::Class(c))
            };
            for a in &m.arcs {
                let input = match &a.input {
                    In::Eps => Input::Eps,
                    In::Set(v) => class_of(&mut b, v)?,
                };
                let output = match a.output {
                    Out::Eps => Output::Eps,
                    Out::Same => Output::Same,
                    Out::Tok(t) => Output::Tok(t),
                    Out::Image(k) => Output::Image(images[k as usize]),
                };
                // The machine's own arcs, untagged: the state is already inside an application.
                b.add_arc(states[a.from], input, output, states[a.to], &[], 0, 0)?;
                if a.from == m.start {
                    if is_loop(a, m.start, boundaries) {
                        // Waiting: still faithful, no instance yet.
                        b.add_arc(start, input, output, waiting, &[], 0, 0)?;
                        b.add_arc(waiting, input, output, waiting, &[], 0, 0)?;
                    } else {
                        b.add_arc(start, input, output, states[a.to], &[tag], 0, 0)?;
                        b.add_arc(waiting, input, output, states[a.to], &[tag], 0, 0)?;
                    }
                }
            }
        }
        if faithful_only {
            b.add_arc(start, Input::Eps, Output::Eps, start, &[tag], 0, 0)?;
        }
    }
    Ok(HBuilt {
        layer: b.finish(),
        members,
        placed,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cascade_analyzer::{CascadeAnalyzer, CascadeStatus};
    use crate::cascade_intersect::build::build_cascade;
    use pg_cascade::BuildMeter;
    use pg_featstruct::{FeatureStructBuilder, SymbolBits};
    use pg_parse::Morpher;
    use std::sync::Arc;

    fn test_xml(extra_rules: &str, morph_rule_ids: &str, template_xml: &str) -> String {
        format!(
            "<?xml version=\"1.0\" encoding=\"utf-8\"?><HermitCrabInput><Language><Name>poscomp</Name>\
<PartsOfSpeech>\
<PartOfSpeech id=\"posA\"><Name>a</Name></PartOfSpeech>\
<PartOfSpeech id=\"posB\"><Name>b</Name></PartOfSpeech>\
<PartOfSpeech id=\"posC\"><Name>c</Name></PartOfSpeech>\
</PartsOfSpeech>\
<PhonologicalFeatureSystem>\
<SymbolicFeature id=\"f0\"><Name>f0</Name><Symbols><Symbol id=\"f0P\">+</Symbol><Symbol id=\"f0M\">-</Symbol></Symbols></SymbolicFeature>\
<SymbolicFeature id=\"f1\"><Name>f1</Name><Symbols><Symbol id=\"f1P\">+</Symbol><Symbol id=\"f1M\">-</Symbol></Symbols></SymbolicFeature>\
<SymbolicFeature id=\"f2\"><Name>f2</Name><Symbols><Symbol id=\"f2P\">+</Symbol><Symbol id=\"f2M\">-</Symbol></Symbols></SymbolicFeature>\
<SymbolicFeature id=\"f3\"><Name>f3</Name><Symbols><Symbol id=\"f3P\">+</Symbol><Symbol id=\"f3M\">-</Symbol></Symbols></SymbolicFeature>\
</PhonologicalFeatureSystem>\
<CharacterDefinitionTable id=\"t1\"><Name>t1</Name><SegmentDefinitions>\
<SegmentDefinition id=\"c0\"><Representations><Representation>a</Representation></Representations><FeatureValue feature=\"f0\" symbolValues=\"f0P\"/><FeatureValue feature=\"f1\" symbolValues=\"f1M\"/><FeatureValue feature=\"f2\" symbolValues=\"f2M\"/><FeatureValue feature=\"f3\" symbolValues=\"f3M\"/></SegmentDefinition>\
<SegmentDefinition id=\"c1\"><Representations><Representation>t</Representation></Representations><FeatureValue feature=\"f0\" symbolValues=\"f0M\"/><FeatureValue feature=\"f1\" symbolValues=\"f1P\"/><FeatureValue feature=\"f2\" symbolValues=\"f2M\"/><FeatureValue feature=\"f3\" symbolValues=\"f3M\"/></SegmentDefinition>\
<SegmentDefinition id=\"c2\"><Representations><Representation>k</Representation></Representations><FeatureValue feature=\"f0\" symbolValues=\"f0M\"/><FeatureValue feature=\"f1\" symbolValues=\"f1M\"/><FeatureValue feature=\"f2\" symbolValues=\"f2P\"/><FeatureValue feature=\"f3\" symbolValues=\"f3M\"/></SegmentDefinition>\
<SegmentDefinition id=\"c3\"><Representations><Representation>s</Representation></Representations><FeatureValue feature=\"f0\" symbolValues=\"f0M\"/><FeatureValue feature=\"f1\" symbolValues=\"f1M\"/><FeatureValue feature=\"f2\" symbolValues=\"f2M\"/><FeatureValue feature=\"f3\" symbolValues=\"f3P\"/></SegmentDefinition>\
</SegmentDefinitions></CharacterDefinitionTable>\
<NaturalClasses><FeatureNaturalClass id=\"ncAny\"><Name>Any</Name></FeatureNaturalClass></NaturalClasses>\
<PhonologicalRuleDefinitions></PhonologicalRuleDefinitions>\
<Strata><Stratum characterDefinitionTable=\"t1\" morphologicalRuleOrder=\"unordered\" morphologicalRules=\"{morph_rule_ids}\"><Name>S</Name>\
<MorphologicalRuleDefinitions>{extra_rules}</MorphologicalRuleDefinitions>{template_xml}\
<LexicalEntries>\
<LexicalEntry id=\"e0\" partOfSpeech=\"posA\"><Allomorphs><Allomorph id=\"e0a\"><PhoneticShape>aa</PhoneticShape></Allomorph></Allomorphs><MorphemeId>Re0</MorphemeId></LexicalEntry>\
<LexicalEntry id=\"e1\" partOfSpeech=\"posC\"><Allomorphs><Allomorph id=\"e1a\"><PhoneticShape>aa</PhoneticShape></Allomorph></Allomorphs><MorphemeId>Re1</MorphemeId></LexicalEntry>\
</LexicalEntries></Stratum></Strata></Language></HermitCrabInput>"
        )
    }

    fn infix_rule(id: &str, pos_attrs: &str, insert: &str, max_apps: u32) -> String {
        format!(
            "<MorphologicalRule id=\"{id}\" {pos_attrs} multipleApplication=\"{max_apps}\"><Name>{id}</Name>\
<MorphologicalSubrules><MorphologicalSubrule id=\"{id}s0\"><MorphologicalInput>\
<PhoneticSequence id=\"{id}p0\"><OptionalSegmentSequence min=\"1\" max=\"-1\"><SimpleContext naturalClass=\"ncAny\"/></OptionalSegmentSequence></PhoneticSequence>\
<PhoneticSequence id=\"{id}p1\"><OptionalSegmentSequence min=\"1\" max=\"-1\"><SimpleContext naturalClass=\"ncAny\"/></OptionalSegmentSequence></PhoneticSequence>\
</MorphologicalInput><MorphologicalOutput>\
<CopyFromInput index=\"{id}p0\"/><InsertSegments><PhoneticShape>{insert}</PhoneticShape></InsertSegments><CopyFromInput index=\"{id}p1\"/>\
</MorphologicalOutput></MorphologicalSubrule></MorphologicalSubrules><MorphemeId>M{id}</MorphemeId></MorphologicalRule>"
        )
    }

    fn suffix_rule(id: &str, pos_attrs: &str, insert: &str) -> String {
        format!(
            "<MorphologicalRule id=\"{id}\" {pos_attrs} multipleApplication=\"1\"><Name>{id}</Name>\
<MorphologicalSubrules><MorphologicalSubrule id=\"{id}s0\"><MorphologicalInput>\
<PhoneticSequence id=\"{id}p0\"><OptionalSegmentSequence min=\"1\" max=\"-1\"><SimpleContext naturalClass=\"ncAny\"/></OptionalSegmentSequence></PhoneticSequence>\
</MorphologicalInput><MorphologicalOutput>\
<CopyFromInput index=\"{id}p0\"/><InsertSegments><PhoneticShape>{insert}</PhoneticShape></InsertSegments>\
</MorphologicalOutput></MorphologicalSubrule></MorphologicalSubrules><MorphemeId>M{id}</MorphemeId></MorphologicalRule>"
        )
    }

    fn with_fault<T>(fault: Option<ComponentFault>, f: impl FnOnce() -> T) -> T {
        struct Reset(Option<ComponentFault>);
        impl Drop for Reset {
            fn drop(&mut self) {
                COMPONENT_FAULT.with(|c| c.set(self.0));
            }
        }
        let prev = COMPONENT_FAULT.with(|c| c.replace(fault));
        let _reset = Reset(prev);
        f()
    }

    fn all_stratum_rules(g: &Grammar) -> Vec<MRuleId> {
        let s = &g.strata[0];
        let mut rules = s.mrules.clone();
        for &tid in &s.templates {
            for slot in &g.templates[tid.0 as usize].slots {
                rules.extend(slot.rules.iter().copied());
            }
        }
        rules
    }

    #[test]
    fn disjoint_pos_cells_stay_separate() {
        let rules = format!(
            "{}{}{}",
            infix_rule("rA1", "requiredPartsOfSpeech=\"posA\"", "t", 1),
            infix_rule("rA2", "requiredPartsOfSpeech=\"posA\"", "k", 1),
            infix_rule("rB", "requiredPartsOfSpeech=\"posB\"", "s", 1),
        );
        let g = pg_grammar::load(&test_xml(&rules, "rA1 rA2 rB", "")).unwrap();
        let comps = pos_interior_components(
            &g,
            &all_stratum_rules(&g),
            &[MRuleId(0), MRuleId(1), MRuleId(2)],
        );
        assert_eq!(comps, vec![vec![MRuleId(0), MRuleId(1)], vec![MRuleId(2)]]);
        let mut meter = BuildMeter::default_limits();
        let (_, acct) = build_cascade(&g, false, &mut meter).unwrap();
        assert_eq!(acct.a_s, vec![(0, 2, 2)]);
        assert_eq!(acct.h_layers, 2);
    }

    #[test]
    fn bridging_edge_rule_merges_only_connected_components_and_fault_misses_word() {
        let rules = format!(
            "{}{}{}{}",
            infix_rule("rA", "requiredPartsOfSpeech=\"posA\"", "t", 1),
            suffix_rule(
                "bridge",
                "requiredPartsOfSpeech=\"posA\" outputPartOfSpeech=\"posB\"",
                "k"
            ),
            infix_rule("rB", "requiredPartsOfSpeech=\"posB\"", "s", 1),
            infix_rule("rC", "requiredPartsOfSpeech=\"posC\"", "t", 1),
        );
        let g = Arc::new(pg_grammar::load(&test_xml(&rules, "rA bridge rB rC", "")).unwrap());
        let interior = [MRuleId(0), MRuleId(2), MRuleId(3)];
        let comps = pos_interior_components(&g, &all_stratum_rules(&g), &interior);
        assert_eq!(comps, vec![vec![MRuleId(0), MRuleId(2)], vec![MRuleId(3)]]);

        let morpher = Morpher::new(g.clone(), 200_000);
        assert!(!morpher.parse_word("atask").structured.is_empty());

        let mut meter = BuildMeter::default_limits();
        let (layers, acct) = build_cascade(&g, false, &mut meter).unwrap();
        assert_eq!(acct.a_s, vec![(0, 2, 2)]);
        let got = CascadeAnalyzer::new(layers).analyze(&g, &morpher, "atask");
        assert_eq!(got.status, CascadeStatus::Complete);
        assert!(!got.proposal.empty && !got.analyses.is_empty());

        // Mutation: ignoring non-interior bridges splits rA and rB (a_s drops to 1) and misses `atask`.
        with_fault(Some(ComponentFault::IgnoreNonInteriorBridges), || {
            let bad_comps = pos_interior_components(&g, &all_stratum_rules(&g), &interior);
            assert_eq!(bad_comps.len(), 3);
            let mut meter = BuildMeter::default_limits();
            let (bad_layers, bad_acct) = build_cascade(&g, false, &mut meter).unwrap();
            assert_eq!(bad_acct.a_s, vec![(0, 1, 1)]);
            let bad_got = CascadeAnalyzer::new(bad_layers).analyze(&g, &morpher, "atask");
            assert!(bad_got.proposal.empty && bad_got.analyses.is_empty());
        });
    }

    #[test]
    fn unconstrained_interior_rule_merges_all_and_fault_misses_word() {
        let rules = format!(
            "{}{}{}",
            infix_rule("rA", "requiredPartsOfSpeech=\"posA\"", "t", 1),
            infix_rule("rB", "requiredPartsOfSpeech=\"posB\"", "k", 1),
            infix_rule("rAny", "", "s", 1),
        );
        let g = Arc::new(pg_grammar::load(&test_xml(&rules, "rA rB rAny", "")).unwrap());
        let interior = [MRuleId(0), MRuleId(1), MRuleId(2)];
        let comps = pos_interior_components(&g, &all_stratum_rules(&g), &interior);
        assert_eq!(comps, vec![vec![MRuleId(0), MRuleId(1), MRuleId(2)]]);

        let morpher = Morpher::new(g.clone(), 200_000);
        assert!(!morpher.parse_word("atsa").structured.is_empty());

        let mut meter = BuildMeter::default_limits();
        let (layers, acct) = build_cascade(&g, false, &mut meter).unwrap();
        assert_eq!(acct.a_s, vec![(0, 3, 3)]);
        let got = CascadeAnalyzer::new(layers).analyze(&g, &morpher, "atsa");
        assert_eq!(got.status, CascadeStatus::Complete);
        assert!(!got.proposal.empty && !got.analyses.is_empty());

        // Mutation: ignoring unconstrained interior rules isolates rAny (a_s drops to 1) and misses `atsa`.
        with_fault(Some(ComponentFault::IgnoreUnconstrainedInterior), || {
            let bad_comps = pos_interior_components(&g, &all_stratum_rules(&g), &interior);
            assert_eq!(bad_comps.len(), 3);
            let mut meter = BuildMeter::default_limits();
            let (bad_layers, bad_acct) = build_cascade(&g, false, &mut meter).unwrap();
            assert_eq!(bad_acct.a_s, vec![(0, 1, 1)]);
            let bad_got = CascadeAnalyzer::new(bad_layers).analyze(&g, &morpher, "atsa");
            assert!(bad_got.proposal.empty && bad_got.analyses.is_empty());
        });
    }

    #[test]
    fn bridging_compounding_and_template_slot_rules_merge_components() {
        let comp_rule = "<CompoundingRule id=\"cr0\" blockable=\"false\" multipleApplication=\"1\" \
headPartsOfSpeech=\"posA\" nonHeadPartsOfSpeech=\"posA\" outputPartOfSpeech=\"posB\"><Name>cr0</Name>\
<CompoundingSubrules><CompoundingSubrule>\
<HeadMorphologicalInput><PhoneticSequence id=\"h0\"><OptionalSegmentSequence min=\"1\" max=\"-1\"><SimpleContext naturalClass=\"ncAny\"/></OptionalSegmentSequence></PhoneticSequence></HeadMorphologicalInput>\
<NonHeadMorphologicalInput><PhoneticSequence id=\"n0\"><OptionalSegmentSequence min=\"1\" max=\"-1\"><SimpleContext naturalClass=\"ncAny\"/></OptionalSegmentSequence></PhoneticSequence></NonHeadMorphologicalInput>\
<MorphologicalOutput><CopyFromInput index=\"h0\"/><CopyFromInput index=\"n0\"/></MorphologicalOutput>\
</CompoundingSubrule></CompoundingSubrules></CompoundingRule>";
        let rules = format!(
            "{}{}{}{comp_rule}",
            infix_rule("rA", "requiredPartsOfSpeech=\"posA\"", "t", 1),
            infix_rule("rB", "requiredPartsOfSpeech=\"posB\"", "s", 1),
            infix_rule("rC", "requiredPartsOfSpeech=\"posC\"", "k", 1),
        );
        let g = pg_grammar::load(&test_xml(&rules, "rA rB rC cr0", "")).unwrap();
        let comps = pos_interior_components(
            &g,
            &all_stratum_rules(&g),
            &[MRuleId(0), MRuleId(1), MRuleId(2)],
        );
        assert_eq!(comps, vec![vec![MRuleId(0), MRuleId(1)], vec![MRuleId(2)]]);

        let t_rules = format!(
            "{}{}{}{}",
            infix_rule("rA", "requiredPartsOfSpeech=\"posA\"", "t", 1),
            infix_rule("rB", "requiredPartsOfSpeech=\"posB\"", "s", 1),
            infix_rule("rC", "requiredPartsOfSpeech=\"posC\"", "k", 1),
            suffix_rule(
                "slotBridge",
                "requiredPartsOfSpeech=\"posA\" outputPartOfSpeech=\"posB\"",
                "k"
            ),
        );
        let tmpl = "<AffixTemplates><AffixTemplate><Name>t</Name><Slot optional=\"true\" morphologicalRules=\"slotBridge\"><Name>s0</Name></Slot></AffixTemplate></AffixTemplates>";
        let g = pg_grammar::load(&test_xml(&t_rules, "rA rB rC", tmpl)).unwrap();
        let comps = pos_interior_components(
            &g,
            &all_stratum_rules(&g),
            &[MRuleId(0), MRuleId(1), MRuleId(2)],
        );
        assert_eq!(comps, vec![vec![MRuleId(0), MRuleId(1)], vec![MRuleId(2)]]);
    }

    #[test]
    fn edge_rule_pos_shapes_handle_any_multibit_empty_and_complex_values() {
        // Any -> Any edge rule preserves POS and does not merge disjoint cells.
        let rules = format!(
            "{}{}{}",
            infix_rule("rA", "requiredPartsOfSpeech=\"posA\"", "t", 1),
            infix_rule("rB", "requiredPartsOfSpeech=\"posB\"", "s", 1),
            suffix_rule("free", "", "k"),
        );
        let g = pg_grammar::load(&test_xml(&rules, "rA rB free", "")).unwrap();
        assert_eq!(
            pos_interior_components(&g, &all_stratum_rules(&g), &[MRuleId(0), MRuleId(1)]),
            vec![vec![MRuleId(0)], vec![MRuleId(1)]]
        );

        // Any -> posB edge rule merges all components.
        let rules = format!(
            "{}{}{}",
            infix_rule("rA", "requiredPartsOfSpeech=\"posA\"", "t", 1),
            infix_rule("rB", "requiredPartsOfSpeech=\"posB\"", "s", 1),
            suffix_rule("toB", "outputPartOfSpeech=\"posB\"", "k"),
        );
        let g = pg_grammar::load(&test_xml(&rules, "rA rB toB", "")).unwrap();
        assert_eq!(
            pos_interior_components(&g, &all_stratum_rules(&g), &[MRuleId(0), MRuleId(1)]),
            vec![vec![MRuleId(0), MRuleId(1)]]
        );

        // Multi-bit req merges its bits while leaving posC separate.
        let rules = format!(
            "{}{}{}{}",
            infix_rule("rA", "requiredPartsOfSpeech=\"posA\"", "t", 1),
            infix_rule("rB", "requiredPartsOfSpeech=\"posB\"", "s", 1),
            infix_rule("rC", "requiredPartsOfSpeech=\"posC\"", "k", 1),
            suffix_rule("both", "requiredPartsOfSpeech=\"posA posB\"", "k"),
        );
        let g = pg_grammar::load(&test_xml(&rules, "rA rB rC both", "")).unwrap();
        assert_eq!(
            pos_interior_components(
                &g,
                &all_stratum_rules(&g),
                &[MRuleId(0), MRuleId(1), MRuleId(2)]
            ),
            vec![vec![MRuleId(0), MRuleId(1)], vec![MRuleId(2)]]
        );

        // Empty req (Set(0)) with Any out stays isolated; empty out (Set(0)) does not merge; Complex falls back to merge-all.
        let rules = format!(
            "{}{}{}",
            infix_rule("rA", "requiredPartsOfSpeech=\"posA\"", "t", 1),
            infix_rule("rB", "requiredPartsOfSpeech=\"posB\"", "s", 1),
            infix_rule("rC", "requiredPartsOfSpeech=\"posC\"", "k", 1),
        );
        let mut g = pg_grammar::load(&test_xml(&rules, "rA rB rC", "")).unwrap();
        let pos_fid = g.syn_features.pos;
        let empty_fs = {
            let mut b = FeatureStructBuilder::new();
            b.add(pos_fid, FeatureValue::Symbolic(SymbolBits::EMPTY));
            g.fs_interner.intern(b.build())
        };
        if let MorphRuleDef::AffixProcess(ref mut r) = g.mrules[2] {
            r.required_syn_fs = empty_fs;
        }
        assert_eq!(
            pos_interior_components(
                &g,
                &all_stratum_rules(&g),
                &[MRuleId(0), MRuleId(1), MRuleId(2)]
            ),
            vec![vec![MRuleId(0)], vec![MRuleId(1)], vec![MRuleId(2)]]
        );
        if let MorphRuleDef::AffixProcess(ref mut r) = g.mrules[0] {
            r.out_syn_fs = empty_fs;
        }
        assert_eq!(
            pos_interior_components(&g, &all_stratum_rules(&g), &[MRuleId(0), MRuleId(1)]),
            vec![vec![MRuleId(0)], vec![MRuleId(1)]]
        );
        let complex_fs = {
            let mut b = FeatureStructBuilder::new();
            b.add(
                pos_fid,
                FeatureValue::Complex(FeatureStructBuilder::new().build()),
            );
            g.fs_interner.intern(b.build())
        };
        if let MorphRuleDef::AffixProcess(ref mut r) = g.mrules[0] {
            r.out_syn_fs = complex_fs;
        }
        assert_eq!(
            pos_interior_components(&g, &all_stratum_rules(&g), &[MRuleId(0), MRuleId(1)]),
            vec![vec![MRuleId(0), MRuleId(1)]]
        );
    }

    #[test]
    fn empty_req_with_out_pos_bridges_on_absent_pos() {
        use pg_featstruct::{priority_union, unify};

        let rules = format!(
            "{}{}{}{}",
            infix_rule("r0", "outputPartOfSpeech=\"posB\"", "t", 1),
            infix_rule("rB", "requiredPartsOfSpeech=\"posB\"", "s", 1),
            infix_rule("rA", "requiredPartsOfSpeech=\"posA\"", "k", 1),
            suffix_rule("nonInt", "outputPartOfSpeech=\"posB\"", "k"),
        );
        let mut g = pg_grammar::load(&test_xml(&rules, "r0 rB rA nonInt", "")).unwrap();
        let pos_fid = g.syn_features.pos;
        let empty_pos_fs = {
            let mut b = FeatureStructBuilder::new();
            b.add(pos_fid, FeatureValue::Symbolic(SymbolBits::EMPTY));
            g.fs_interner.intern(b.build())
        };
        let pos_a_fs = {
            let mut b = FeatureStructBuilder::new();
            b.add(pos_fid, FeatureValue::Symbolic(SymbolBits::single(0)));
            g.fs_interner.intern(b.build())
        };
        let pos_b_fs = {
            let mut b = FeatureStructBuilder::new();
            b.add(pos_fid, FeatureValue::Symbolic(SymbolBits::single(1)));
            g.fs_interner.intern(b.build())
        };

        // Confirm exact pg-featstruct semantics: Set(0) unifies with absent POS and overwrites to out.
        let empty_pos = g.fs_interner.get(empty_pos_fs);
        let absent_pos = g.fs_interner.get(pg_featstruct::FsId(0));
        let unified = unify(empty_pos, absent_pos).expect("Set(0) unifies with absent POS");
        assert_eq!(
            priority_union(&unified, g.fs_interner.get(pos_b_fs)).get(pos_fid),
            Some(&FeatureValue::Symbolic(SymbolBits::single(1)))
        );
        assert!(unify(empty_pos, g.fs_interner.get(pos_a_fs)).is_none());
        assert!(unify(empty_pos, empty_pos).is_none());

        // Interior r0: (Set(0), Set(posB)) must join interior rB: (Set(posB), Any), leaving rA separate.
        if let MorphRuleDef::AffixProcess(ref mut r) = g.mrules[0] {
            r.required_syn_fs = empty_pos_fs;
        }
        if let MorphRuleDef::AffixProcess(ref mut r) = g.mrules[3] {
            r.required_syn_fs = empty_pos_fs;
            r.out_syn_fs = pos_a_fs;
        }
        let comps = pos_interior_components(
            &g,
            &all_stratum_rules(&g),
            &[MRuleId(0), MRuleId(1), MRuleId(2)],
        );
        // Non-interior nonInt: (Set(0), Set(posA)) joins r0 (Set(0), Set(posB)) so all three merge.
        assert_eq!(comps, vec![vec![MRuleId(0), MRuleId(1), MRuleId(2)]]);

        // Without nonInt in stratum_rules, r0 and rB merge (root bit 1) while rA stays separate (root bit 0).
        let comps_no_edge = pos_interior_components(
            &g,
            &[MRuleId(0), MRuleId(1), MRuleId(2)],
            &[MRuleId(0), MRuleId(1), MRuleId(2)],
        );
        assert_eq!(
            comps_no_edge,
            vec![vec![MRuleId(2)], vec![MRuleId(0), MRuleId(1)]]
        );

        // Non-interior (Set(0), Set(posA | posB)) merges rA and rB while leaving rC separate.
        let rules3 = format!(
            "{}{}{}{}",
            infix_rule("rA", "requiredPartsOfSpeech=\"posA\"", "t", 1),
            infix_rule("rB", "requiredPartsOfSpeech=\"posB\"", "s", 1),
            infix_rule("rC", "requiredPartsOfSpeech=\"posC\"", "k", 1),
            suffix_rule("edge0", "", "k"),
        );
        let mut g3 = pg_grammar::load(&test_xml(&rules3, "rA rB rC edge0", "")).unwrap();
        let intern_pos = |g: &mut Grammar, bits: SymbolBits| {
            let mut b = FeatureStructBuilder::new();
            b.add(pos_fid, FeatureValue::Symbolic(bits));
            g.fs_interner.intern(b.build())
        };
        let empty_pos_fs3 = intern_pos(&mut g3, SymbolBits::EMPTY);
        let pos_a_fs3 = intern_pos(&mut g3, SymbolBits::single(0));
        let pos_ab_fs3 = intern_pos(&mut g3, SymbolBits(0b11));
        if let MorphRuleDef::AffixProcess(ref mut r) = g3.mrules[3] {
            r.required_syn_fs = empty_pos_fs3;
            r.out_syn_fs = pos_ab_fs3;
        }
        let comps3 = pos_interior_components(
            &g3,
            &all_stratum_rules(&g3),
            &[MRuleId(0), MRuleId(1), MRuleId(2)],
        );
        assert_eq!(comps3, vec![vec![MRuleId(0), MRuleId(1)], vec![MRuleId(2)]]);

        // Bit 63 in any POS mask falls back to merge-all instead of colliding with EMPTY_REQ_BIT.
        let bit63_fs3 = intern_pos(&mut g3, SymbolBits::single(63));
        if let MorphRuleDef::AffixProcess(ref mut r) = g3.mrules[3] {
            r.required_syn_fs = bit63_fs3;
            r.out_syn_fs = pos_a_fs3;
        }
        assert_eq!(
            pos_interior_components(
                &g3,
                &all_stratum_rules(&g3),
                &[MRuleId(0), MRuleId(1), MRuleId(2)]
            ),
            vec![vec![MRuleId(0), MRuleId(1), MRuleId(2)]]
        );
    }

    #[test]
    fn interior_rules_not_in_stratum_slice_still_union() {
        let rules = format!(
            "{}{}{}",
            infix_rule(
                "rAB",
                "requiredPartsOfSpeech=\"posA\" outputPartOfSpeech=\"posB\"",
                "t",
                1
            ),
            infix_rule("rB", "requiredPartsOfSpeech=\"posB\"", "s", 1),
            infix_rule("rC", "requiredPartsOfSpeech=\"posC\"", "k", 1),
        );
        let g = pg_grammar::load(&test_xml(&rules, "rAB rB rC", "")).unwrap();
        let comps = pos_interior_components(&g, &[], &[MRuleId(0), MRuleId(1), MRuleId(2)]);
        assert_eq!(comps, vec![vec![MRuleId(0), MRuleId(1)], vec![MRuleId(2)]]);
    }

    #[test]
    fn realizational_real_fs_bridges_pos_components() {
        use pg_grammar::model::RealizationalRuleDef;

        let rules = format!(
            "{}{}{}{}",
            infix_rule("rA", "requiredPartsOfSpeech=\"posA\"", "t", 1),
            infix_rule("rB", "requiredPartsOfSpeech=\"posB\"", "s", 1),
            infix_rule("rC", "requiredPartsOfSpeech=\"posC\"", "k", 1),
            suffix_rule(
                "realBridge",
                "requiredPartsOfSpeech=\"posA\" outputPartOfSpeech=\"posB\"",
                "k"
            ),
        );
        let mut g = pg_grammar::load(&test_xml(&rules, "rA rB rC realBridge", "")).unwrap();
        let MorphRuleDef::AffixProcess(a) = &mut g.mrules[3] else {
            panic!("expected affix process");
        };
        let moved = RealizationalRuleDef {
            morpheme: a.morpheme,
            name: a.name.clone(),
            blockable: a.blockable,
            required_syn_fs: a.required_syn_fs,
            real_fs: a.out_syn_fs,
            allomorphs: std::mem::take(&mut a.allomorphs),
        };
        g.mrules[3] = MorphRuleDef::Realizational(moved);
        let comps = pos_interior_components(
            &g,
            &all_stratum_rules(&g),
            &[MRuleId(0), MRuleId(1), MRuleId(2)],
        );
        assert_eq!(comps, vec![vec![MRuleId(0), MRuleId(1)], vec![MRuleId(2)]]);
    }

    #[test]
    fn unequal_component_bounds_drop_shorter_component_and_reuse_cached_layer() {
        use pg_cascade::{Layer, LayerScratch, TagKind};

        let rules = format!(
            "{}{}{}{}",
            infix_rule("rA1", "requiredPartsOfSpeech=\"posA\"", "t", 1),
            infix_rule("rA2", "requiredPartsOfSpeech=\"posA\"", "k", 1),
            infix_rule("rA3", "requiredPartsOfSpeech=\"posA\"", "s", 1),
            infix_rule("rB", "requiredPartsOfSpeech=\"posB\"", "t", 1),
        );
        let g = pg_grammar::load(&test_xml(&rules, "rA1 rA2 rA3 rB", "")).unwrap();
        let mut meter = BuildMeter::default_limits();
        let (layers, acct) = build_cascade(&g, false, &mut meter).unwrap();
        assert_eq!(acct.a_s, vec![(0, 3, 3)]);
        assert_eq!(acct.h_layers, 3);

        let step_tags = |name: &str| -> (usize, BTreeSet<MRuleId>) {
            let idx = layers
                .names
                .iter()
                .position(|n| n == name)
                .unwrap_or_else(|| panic!("missing layer {name}"));
            let layer = &layers.layers[idx];
            let mut scratch = LayerScratch::default();
            let mut out = BTreeSet::new();
            for s in 0..layer.state_count() as u32 {
                layer.arcs_free(&mut scratch, s, &mut |a| {
                    for t in a.tags {
                        if let Ok(TagKind::Rule(id)) = t.kind() {
                            out.insert(MRuleId(id));
                        }
                    }
                });
            }
            (idx, out)
        };

        let (i0, t0) = step_tags("H 0 step 0");
        let (i1, t1) = step_tags("H 0 step 1");
        let (i2, t2) = step_tags("H 0 step 2");
        assert_eq!(
            t0,
            BTreeSet::from([MRuleId(0), MRuleId(1), MRuleId(2), MRuleId(3)])
        );
        assert_eq!(t1, BTreeSet::from([MRuleId(0), MRuleId(1), MRuleId(2)]));
        assert_eq!(t2, t1);
        assert_eq!(layers.layers[i1], layers.layers[i2]);
        assert_ne!(layers.layers[i0], layers.layers[i1]);
    }
}
