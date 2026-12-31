//! A recorder hears each way a compounding rule fails in synthesis, as the rejection trace's `head_pattern`, `nonhead_pattern`, `head_required_syntactic_features`, `nonhead_required_syntactic_features` and `head_productivity_features`.

#[path = "common/mod.rs"]
mod common;
#[path = "common/stratum_helpers.rs"]
mod stratum_helpers;

use std::cell::RefCell;

use common::{load_alpha_grammar, nat_class};
use pg_featstruct::{FeatId, FeatureStruct, FeatureStructBuilder, FeatureValue, SymbolBits};
use pg_grammar_model::model::{
    CompoundingRuleDef, CompoundingSubruleDef, Grammar, MRuleId, MorphRuleDef, MorphRuleOrder,
    MprId, MprSet, OutputAction, PartRef, Pattern, PatternNode, SimpleContext, StratumDef,
    StratumId, TableId, VarTable,
};
use pg_rules::cache::RuleCache;
use pg_rules::observations::{CompoundMember, Decision, ObservationTrace, Recorder};
use pg_rules::stratum::{
    synthesize_stratum_traced_with_policy, FinalTemplateSynthesisPolicy, WordBudget,
};
use pg_rules::trace::TraceHandle;
use pg_rules::Word;
use pg_shape::{NodeKind, ShapeBuilder};

#[derive(Default)]
struct Heard(RefCell<Vec<String>>);

impl Recorder for Heard {
    fn record(&self, _decision: Decision<'_>) {}

    fn record_at(&self, _word: &Word, decision: Decision<'_>) {
        let side = |member: CompoundMember| match member {
            CompoundMember::Head => "head",
            CompoundMember::NonHead => "nonhead",
        };
        let heard = match decision {
            Decision::CompoundPattern {
                member,
                reject,
                subrule,
                ..
            } => format!(
                "{}_pattern {} {subrule}",
                side(member),
                if reject { "reject" } else { "observe" }
            ),
            Decision::CompoundSyntactic { member, .. } => {
                format!("{}_required_syntactic_features reject", side(member))
            }
            Decision::CompoundHeadProductivity { .. } => {
                "head_productivity_features reject".to_owned()
            }
            _ => return,
        };
        self.0.borrow_mut().push(heard);
    }
}

fn word(g: &Grammar, text: &str, stratum: StratumId) -> Word {
    let t = &g.char_tables[0];
    let seg = pg_grammar_model::segment::segment(t, text).expect("segments");
    let w = g.phon_features.len() as u32;
    let mut b = ShapeBuilder::with_features_capacity(w, seg.len());
    for (_, kind, cd, _) in seg.interior() {
        let mut lanes = vec![u64::MAX; w as usize];
        for (i, &l) in t
            .get(pg_grammar_model::chardef::CharDefId(cd))
            .feature_lanes()
            .iter()
            .enumerate()
        {
            lanes[i] = l;
        }
        if kind == NodeKind::Segment {
            b.push_segment_with_lanes(cd, &lanes);
        }
    }
    Word::new(b.finish(), stratum)
}

fn one_or_more(class: &str, g: &Grammar) -> Pattern {
    Pattern {
        nodes: vec![PatternNode::Quantifier {
            min: 1,
            max: None,
            children: vec![PatternNode::Context(SimpleContext {
                nat_class: nat_class(g, class),
                vars: vec![],
            })],
        }],
    }
}

fn fs(bits: u64) -> FeatureStruct {
    let mut b = FeatureStructBuilder::new();
    b.add(FeatId(0), FeatureValue::Symbolic(SymbolBits(bits)));
    b.build()
}

/// What changes between the cases: the compounding rule's gates and the words it is given.
#[derive(Default)]
struct Case {
    head_class: Option<&'static str>,
    non_head_class: Option<&'static str>,
    head_required: Option<u64>,
    non_head_required: Option<u64>,
    head_prod: bool,
    head_syn: Option<u64>,
    non_head_syn: Option<u64>,
}

fn heard(case: Case) -> Vec<String> {
    let mut g = load_alpha_grammar();
    let head_required_syn_fs = case.head_required.map_or(pg_featstruct::FsId(0), |bits| {
        g.fs_interner.intern(fs(bits))
    });
    let non_head_required_syn_fs = case
        .non_head_required
        .map_or(pg_featstruct::FsId(0), |bits| {
            g.fs_interner.intern(fs(bits))
        });
    let mut head_prod = MprSet::EMPTY;
    if case.head_prod {
        head_prod.insert(MprId(0));
    }
    let subrule = |g: &Grammar| CompoundingSubruleDef {
        vars: VarTable::default(),
        required_mpr: MprSet::EMPTY,
        excluded_mpr: MprSet::EMPTY,
        out_mpr: MprSet::EMPTY,
        head_lhs: vec![one_or_more(case.head_class.unwrap_or("nc_any"), g)],
        non_head_lhs: vec![one_or_more(case.non_head_class.unwrap_or("nc_any"), g)],
        rhs: vec![
            OutputAction::Copy(PartRef::Head(0)),
            OutputAction::Copy(PartRef::NonHead(0)),
        ],
    };
    let r = MRuleId(g.mrules.len() as u32);
    let subrules = vec![subrule(&g)];
    g.mrules.push(MorphRuleDef::Compounding(CompoundingRuleDef {
        xml_id: "compound".into(),
        source_guid: None,
        name: None,
        blockable: false,
        max_apps: 1,
        inflect_before_compounding: false,
        derive_before_compounding: false,
        require_affixed_non_head: false,
        head_required_syn_fs,
        non_head_required_syn_fs,
        out_syn_fs: pg_featstruct::FsId(0),
        head_prod_restrictions_mpr: head_prod,
        non_head_prod_restrictions_mpr: MprSet::EMPTY,
        output_prod_restrictions_mpr: MprSet::EMPTY,
        obligatory_features: vec![],
        subrules,
    }));
    let stratum = StratumId(g.strata.len() as u8);
    g.strata.push(StratumDef {
        name: None,
        table: TableId(0),
        mrule_order: MorphRuleOrder::Linear,
        prules: vec![],
        mrules: vec![r],
        templates: vec![],
        entries: vec![],
    });
    let cache = RuleCache::build(&g);
    let mut input = word(&g, "a", stratum);
    if let Some(bits) = case.head_syn {
        input.syn_fs = fs(bits);
    }
    let mut non_head = word(&g, "a", stratum);
    if let Some(bits) = case.non_head_syn {
        non_head.syn_fs = fs(bits);
    }
    input.non_head_unapplied(non_head);
    input.trail = pg_rules::trail::Trail::from_slots([(Some(r), None)]);
    input.mrule_app_index = 0;
    let heard = Heard::default();
    synthesize_stratum_traced_with_policy(
        &g,
        stratum,
        input,
        &cache,
        &WordBudget::new(usize::MAX),
        FinalTemplateSynthesisPolicy::default(),
        None,
        None,
        &ObservationTrace(&heard),
        TraceHandle::DUMMY,
    );
    heard.0.into_inner()
}

#[test]
fn a_head_that_fails_its_pattern_is_an_observe_then_the_rules_reject() {
    let heard = heard(Case {
        head_class: Some("nc_cons"),
        ..Case::default()
    });
    assert_eq!(heard, ["head_pattern observe 0", "head_pattern reject 0"]);
}

#[test]
fn a_non_head_that_fails_its_pattern_is_an_observe_then_the_rules_reject() {
    let heard = heard(Case {
        non_head_class: Some("nc_cons"),
        ..Case::default()
    });
    assert_eq!(
        heard,
        ["nonhead_pattern observe 0", "nonhead_pattern reject 0"]
    );
}

#[test]
fn a_head_that_fails_the_required_syntactic_features_rejects() {
    let heard = heard(Case {
        head_required: Some(0b01),
        head_syn: Some(0b10),
        ..Case::default()
    });
    assert_eq!(heard, ["head_required_syntactic_features reject"]);
}

#[test]
fn a_non_head_that_fails_the_required_syntactic_features_rejects() {
    let heard = heard(Case {
        non_head_required: Some(0b01),
        non_head_syn: Some(0b10),
        ..Case::default()
    });
    assert_eq!(heard, ["nonhead_required_syntactic_features reject"]);
}

#[test]
fn a_head_that_lacks_the_productivity_feature_rejects() {
    let heard = heard(Case {
        head_prod: true,
        ..Case::default()
    });
    assert_eq!(heard, ["head_productivity_features reject"]);
}

#[test]
fn a_compound_that_passes_every_gate_is_silent() {
    assert!(heard(Case::default()).is_empty());
}
