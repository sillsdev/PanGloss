use std::collections::HashMap;

use pg_grammar_model::sem_op::{
    SemAspect, SemCase, SemClauseLink, SemClusivity, SemDefiniteness, SemDegree, SemGender,
    SemNumber, SemPerson, SemTense,
};

use crate::meaning_node::{
    ArgSlot, Arguments, ClauseNode, CoreMood, DirOp, DiscourseOp, EvidOp, GlossLookup, LexHead,
    MeaningNode, ModHead, ModalOp, ModifierNode, NomHead, NominalNode, PersonSpec, Pivot,
    Predicate, RealizationTier, RealizeResult, TamPol, ValencyOp, WrapOp,
};
use crate::realize::realize_node;
use crate::realize_helpers::indefinite_article;
use crate::word_forms::{Exceptions, Form};

struct MapLookup(HashMap<&'static str, &'static str>);

impl MapLookup {
    fn new(pairs: &[(&'static str, &'static str)]) -> Self {
        Self(pairs.iter().copied().collect())
    }
}

impl GlossLookup for MapLookup {
    fn gloss_of(&self, head: &LexHead) -> Option<String> {
        self.0.get(head.entry.as_str()).map(|s| (*s).to_string())
    }
}

fn test_lookup() -> MapLookup {
    MapLookup::new(&[
        ("v_chant", "chant"),
        ("v_mend", "mend"),
        ("v_walk", "walk"),
        ("v_gaze", "gaze at"),
        ("v_tuck", "tuck into bed"),
        ("v_be_warm", "be warm"),
        ("v_be_fond", "be fond of"),
        ("v_not_guess", "not guess"),
        ("v_not_chant", "not chant"),
        ("v_can", "can"),
        ("v_may", "may"),
        ("v_must", "must"),
        ("v_spot", "spot"),
        ("v_bake", "bake"),
        ("n_hut", "hut"),
        ("n_huts", "huts"),
        ("n_orchard", "orchard"),
        ("n_hour", "hour"),
        ("n_unit", "unit"),
        ("n_euro", "euro"),
        ("n_honest", "honest guide"),
        ("n_crate", "crate"),
        ("n_gas", "gas"),
        ("n_crowd", "people"),
        ("a_bright", "bright"),
        ("a_splendid", "splendid"),
    ])
}

fn test_exceptions() -> Exceptions {
    Exceptions::new(vec![
        ("chant".to_string(), Form::Past, "chanted".to_string()),
        (
            "chant".to_string(),
            Form::PastParticiple,
            "chunt".to_string(),
        ),
        ("gas".to_string(), Form::Plural, "gases".to_string()),
    ])
}

fn lex_head(entry: &str) -> LexHead {
    LexHead {
        entry: entry.to_string(),
        msa: None,
        sense_id: None,
        complex_form_id: None,
        is_proper_name: false,
        root_key: None,
    }
}

fn pron(person: SemPerson, number: Option<SemNumber>, gender: Option<SemGender>) -> ArgSlot {
    ArgSlot::Pron(PersonSpec {
        person: Some(person),
        number,
        gender,
        clusivity: None,
    })
}

fn pron_clus(person: SemPerson, number: SemNumber, clusivity: SemClusivity) -> ArgSlot {
    ArgSlot::Pron(PersonSpec {
        person: Some(person),
        number: Some(number),
        gender: None,
        clusivity: Some(clusivity),
    })
}

fn clause(entry: &str) -> ClauseNode {
    ClauseNode {
        pred: Box::new(Predicate::Lex {
            head: lex_head(entry),
        }),
        pivot: Pivot::Actor,
        args: Arguments::default(),
        tam: TamPol::default(),
        loose_number: None,
        loose_clusivity: None,
    }
}

fn nominal(entry: &str) -> NominalNode {
    NominalNode {
        head: Box::new(NomHead::Lex {
            head: lex_head(entry),
        }),
        definiteness: None,
        number: None,
        owner: None,
        cases: Vec::new(),
        possessive_mark: false,
        loose_clusivity: None,
    }
}

fn modifier(entry: &str) -> ModifierNode {
    ModifierNode {
        head: Box::new(ModHead::Lex {
            head: lex_head(entry),
        }),
        degree: None,
        adverbial: false,
    }
}

fn run(node: MeaningNode) -> RealizeResult {
    realize_node(&node, &test_lookup(), &test_exceptions())
}

#[test]
fn lifted_english_refusals_all_realize_cleanly() {
    // 1. NEG + HAB (present, 3sg, past)
    let mut c = clause("v_chant");
    c.args.actor = Some(pron(SemPerson::First, Some(SemNumber::Singular), None));
    c.tam.negated = true;
    c.tam.aspects = vec![SemAspect::Habitual];
    let r = run(MeaningNode::Clause(c.clone()));
    assert_eq!(r.text, "I do not usually chant");
    assert_eq!(r.tier, RealizationTier::Tier1Direct);

    c.args.actor = Some(pron(SemPerson::Third, Some(SemNumber::Singular), None));
    assert_eq!(
        run(MeaningNode::Clause(c.clone())).text,
        "he/she does not usually chant"
    );

    c.args.actor = Some(pron(SemPerson::First, Some(SemNumber::Singular), None));
    c.tam.tense = Some(SemTense::Past);
    assert_eq!(run(MeaningNode::Clause(c)).text, "I did not usually chant");

    // 2. Q + NEG (present and past)
    let mut c = clause("v_chant");
    c.args.actor = Some(pron(SemPerson::Second, Some(SemNumber::Singular), None));
    c.tam.question = true;
    c.tam.negated = true;
    assert_eq!(
        run(MeaningNode::Clause(c.clone())).text,
        "do you not chant?"
    );
    c.tam.tense = Some(SemTense::Past);
    assert_eq!(run(MeaningNode::Clause(c)).text, "did you not chant?");

    // 3. Q + HAB (present, 3sg, past)
    let mut c = clause("v_chant");
    c.args.actor = Some(pron(SemPerson::Second, Some(SemNumber::Singular), None));
    c.tam.question = true;
    c.tam.aspects = vec![SemAspect::Habitual];
    assert_eq!(
        run(MeaningNode::Clause(c.clone())).text,
        "do you usually chant?"
    );
    c.args.actor = Some(pron(SemPerson::Third, Some(SemNumber::Singular), None));
    assert_eq!(
        run(MeaningNode::Clause(c)).text,
        "does he/she usually chant?"
    );

    // 4. PASS + HAB (present and past)
    let mut c = clause("v_mend");
    c.pivot = Pivot::Passive;
    c.tam.aspects = vec![SemAspect::Habitual];
    c.args.actor = Some(pron(SemPerson::Third, Some(SemNumber::Singular), None));
    assert_eq!(
        run(MeaningNode::Clause(c.clone())).text,
        "he/she is usually mended"
    );
    c.args.actor = Some(pron(SemPerson::Third, Some(SemNumber::Plural), None));
    assert_eq!(
        run(MeaningNode::Clause(c.clone())).text,
        "they are usually mended"
    );
    c.tam.tense = Some(SemTense::Past);
    assert_eq!(run(MeaningNode::Clause(c)).text, "they used to be mended");

    // 5. PASS + IMP (affirmative and negative)
    let mut c = clause("v_mend");
    c.pivot = Pivot::Passive;
    c.tam.mood = Some(CoreMood::Imperative);
    assert_eq!(run(MeaningNode::Clause(c.clone())).text, "be mended");
    c.tam.negated = true;
    assert_eq!(run(MeaningNode::Clause(c)).text, "do not be mended");

    // 6. PASS + INF (affirmative and negative)
    let mut c = clause("v_mend");
    c.pivot = Pivot::Passive;
    c.tam.mood = Some(CoreMood::Infinitive);
    assert_eq!(run(MeaningNode::Clause(c.clone())).text, "to be mended");
    c.tam.negated = true;
    assert_eq!(run(MeaningNode::Clause(c)).text, "not to be mended");

    // 7. COND + PST + PRF (affirmative and negative)
    let mut c = clause("v_chant");
    c.args.actor = Some(pron(SemPerson::First, Some(SemNumber::Singular), None));
    c.tam.mood = Some(CoreMood::Conditional);
    c.tam.tense = Some(SemTense::Past);
    c.tam.aspects = vec![SemAspect::Perfect];
    let r = run(MeaningNode::Clause(c.clone()));
    assert_eq!(r.text, "I would have chunt");
    assert_eq!(r.tier, RealizationTier::Tier1Direct);
    c.tam.negated = true;
    assert_eq!(run(MeaningNode::Clause(c)).text, "I would not have chunt");

    // 8. POSS + OWNER
    let mut n = nominal("n_hut");
    n.owner = Some(pron(SemPerson::First, Some(SemNumber::Singular), None));
    n.possessive_mark = true;
    let r = run(MeaningNode::Nominal(n));
    assert_eq!(r.text, "my hut's");
    assert_eq!(r.tier, RealizationTier::Tier1Direct);
}

#[test]
fn definiteness_articles_and_suppression() {
    assert_eq!(indefinite_article("orchard"), "an");
    assert_eq!(indefinite_article("hour"), "an");
    assert_eq!(indefinite_article("honest"), "an");
    assert_eq!(indefinite_article("unit"), "a");
    assert_eq!(indefinite_article("university"), "a");
    assert_eq!(indefinite_article("euro"), "a");
    assert_eq!(indefinite_article("one"), "a");
    assert_eq!(indefinite_article("hut"), "a");

    // Definite + case places article after preposition.
    let mut n = nominal("n_hut");
    n.definiteness = Some(SemDefiniteness::Definite);
    n.cases = vec![SemCase::Locative];
    let r = run(MeaningNode::Nominal(n));
    assert_eq!(r.text, "in the hut");
    assert_eq!(r.tier, RealizationTier::Tier1Direct);

    // Indefinite singular picks a/an.
    for (entry, expected) in [
        ("n_hut", "a hut"),
        ("n_orchard", "an orchard"),
        ("n_hour", "an hour"),
        ("n_unit", "a unit"),
        ("n_euro", "a euro"),
        ("n_honest", "an honest guide"),
    ] {
        let mut n = nominal(entry);
        n.definiteness = Some(SemDefiniteness::Indefinite);
        assert_eq!(run(MeaningNode::Nominal(n)).text, expected, "{entry}");
    }

    // Plural indefinite emits bare plural.
    let mut n = nominal("n_hut");
    n.definiteness = Some(SemDefiniteness::Indefinite);
    n.number = Some(SemNumber::Plural);
    let r = run(MeaningNode::Nominal(n));
    assert_eq!(r.text, "huts");
    assert_eq!(r.tier, RealizationTier::Tier2Transparent);

    // Possessed nominal suppresses definite and indefinite articles.
    let mut n = nominal("n_hut");
    n.definiteness = Some(SemDefiniteness::Definite);
    n.owner = Some(pron(SemPerson::First, Some(SemNumber::Singular), None));
    let r = run(MeaningNode::Nominal(n.clone()));
    assert_eq!(r.text, "my hut");
    assert_eq!(r.tier, RealizationTier::Tier2Transparent);

    n.definiteness = Some(SemDefiniteness::Indefinite);
    let r = run(MeaningNode::Nominal(n));
    assert_eq!(r.text, "my hut");
    assert_eq!(r.tier, RealizationTier::Tier2Transparent);
}

#[test]
fn all_modals_neg_outer_tenses_and_aorist() {
    let base = |tense: Option<SemTense>, person: SemPerson| {
        let mut c = clause("v_walk");
        c.args.actor = Some(pron(person, Some(SemNumber::Singular), None));
        c.tam.tense = tense;
        MeaningNode::Clause(c)
    };
    let wrap_modal = |op: ModalOp, negated: bool, inner: MeaningNode| MeaningNode::Wrap {
        op: WrapOp::Modal { op, negated },
        inner: Box::new(inner),
        piece: Some(1),
    };

    // All 10 modal ops in present.
    let cases = [
        (ModalOp::Ability, false, "you can walk"),
        (ModalOp::Ability, true, "you cannot walk"),
        (ModalOp::Potential, false, "you may walk"),
        (ModalOp::Possibility, true, "you may not walk"),
        (ModalOp::Obligation, false, "you must walk"),
        (ModalOp::Obligation, true, "you must not walk"),
        (ModalOp::Necessity, false, "you need to walk"),
        (ModalOp::Necessity, true, "you do not need to walk"),
        (ModalOp::Permission, false, "you may walk"),
        (ModalOp::Prohibitive, false, "you must not walk"),
        (ModalOp::Volitive, false, "you want to walk"),
        (ModalOp::Volitive, true, "you do not want to walk"),
        (ModalOp::Dubitative, false, "you might walk (doubt)"),
        (ModalOp::Speculative, false, "probably you walk"),
    ];
    for (op, neg, expected) in cases {
        let r = run(wrap_modal(op, neg, base(None, SemPerson::Second)));
        assert_eq!(r.text, expected, "{op:?} neg={neg}");
        assert_ne!(r.tier, RealizationTier::Tier3Fallback, "{op:?}");
    }

    // Past & future modal inflections.
    assert_eq!(
        run(wrap_modal(
            ModalOp::Ability,
            false,
            base(Some(SemTense::Past), SemPerson::First)
        ))
        .text,
        "I could walk"
    );
    assert_eq!(
        run(wrap_modal(
            ModalOp::Ability,
            false,
            base(Some(SemTense::Future), SemPerson::Second)
        ))
        .text,
        "you will be able to walk"
    );
    assert_eq!(
        run(wrap_modal(
            ModalOp::Ability,
            true,
            base(Some(SemTense::Future), SemPerson::Second)
        ))
        .text,
        "you will not be able to walk"
    );
    assert_eq!(
        run(wrap_modal(
            ModalOp::Obligation,
            false,
            base(Some(SemTense::Past), SemPerson::Third)
        ))
        .text,
        "he/she had to walk"
    );
    assert_eq!(
        run(wrap_modal(
            ModalOp::Obligation,
            true,
            base(Some(SemTense::Past), SemPerson::Third)
        ))
        .text,
        "he/she did not have to walk"
    );
    assert_eq!(
        run(wrap_modal(
            ModalOp::Necessity,
            false,
            base(Some(SemTense::Past), SemPerson::First)
        ))
        .text,
        "I needed to walk"
    );
    assert_eq!(
        run(wrap_modal(
            ModalOp::Permission,
            false,
            base(Some(SemTense::Past), SemPerson::First)
        ))
        .text,
        "I was allowed to walk"
    );
    assert_eq!(
        run(wrap_modal(
            ModalOp::Permission,
            false,
            base(Some(SemTense::Past), SemPerson::Second)
        ))
        .text,
        "you were allowed to walk"
    );
    assert_eq!(
        run(wrap_modal(
            ModalOp::Volitive,
            false,
            base(None, SemPerson::Third)
        ))
        .text,
        "he/she wants to walk"
    );
    assert_eq!(
        run(wrap_modal(
            ModalOp::Volitive,
            false,
            base(Some(SemTense::Past), SemPerson::Third)
        ))
        .text,
        "he/she wanted to walk"
    );

    // Modal question uses do-support for Volitive/Necessity/Obligation past.
    let mut q = clause("v_walk");
    q.args.actor = Some(pron(SemPerson::Third, Some(SemNumber::Singular), None));
    q.tam.question = true;
    assert_eq!(
        run(wrap_modal(
            ModalOp::Volitive,
            false,
            MeaningNode::Clause(q.clone())
        ))
        .text,
        "does he/she want to walk?"
    );
    q.tam.tense = Some(SemTense::Past);
    assert_eq!(
        run(wrap_modal(
            ModalOp::Obligation,
            false,
            MeaningNode::Clause(q)
        ))
        .text,
        "did he/she have to walk?"
    );

    // WrapOp::NegOuter flips Modal.negated.
    let neg_outer = MeaningNode::Wrap {
        op: WrapOp::NegOuter,
        inner: Box::new(wrap_modal(
            ModalOp::Ability,
            false,
            base(None, SemPerson::Second),
        )),
        piece: Some(2),
    };
    assert_eq!(run(neg_outer).text, "you cannot walk");

    // Aspect::Aorist absorbed transparently in modal context.
    let mut c = clause("v_walk");
    c.args.actor = Some(pron(SemPerson::Second, Some(SemNumber::Singular), None));
    c.tam.aspects = vec![SemAspect::Aorist];
    let r = run(wrap_modal(ModalOp::Ability, false, MeaningNode::Clause(c)));
    assert_eq!(r.text, "you can walk");
    assert_eq!(r.tier, RealizationTier::Tier2Transparent);
    assert!(!r.concord_absorbed.is_empty());

    // Optative and Jussive moods.
    let mut opt_1pl = clause("v_walk");
    opt_1pl.args.actor = Some(pron(SemPerson::First, Some(SemNumber::Plural), None));
    opt_1pl.tam.mood = Some(CoreMood::Optative);
    assert_eq!(run(MeaningNode::Clause(opt_1pl)).text, "let's walk");

    let mut opt_3sg = clause("v_walk");
    opt_3sg.args.actor = Some(pron(
        SemPerson::Third,
        Some(SemNumber::Singular),
        Some(SemGender::Feminine),
    ));
    opt_3sg.tam.mood = Some(CoreMood::Optative);
    assert_eq!(run(MeaningNode::Clause(opt_3sg)).text, "may she walk");

    let mut jus = clause("v_walk");
    jus.args.actor = Some(pron(SemPerson::Third, Some(SemNumber::Plural), None));
    jus.tam.mood = Some(CoreMood::Jussive);
    assert_eq!(run(MeaningNode::Clause(jus)).text, "let them walk");
}

#[test]
fn all_evidentials_are_tier2_annotated_never_abort() {
    let cases = [
        (EvidOp::Evidential, "reportedly he/she walks"),
        (EvidOp::Reportative, "reportedly he/she walks"),
        (EvidOp::Quotative, "he/she walks (quot.)"),
        (EvidOp::Inferential, "apparently he/she walks"),
        (EvidOp::Deductive, "apparently he/she walks"),
        (EvidOp::Assumptive, "presumably he/she walks"),
        (EvidOp::Visual, "he/she walks (seen)"),
        (EvidOp::NonVisual, "he/she walks (non-vis.)"),
        (EvidOp::Auditory, "he/she walks (heard)"),
        (EvidOp::Sensory, "he/she walks (sensed)"),
        (EvidOp::Mirative, "he/she walks (surprisingly)"),
    ];
    for (op, expected) in cases {
        let mut c = clause("v_walk");
        c.args.actor = Some(pron(SemPerson::Third, Some(SemNumber::Singular), None));
        let r = run(MeaningNode::Wrap {
            op: WrapOp::Evidential { op },
            inner: Box::new(MeaningNode::Clause(c)),
            piece: Some(3),
        });
        assert_eq!(r.text, expected, "{op:?}");
        assert_eq!(r.tier, RealizationTier::Tier2Annotated, "{op:?}");
        assert!(r.unconsumed.is_empty());
    }
}

#[test]
fn all_symmetrical_voice_pivots() {
    let cases = [
        (Pivot::Actor, "he/she mends", RealizationTier::Tier1Direct),
        (
            Pivot::Patient,
            "he/she is mended",
            RealizationTier::Tier1Direct,
        ),
        (
            Pivot::Passive,
            "he/she is mended",
            RealizationTier::Tier1Direct,
        ),
        (
            Pivot::Reflexive,
            "he/she mends himself/herself",
            RealizationTier::Tier1Direct,
        ),
        (
            Pivot::Reciprocal,
            "he/she mends each other",
            RealizationTier::Tier1Direct,
        ),
        (
            Pivot::Antipassive,
            "he/she mends (antipass.)",
            RealizationTier::Tier2Annotated,
        ),
        (
            Pivot::Middle,
            "he/she mends (mid.)",
            RealizationTier::Tier2Annotated,
        ),
        (
            Pivot::Locative,
            "he/she mends (loc. focus)",
            RealizationTier::Tier2Annotated,
        ),
        (
            Pivot::Instrumental,
            "he/she mends (instr. focus)",
            RealizationTier::Tier2Annotated,
        ),
        (
            Pivot::Benefactive,
            "he/she mends (ben. focus)",
            RealizationTier::Tier2Annotated,
        ),
        (
            Pivot::Goal,
            "he/she mends (goal focus)",
            RealizationTier::Tier2Annotated,
        ),
        (
            Pivot::Circumstantial,
            "he/she mends (circum. focus)",
            RealizationTier::Tier2Annotated,
        ),
        (
            Pivot::Stative,
            "he/she is mended",
            RealizationTier::Tier1Direct,
        ),
    ];
    for (pivot, expected, expected_tier) in cases {
        let mut c = clause("v_mend");
        c.pivot = pivot;
        c.args.actor = Some(pron(SemPerson::Third, Some(SemNumber::Singular), None));
        let r = run(MeaningNode::Clause(c));
        assert_eq!(r.text, expected, "{pivot:?}");
        assert_eq!(r.tier, expected_tier, "{pivot:?}");
    }

    // Impersonal passive with no explicit args.
    let mut imp = clause("v_mend");
    imp.pivot = Pivot::ImpersonalPassive;
    let r = run(MeaningNode::Clause(imp));
    assert_eq!(r.text, "it is mended");
    assert_eq!(r.tier, RealizationTier::Tier2Annotated);

    // Passive with both actor and patient emits "by <actor>".
    let mut c = clause("v_mend");
    c.pivot = Pivot::Patient;
    c.args.actor = Some(pron(SemPerson::First, Some(SemNumber::Singular), None));
    c.args.patient = Some(pron(SemPerson::Third, Some(SemNumber::Plural), None));
    c.tam.tense = Some(SemTense::Past);
    assert_eq!(run(MeaningNode::Clause(c)).text, "they were mended by me");
}

#[test]
fn copula_on_nominal_and_modifier_keeps_owner_separate() {
    let mut inner_nom = nominal("n_hut");
    inner_nom.definiteness = Some(SemDefiniteness::Definite);
    inner_nom.cases = vec![SemCase::Locative];

    let mut cop = clause("v_walk");
    *cop.pred = Predicate::Copula {
        inner: Box::new(MeaningNode::Nominal(inner_nom.clone())),
    };
    // No actor -> "is in the hut".
    assert_eq!(run(MeaningNode::Clause(cop.clone())).text, "is in the hut");

    // With actor -> "I am in the hut".
    cop.args.actor = Some(pron(SemPerson::First, Some(SemNumber::Singular), None));
    assert_eq!(
        run(MeaningNode::Clause(cop.clone())).text,
        "I am in the hut"
    );

    // Past + negated + question.
    cop.tam.tense = Some(SemTense::Past);
    cop.tam.negated = true;
    assert_eq!(
        run(MeaningNode::Clause(cop.clone())).text,
        "I was not in the hut"
    );
    cop.tam.question = true;
    assert_eq!(
        run(MeaningNode::Clause(cop.clone())).text,
        "was I not in the hut?"
    );

    // Owner on inner nominal stays distinct from actor.
    let mut owned = nominal("n_hut");
    owned.owner = Some(pron(SemPerson::Second, Some(SemNumber::Plural), None));
    owned.cases = vec![SemCase::Locative];
    let mut cop_owned = clause("v_walk");
    *cop_owned.pred = Predicate::Copula {
        inner: Box::new(MeaningNode::Nominal(owned)),
    };
    cop_owned.args.actor = Some(pron(SemPerson::First, Some(SemNumber::Singular), None));
    assert_eq!(
        run(MeaningNode::Clause(cop_owned)).text,
        "I am in your (pl) hut"
    );

    // No actor + plural nominal -> "are huts".
    let mut pl_nom = nominal("n_hut");
    pl_nom.number = Some(SemNumber::Plural);
    let mut cop_pl = clause("v_walk");
    *cop_pl.pred = Predicate::Copula {
        inner: Box::new(MeaningNode::Nominal(pl_nom)),
    };
    assert_eq!(run(MeaningNode::Clause(cop_pl)).text, "are huts");

    // Copula on modifier + modal + converb.
    let adj = MeaningNode::Modifier(modifier("a_bright"));
    let mut cop_adj = clause("v_walk");
    *cop_adj.pred = Predicate::Copula {
        inner: Box::new(adj),
    };
    assert_eq!(run(MeaningNode::Clause(cop_adj.clone())).text, "is bright");
    let conv = MeaningNode::Wrap {
        op: WrapOp::ClauseLink {
            link: SemClauseLink::Conv,
        },
        inner: Box::new(MeaningNode::Clause(cop_adj.clone())),
        piece: None,
    };
    assert_eq!(run(conv).text, "while being bright");

    cop_adj.args.actor = Some(pron(SemPerson::Third, Some(SemNumber::Singular), None));
    let modal_cop = MeaningNode::Wrap {
        op: WrapOp::Modal {
            op: ModalOp::Obligation,
            negated: false,
        },
        inner: Box::new(MeaningNode::Clause(cop_adj)),
        piece: None,
    };
    assert_eq!(run(modal_cop).text, "he/she must be bright");
}

#[test]
fn stacked_cases_and_outer_wrappers() {
    let mut n = nominal("n_hut");
    n.definiteness = Some(SemDefiniteness::Definite);
    n.cases = vec![SemCase::Locative, SemCase::Ablative];
    assert_eq!(run(MeaningNode::Nominal(n)).text, "from in the hut");

    let mut obl = nominal("n_hut");
    obl.cases = vec![SemCase::Oblique];
    let r = run(MeaningNode::Nominal(obl));
    assert_eq!(r.text, "hut (obl.)");
    assert_eq!(r.tier, RealizationTier::Tier2Annotated);

    let mut c = clause("v_walk");
    c.args.actor = Some(pron(SemPerson::Third, Some(SemNumber::Singular), None));
    let base = MeaningNode::Clause(c);

    let wraps: Vec<(WrapOp, &str)> = vec![
        (
            WrapOp::ClauseLink {
                link: SemClauseLink::Rel,
            },
            "who/that he/she walks",
        ),
        (
            WrapOp::ClauseLink {
                link: SemClauseLink::Ss,
            },
            "he/she walks (SS)",
        ),
        (
            WrapOp::ClauseLink {
                link: SemClauseLink::Ds,
            },
            "he/she walks (DS)",
        ),
        (
            WrapOp::ClauseLink {
                link: SemClauseLink::Seq,
            },
            "and then he/she walks",
        ),
        (
            WrapOp::ClauseLink {
                link: SemClauseLink::Sim,
            },
            "while he/she walks",
        ),
        (
            WrapOp::ClauseLink {
                link: SemClauseLink::Purp,
            },
            "in order to he/she walks",
        ),
        (
            WrapOp::ClauseLink {
                link: SemClauseLink::Cond,
            },
            "if he/she walks",
        ),
        (WrapOp::Connegative, "he/she walks (conneg.)"),
        (WrapOp::Honorific, "he/she walks (hon.)"),
        (WrapOp::Deictic, "he/she walks (deic.)"),
        (WrapOp::Redup, "he/she walks (redup.)"),
        (WrapOp::Pluractional, "he/she walks (repeatedly)"),
        (
            WrapOp::Discourse {
                op: DiscourseOp::Emphatic,
            },
            "he/she walks (emph.)",
        ),
        (
            WrapOp::Discourse {
                op: DiscourseOp::Even,
            },
            "even he/she walks",
        ),
        (
            WrapOp::Discourse {
                op: DiscourseOp::Only,
            },
            "only he/she walks",
        ),
        (
            WrapOp::Discourse {
                op: DiscourseOp::Contrast,
            },
            "he/she walks (contrast)",
        ),
        (
            WrapOp::Directional { op: DirOp::Ventive },
            "he/she walks (hither)",
        ),
        (
            WrapOp::Directional { op: DirOp::Itive },
            "he/she walks (thither)",
        ),
        (
            WrapOp::Directional { op: DirOp::Upward },
            "he/she walks (up)",
        ),
        (
            WrapOp::Directional {
                op: DirOp::Downward,
            },
            "he/she walks (down)",
        ),
    ];
    for (op, expected) in wraps {
        let r = run(MeaningNode::Wrap {
            op: op.clone(),
            inner: Box::new(base.clone()),
            piece: Some(1),
        });
        assert_eq!(r.text, expected, "{op:?}");
        assert_eq!(r.tier, RealizationTier::Tier2Annotated, "{op:?}");
    }

    // Bare clause converb (affirmative, aorist, negated) and gerund.
    let bare = clause("v_walk");
    assert_eq!(
        run(MeaningNode::Wrap {
            op: WrapOp::ClauseLink {
                link: SemClauseLink::Conv,
            },
            inner: Box::new(MeaningNode::Clause(bare.clone())),
            piece: None,
        })
        .text,
        "walking"
    );
    let mut neg_bare = bare.clone();
    neg_bare.tam.negated = true;
    assert_eq!(
        run(MeaningNode::Wrap {
            op: WrapOp::ClauseLink {
                link: SemClauseLink::Conv,
            },
            inner: Box::new(MeaningNode::Clause(neg_bare.clone())),
            piece: None,
        })
        .text,
        "without walking"
    );
    assert_eq!(
        run(MeaningNode::Wrap {
            op: WrapOp::ClauseLink {
                link: SemClauseLink::Ger,
            },
            inner: Box::new(MeaningNode::Clause(neg_bare)),
            piece: None,
        })
        .text,
        "not walking"
    );
}

#[test]
fn arg_slot_node_returns_honest_tier3_fallback() {
    let mut inner = nominal("n_hut");
    inner.definiteness = Some(SemDefiniteness::Definite);

    let mut c = clause("v_mend");
    c.args.actor = Some(pron(SemPerson::First, Some(SemNumber::Singular), None));
    c.args.patient = Some(ArgSlot::Node(Box::new(MeaningNode::Nominal(inner))));

    let r = run(MeaningNode::Clause(c));
    assert_eq!(r.text, "I mend the hut");
    assert_eq!(r.tier, RealizationTier::Tier3Fallback);
    assert!(!r.unconsumed.is_empty());
}

#[test]
fn core_clause_nominal_modifier_and_valency_parity() {
    // Irregular past + inclusive dual + object placement.
    let mut c = clause("v_spot");
    c.args.actor = Some(pron_clus(
        SemPerson::First,
        SemNumber::Dual,
        SemClusivity::Inclusive,
    ));
    c.args.patient = Some(pron(SemPerson::Third, Some(SemNumber::Plural), None));
    assert_eq!(
        run(MeaningNode::Clause(c)).text,
        "we (two) (incl.) spot them"
    );

    let mut phrasal = clause("v_tuck");
    phrasal.args.actor = Some(pron(SemPerson::First, Some(SemNumber::Singular), None));
    phrasal.args.patient = Some(pron(SemPerson::Third, Some(SemNumber::Plural), None));
    assert_eq!(
        run(MeaningNode::Clause(phrasal)).text,
        "I tuck them into bed"
    );

    let mut prep = clause("v_gaze");
    prep.args.actor = Some(pron(SemPerson::Second, Some(SemNumber::Singular), None));
    prep.args.patient = Some(pron(SemPerson::First, Some(SemNumber::Singular), None));
    prep.tam.question = true;
    assert_eq!(run(MeaningNode::Clause(prep)).text, "do you gaze at me?");

    // `not`-prefixed verb gloss.
    let mut ng = clause("v_not_guess");
    ng.args.actor = Some(pron(SemPerson::First, Some(SemNumber::Singular), None));
    ng.tam.tense = Some(SemTense::Past);
    assert_eq!(run(MeaningNode::Clause(ng.clone())).text, "I did not guess");
    ng.tam.negated = true;
    assert_eq!(run(MeaningNode::Clause(ng)).text, "I did not not guess");

    // Modal verb glosses inflect via `word_forms::of_modal`.
    let mut can_c = clause("v_can");
    can_c.args.actor = Some(pron(SemPerson::First, Some(SemNumber::Singular), None));
    can_c.tam.tense = Some(SemTense::Past);
    assert_eq!(run(MeaningNode::Clause(can_c)).text, "I could");

    // Exception plural vs already-plural noun.
    let mut g = nominal("n_gas");
    g.number = Some(SemNumber::Plural);
    assert_eq!(run(MeaningNode::Nominal(g)).text, "gases");

    let mut cr = nominal("n_crowd");
    cr.number = Some(SemNumber::Plural);
    assert_eq!(run(MeaningNode::Nominal(cr)).text, "people");

    // Comparative and superlative adjectives.
    let mut a = modifier("a_bright");
    a.degree = Some(SemDegree::Comparative);
    assert_eq!(run(MeaningNode::Modifier(a.clone())).text, "brighter");
    a.degree = Some(SemDegree::Superlative);
    assert_eq!(run(MeaningNode::Modifier(a)).text, "brightest");

    let mut long_a = modifier("a_splendid");
    long_a.degree = Some(SemDegree::Superlative);
    assert_eq!(run(MeaningNode::Modifier(long_a)).text, "most splendid");

    // Valency: causative & applicative.
    let mut caus = clause("v_walk");
    *caus.pred = Predicate::Valency {
        op: ValencyOp::Causative,
        inner: Box::new(Predicate::Lex {
            head: lex_head("v_walk"),
        }),
        piece: 1,
    };
    caus.args.actor = Some(pron(SemPerson::First, Some(SemNumber::Singular), None));
    caus.args.patient = Some(pron(
        SemPerson::Third,
        Some(SemNumber::Singular),
        Some(SemGender::Masculine),
    ));
    assert_eq!(run(MeaningNode::Clause(caus)).text, "I make him walk");

    let mut appl = clause("v_bake");
    *appl.pred = Predicate::Valency {
        op: ValencyOp::Applicative,
        inner: Box::new(Predicate::Lex {
            head: lex_head("v_bake"),
        }),
        piece: 1,
    };
    appl.args.actor = Some(pron(SemPerson::First, Some(SemNumber::Singular), None));
    appl.args.recipient = Some(pron(SemPerson::Second, Some(SemNumber::Singular), None));
    assert_eq!(run(MeaningNode::Clause(appl)).text, "I bake for you");
}

#[test]
fn honest_tier3_fallbacks_for_missing_and_incompatible_features() {
    // Missing gloss.
    let r = run(MeaningNode::Clause(clause("v_unknown")));
    assert_eq!(r.tier, RealizationTier::Tier3Fallback);

    // Non-prepositional be-verb with object.
    let mut c = clause("v_be_warm");
    c.args.actor = Some(pron(SemPerson::First, Some(SemNumber::Singular), None));
    c.args.patient = Some(pron(SemPerson::Third, Some(SemNumber::Plural), None));
    assert_eq!(
        run(MeaningNode::Clause(c)).tier,
        RealizationTier::Tier3Fallback
    );

    // Incompatible tense on imperative.
    let mut c = clause("v_walk");
    c.tam.mood = Some(CoreMood::Imperative);
    c.tam.tense = Some(SemTense::Past);
    assert_eq!(
        run(MeaningNode::Clause(c)).tier,
        RealizationTier::Tier3Fallback
    );

    // Ergative/absolutive slot.
    let mut c = clause("v_walk");
    c.args.erg = Some(pron(SemPerson::First, Some(SemNumber::Singular), None));
    assert_eq!(
        run(MeaningNode::Clause(c)).tier,
        RealizationTier::Tier3Fallback
    );

    // Trial number on nominal.
    let mut n = nominal("n_crate");
    n.number = Some(SemNumber::Trial);
    assert_eq!(
        run(MeaningNode::Nominal(n)).tier,
        RealizationTier::Tier3Fallback
    );
}

#[test]
fn passive_causative_does_not_double_patient_pronoun() {
    let mut c = clause("v_walk");
    *c.pred = Predicate::Valency {
        op: ValencyOp::Causative,
        inner: Box::new(Predicate::Valency {
            op: ValencyOp::Passive,
            inner: Box::new(Predicate::Lex {
                head: lex_head("v_walk"),
            }),
            piece: 2,
        }),
        piece: 1,
    };
    c.tam.tense = Some(SemTense::Past);
    c.args.actor = Some(pron(SemPerson::First, Some(SemNumber::Singular), None));
    c.args.patient = Some(pron(
        SemPerson::Third,
        Some(SemNumber::Singular),
        Some(SemGender::Masculine),
    ));
    let with_agent = run(MeaningNode::Clause(c.clone())).text;
    assert_eq!(with_agent, "he was caused to walk by me");

    c.args.actor = None;
    let agentless = run(MeaningNode::Clause(c)).text;
    assert_eq!(agentless, "he was caused to walk");
}
