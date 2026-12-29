//! Single-affix derivational realization rules (`#1869`).

use pg_grammar_model::sem_op::{SemGender, SemNumber, SemPerson, SemTense};

use crate::gloss;
use crate::meaning_node::{
    AnnotationNote, ArgSlot, ClauseNode, DerivationOp, GlossLookup, LexHead, MeaningNode, ModHead,
    NomHead, NominalNode, PosCat, Predicate, RealizationTier, RealizeResult, UnconsumedOp, WrapOp,
};
use crate::names;
use crate::word_forms::{inflect, Exceptions, Form, HeadKind};

/// Maximum stacked category-changing derivational depth supported in Slice 4.
pub(crate) const MAX_DERIV_DEPTH: usize = 1;

/// Allows one valence op plus one category-changing derivation within `MAX_DERIV_DEPTH`.
pub(crate) const MAX_VALENCY_PLUS_DERIV: bool = true;

const ORDINAL_WORDS: [&str; 10] = [
    "first", "second", "third", "fourth", "fifth", "sixth", "seventh", "eighth", "ninth", "tenth",
];

const CARDINAL_WORDS: [&str; 10] = [
    "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten",
];

pub(crate) fn realize_derivation(
    op: DerivationOp,
    inner_node: &MeaningNode,
    inner_text: &str,
    inner_pos: PosCat,
    lookup: &impl GlossLookup,
    exceptions: &Exceptions,
) -> RealizeResult {
    let Some(base) = resolve_inner_text(inner_text, inner_node, inner_pos, lookup) else {
        return result_fallback(String::new(), "missing inner gloss for derivation", None);
    };
    let clause = peel_clause(inner_node);
    let nominal = peel_nominal(inner_node);
    let neg = is_negated(inner_node);
    let plural_nom = nominal.is_some_and(|n| n.number == Some(SemNumber::Plural));
    let proper = is_proper_inner(inner_node, inner_pos);

    match op {
        DerivationOp::Caus => {
            if let Some(obj) = clause
                .and_then(|c| c.args.patient.as_ref())
                .and_then(object_pronoun)
            {
                let verb = inflect_aux("make", clause, exceptions);
                result_direct(format!("{verb} {obj} {base}"))
            } else {
                let verb = inflect_aux("cause", clause, exceptions);
                result_direct(format!("{verb} to {base}"))
            }
        }
        DerivationOp::Appl => {
            let verb = inflect_aux(&base, clause, exceptions);
            if let Some(rec) = clause
                .and_then(|c| c.args.recipient.as_ref())
                .and_then(object_pronoun)
            {
                result_direct(format!("{verb} for {rec}"))
            } else {
                result_annotated(format!("{verb} for (appl.)"), "appl.")
            }
        }
        DerivationOp::Recp => {
            let verb = inflect_aux(&base, clause, exceptions);
            result_direct(format!("{verb} each other"))
        }
        DerivationOp::Refl => {
            let verb = inflect_aux(&base, clause, exceptions);
            let refl = reflexive_pronoun(clause);
            result_direct(format!("{verb} {refl}"))
        }
        DerivationOp::Pass => {
            let pp = inflect(&base, Form::PastParticiple, HeadKind::Verb, exceptions);
            let aux = passive_aux(clause);
            result_direct(format!("{aux} {pp}"))
        }
        DerivationOp::Nmlz => match inner_pos {
            PosCat::Verb => {
                let ing = inflect(&base, Form::PresentParticiple, HeadKind::Verb, exceptions);
                let phrase = if neg { format!("not {ing}") } else { ing };
                result_direct(phrase)
            }
            PosCat::Adjective | PosCat::Adverb => {
                result_annotated(format!("being {base}"), "adj->n")
            }
            _ => match inner_node_kind(inner_node) {
                InnerKind::Clause => {
                    let ing = inflect(&base, Form::PresentParticiple, HeadKind::Verb, exceptions);
                    let phrase = if neg { format!("not {ing}") } else { ing };
                    result_direct(phrase)
                }
                InnerKind::Modifier => result_annotated(format!("being {base}"), "adj->n"),
                InnerKind::Nominal => result_annotated(format!("{base} (n.)"), "nmlz"),
            },
        },
        DerivationOp::AgentNmlz => {
            if plural_nom || is_plural_actor(clause) {
                result_direct(format!("ones who {base}"))
            } else {
                let v3 = inflect(&base, Form::ThirdSingular, HeadKind::Verb, exceptions);
                result_direct(format!("one who {v3}"))
            }
        }
        DerivationOp::InstrumentNmlz => {
            let ing = inflect(&base, Form::PresentParticiple, HeadKind::Verb, exceptions);
            let head = if plural_nom { "things" } else { "thing" };
            result_direct(format!("{head} for {ing}"))
        }
        DerivationOp::ActionNmlz => {
            let ing = inflect(&base, Form::PresentParticiple, HeadKind::Verb, exceptions);
            let phrase = if neg { format!("not {ing}") } else { ing };
            result_direct(phrase)
        }
        DerivationOp::PlaceNmlz => {
            let ing = inflect(&base, Form::PresentParticiple, HeadKind::Verb, exceptions);
            let head = if plural_nom { "places" } else { "place" };
            result_annotated(format!("{head} for {ing}"), "place-nmlz")
        }
        DerivationOp::Dim => match inner_pos {
            PosCat::Adjective | PosCat::Adverb => result_direct(format!("somewhat {base}")),
            PosCat::Noun | PosCat::ProperNoun | PosCat::Numeral => {
                result_direct(format!("small {base}"))
            }
            _ => match inner_node_kind(inner_node) {
                InnerKind::Modifier => result_direct(format!("somewhat {base}")),
                _ => result_annotated(format!("small {base}"), "dim."),
            },
        },
        DerivationOp::Aug => match inner_pos {
            PosCat::Adjective | PosCat::Adverb => result_direct(format!("very {base}")),
            PosCat::Noun | PosCat::ProperNoun | PosCat::Numeral => {
                result_direct(format!("large {base}"))
            }
            _ => match inner_node_kind(inner_node) {
                InnerKind::Modifier => result_direct(format!("very {base}")),
                _ => result_annotated(format!("large {base}"), "aug."),
            },
        },
        DerivationOp::Ord => realize_ordinal(&base),
        DerivationOp::PrsPtcp => {
            let ing = inflect(&base, Form::PresentParticiple, HeadKind::Verb, exceptions);
            let phrase = if neg { format!("not {ing}") } else { ing };
            if plural_nom {
                result_direct(format!("ones {phrase}"))
            } else {
                result_direct(phrase)
            }
        }
        DerivationOp::PstPtcp => {
            let pp = inflect(&base, Form::PastParticiple, HeadKind::Verb, exceptions);
            let phrase = if neg { format!("not {pp}") } else { pp };
            result_direct(phrase)
        }
        DerivationOp::Ptcp => result_annotated(format!("{base} (ptcp.)"), "ptcp."),
        DerivationOp::Ger => {
            let ing = inflect(&base, Form::PresentParticiple, HeadKind::Verb, exceptions);
            let phrase = if neg { format!("not {ing}") } else { ing };
            result_direct(phrase)
        }
        DerivationOp::Relativizer => {
            // Outer plural/case is handled by the enclosing NominalNode in `realize.rs`.
            if plural_nom {
                result_direct(format!("the ones {base}"))
            } else {
                result_direct(format!("the one {base}"))
            }
        }
        DerivationOp::Vblz => match inner_pos {
            PosCat::Adjective | PosCat::Adverb => {
                let verb = inflect_aux("become", clause, exceptions);
                result_annotated(format!("{verb} {base}"), "vblz")
            }
            _ => {
                let verb = inflect_aux("make", clause, exceptions);
                result_annotated(format!("{verb} {base}"), "vblz")
            }
        },
        DerivationOp::Priv => result_direct(format!("without {base}")),
        DerivationOp::Assoc => result_direct(format!("with {base}")),
        DerivationOp::Adjz => {
            if proper {
                names::realize_proper_to_adj(&base)
            } else {
                result_annotated(format!("{base} (adj.)"), "adj.")
            }
        }
        DerivationOp::Advz => result_annotated(format!("{base} (adv.)"), "adv."),
        DerivationOp::Inf => {
            if neg {
                result_direct(format!("not to {base}"))
            } else {
                result_direct(format!("to {base}"))
            }
        }
        DerivationOp::PosShift { from, to } => realize_pos_shift(from, to, &base, exceptions),
    }
}

fn realize_pos_shift(
    from: PosCat,
    to: PosCat,
    base: &str,
    exceptions: &Exceptions,
) -> RealizeResult {
    match (from, to) {
        (PosCat::ProperNoun, PosCat::Adjective) => names::realize_proper_to_adj(base),
        (PosCat::Verb, PosCat::Noun) => {
            let ing = inflect(base, Form::PresentParticiple, HeadKind::Verb, exceptions);
            result_annotated(format!("{ing} (n.)"), "v->n")
        }
        (PosCat::Adjective, PosCat::Noun) => {
            result_annotated(format!("being {base} (n.)"), "adj->n")
        }
        (PosCat::Noun | PosCat::ProperNoun, PosCat::Verb) => {
            result_annotated(format!("{base} (v.)"), "n->v")
        }
        (PosCat::Verb, PosCat::Adverb) => {
            let ing = inflect(base, Form::PresentParticiple, HeadKind::Verb, exceptions);
            result_annotated(format!("{ing} (adv.)"), "v->adv")
        }
        _ => result_fallback(
            format!("{base} ({}->{})", pos_label(from), pos_label(to)),
            &format!(
                "unsupported POS shift {}->{}",
                pos_label(from),
                pos_label(to)
            ),
            None,
        ),
    }
}

fn pos_label(pos: PosCat) -> &'static str {
    match pos {
        PosCat::Verb => "v",
        PosCat::Noun => "n",
        PosCat::ProperNoun => "prop",
        PosCat::Adjective => "adj",
        PosCat::Adverb => "adv",
        PosCat::Numeral => "num",
        PosCat::Other => "other",
    }
}

fn realize_ordinal(base: &str) -> RealizeResult {
    let trimmed = base.trim();
    if let Ok(n) = trimmed.parse::<u64>() {
        if (1..=10).contains(&n) {
            return result_direct(ORDINAL_WORDS[(n - 1) as usize].to_string());
        }
        if n > 0 {
            let suffix = match n % 100 {
                11..=13 => "th",
                _ => match n % 10 {
                    1 => "st",
                    2 => "nd",
                    3 => "rd",
                    _ => "th",
                },
            };
            return result_direct(format!("{n}{suffix}"));
        }
    }
    let lowered = trimmed.to_ascii_lowercase();
    if let Some(idx) = CARDINAL_WORDS.iter().position(|&w| w == lowered) {
        return result_direct(ORDINAL_WORDS[idx].to_string());
    }
    result_annotated(format!("{trimmed} (ord.)"), "ord.")
}

fn resolve_inner_text(
    inner_text: &str,
    inner_node: &MeaningNode,
    inner_pos: PosCat,
    lookup: &impl GlossLookup,
) -> Option<String> {
    let trimmed = inner_text.trim();
    if !trimmed.is_empty() {
        return Some(trimmed.to_string());
    }
    let head = inner_lex_head(inner_node)?;
    let raw = lookup.gloss_of(head)?;
    let cleaned = if inner_pos == PosCat::ProperNoun || head.is_proper_name {
        names::clean_proper_gloss(&raw)
    } else {
        gloss::clean(&raw)
    };
    (!cleaned.is_empty()).then_some(cleaned)
}

fn inner_lex_head(node: &MeaningNode) -> Option<&LexHead> {
    match node {
        MeaningNode::Wrap { inner, .. } => inner_lex_head(inner),
        MeaningNode::Clause(c) => match c.pred.as_ref() {
            Predicate::Lex { head } => Some(head),
            Predicate::Copula { inner } | Predicate::Derived { inner, .. } => inner_lex_head(inner),
            Predicate::Valency { .. } => None,
        },
        MeaningNode::Nominal(n) => match n.head.as_ref() {
            NomHead::Lex { head } => Some(head),
            NomHead::Derived { inner, .. } => inner_lex_head(inner),
        },
        MeaningNode::Modifier(m) => match m.head.as_ref() {
            ModHead::Lex { head } => Some(head),
            ModHead::Derived { inner, .. } => inner_lex_head(inner),
        },
    }
}

fn is_proper_inner(node: &MeaningNode, inner_pos: PosCat) -> bool {
    inner_pos == PosCat::ProperNoun || inner_lex_head(node).is_some_and(|head| head.is_proper_name)
}

enum InnerKind {
    Clause,
    Nominal,
    Modifier,
}

fn inner_node_kind(node: &MeaningNode) -> InnerKind {
    match node {
        MeaningNode::Wrap { inner, .. } => inner_node_kind(inner),
        MeaningNode::Clause(_) => InnerKind::Clause,
        MeaningNode::Nominal(_) => InnerKind::Nominal,
        MeaningNode::Modifier(_) => InnerKind::Modifier,
    }
}

fn peel_clause(node: &MeaningNode) -> Option<&ClauseNode> {
    match node {
        MeaningNode::Wrap { inner, .. } => peel_clause(inner),
        MeaningNode::Clause(c) => Some(c),
        _ => None,
    }
}

fn peel_nominal(node: &MeaningNode) -> Option<&NominalNode> {
    match node {
        MeaningNode::Wrap { inner, .. } => peel_nominal(inner),
        MeaningNode::Nominal(n) => Some(n),
        _ => None,
    }
}

fn is_negated(node: &MeaningNode) -> bool {
    match node {
        MeaningNode::Wrap { op, inner, .. } => match op {
            WrapOp::NegOuter => !is_negated(inner),
            WrapOp::Modal { negated: true, .. } => true,
            _ => is_negated(inner),
        },
        MeaningNode::Clause(c) => c.tam.negated,
        _ => false,
    }
}

fn is_past_tense(clause: Option<&ClauseNode>) -> bool {
    clause.is_some_and(|c| {
        matches!(
            c.tam.tense,
            Some(
                SemTense::Past
                    | SemTense::RemotePast
                    | SemTense::RecentPast
                    | SemTense::HodiernalPast
                    | SemTense::ImmediatePast
                    | SemTense::PastPerfect
                    | SemTense::Preterite
            )
        )
    })
}

fn is_plural_actor(clause: Option<&ClauseNode>) -> bool {
    clause.is_some_and(|c| match &c.args.actor {
        Some(ArgSlot::Pron(p)) => matches!(p.number, Some(SemNumber::Plural | SemNumber::Dual)),
        _ => false,
    })
}

fn is_third_sg_actor(clause: Option<&ClauseNode>) -> bool {
    clause.is_some_and(|c| match &c.args.actor {
        Some(ArgSlot::Pron(p)) => {
            p.person == Some(SemPerson::Third)
                && !matches!(p.number, Some(SemNumber::Plural | SemNumber::Dual))
        }
        _ => false,
    })
}

fn inflect_aux(base: &str, clause: Option<&ClauseNode>, exceptions: &Exceptions) -> String {
    if is_past_tense(clause) {
        if base == "make" {
            return exceptions
                .get("make", Form::Past)
                .unwrap_or("made")
                .to_string();
        }
        if base == "become" {
            return exceptions
                .get("become", Form::Past)
                .unwrap_or("became")
                .to_string();
        }
        inflect(base, Form::Past, HeadKind::Verb, exceptions)
    } else if is_third_sg_actor(clause) {
        inflect(base, Form::ThirdSingular, HeadKind::Verb, exceptions)
    } else {
        base.to_string()
    }
}

fn passive_aux(clause: Option<&ClauseNode>) -> &'static str {
    let Some(c) = clause else {
        return "be";
    };
    if is_past_tense(Some(c)) {
        return if is_plural_actor(Some(c)) {
            "were"
        } else {
            "was"
        };
    }
    match &c.args.actor {
        Some(ArgSlot::Pron(p)) => match p.person {
            Some(SemPerson::First)
                if matches!(p.number, Some(SemNumber::Plural | SemNumber::Dual)) =>
            {
                "are"
            }
            Some(SemPerson::First) => "am",
            Some(SemPerson::Second) => "are",
            Some(SemPerson::Third)
                if matches!(p.number, Some(SemNumber::Plural | SemNumber::Dual)) =>
            {
                "are"
            }
            Some(SemPerson::Third | SemPerson::Impersonal) => "is",
            _ => "be",
        },
        _ => "be",
    }
}

fn reflexive_pronoun(clause: Option<&ClauseNode>) -> &'static str {
    let Some(ArgSlot::Pron(spec)) = clause.and_then(|c| c.args.actor.as_ref()) else {
        return "oneself";
    };
    let plural = matches!(spec.number, Some(SemNumber::Plural | SemNumber::Dual));
    match spec.person {
        Some(SemPerson::First) if plural => "ourselves",
        Some(SemPerson::First) => "myself",
        Some(SemPerson::Second) if plural => "yourselves",
        Some(SemPerson::Second) => "yourself",
        Some(SemPerson::Third) if plural => "themselves",
        Some(SemPerson::Third) => match spec.gender {
            Some(SemGender::Masculine) => "himself",
            Some(SemGender::Feminine) => "herself",
            Some(SemGender::Neuter | SemGender::Inanimate) => "itself",
            _ => "oneself",
        },
        _ => "oneself",
    }
}

fn object_pronoun(slot: &ArgSlot) -> Option<&'static str> {
    let ArgSlot::Pron(spec) = slot else {
        return None;
    };
    let plural = matches!(spec.number, Some(SemNumber::Plural | SemNumber::Dual));
    Some(match spec.person? {
        SemPerson::First if plural => "us",
        SemPerson::First => "me",
        SemPerson::Second => "you",
        SemPerson::Third if plural => "them",
        SemPerson::Third => match spec.gender {
            Some(SemGender::Masculine) => "him",
            Some(SemGender::Feminine) => "her",
            Some(SemGender::Neuter | SemGender::Inanimate) => "it",
            _ => "him/her",
        },
        SemPerson::Impersonal => "someone",
        SemPerson::ThirdProx | SemPerson::ThirdObv => return None,
    })
}

fn result_direct(text: String) -> RealizeResult {
    RealizeResult {
        text,
        tier: RealizationTier::Tier1Direct,
        concord_absorbed: Vec::new(),
        annotations: Vec::new(),
        unconsumed: Vec::new(),
    }
}

fn result_annotated(text: String, label: &str) -> RealizeResult {
    RealizeResult {
        text,
        tier: RealizationTier::Tier2Annotated,
        concord_absorbed: Vec::new(),
        annotations: vec![AnnotationNote {
            piece: None,
            label: label.to_string(),
        }],
        unconsumed: Vec::new(),
    }
}

fn result_fallback(
    text: String,
    reason: &str,
    deriv_depth_exceeded: Option<bool>,
) -> RealizeResult {
    RealizeResult {
        text,
        tier: RealizationTier::Tier3Fallback,
        concord_absorbed: Vec::new(),
        annotations: Vec::new(),
        unconsumed: vec![UnconsumedOp {
            piece: None,
            reason: reason.to_string(),
            deriv_depth_exceeded,
        }],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::meaning_node::{Arguments, ModHead, ModifierNode, PersonSpec, Pivot, TamPol};

    struct EmptyLookup;
    impl GlossLookup for EmptyLookup {
        fn gloss_of(&self, _head: &LexHead) -> Option<String> {
            None
        }
    }

    struct MapLookup<'a>(&'a [(&'a str, &'a str)]);
    impl GlossLookup for MapLookup<'_> {
        fn gloss_of(&self, head: &LexHead) -> Option<String> {
            self.0
                .iter()
                .find(|(k, _)| *k == head.entry)
                .map(|(_, v)| (*v).to_string())
        }
    }

    fn lex(entry: &str, proper: bool) -> LexHead {
        LexHead {
            entry: entry.to_string(),
            msa: None,
            sense_id: None,
            complex_form_id: None,
            is_proper_name: proper,
            root_key: None,
        }
    }

    fn verb_node(entry: &str) -> MeaningNode {
        MeaningNode::Clause(ClauseNode {
            pred: Box::new(Predicate::Lex {
                head: lex(entry, false),
            }),
            pivot: Pivot::Actor,
            args: Arguments::default(),
            tam: TamPol::default(),
            loose_number: None,
            loose_clusivity: None,
        })
    }

    fn noun_node(entry: &str, plural: bool, proper: bool) -> MeaningNode {
        MeaningNode::Nominal(NominalNode {
            head: Box::new(NomHead::Lex {
                head: lex(entry, proper),
            }),
            definiteness: None,
            number: plural.then_some(SemNumber::Plural),
            owner: None,
            cases: Vec::new(),
            possessive_mark: false,
            loose_clusivity: None,
        })
    }

    fn adj_node(entry: &str) -> MeaningNode {
        MeaningNode::Modifier(ModifierNode {
            head: Box::new(ModHead::Lex {
                head: lex(entry, false),
            }),
            degree: None,
            adverbial: false,
        })
    }

    fn pron(person: SemPerson, number: Option<SemNumber>, gender: Option<SemGender>) -> ArgSlot {
        ArgSlot::Pron(PersonSpec {
            person: Some(person),
            number,
            gender,
            clusivity: None,
        })
    }

    #[test]
    fn constants_match_single_affix_slice4_gate() {
        assert_eq!(MAX_DERIV_DEPTH, 1);
        const { assert!(MAX_VALENCY_PLUS_DERIV) };
    }

    #[test]
    fn valence_derivations_cover_caus_appl_recp_refl_pass() {
        let ex = Exceptions::default();
        let l = EmptyLookup;

        // Caus with and without patient
        let mut c_pat = verb_node("e1");
        if let MeaningNode::Clause(c) = &mut c_pat {
            c.args.patient = Some(pron(
                SemPerson::Third,
                Some(SemNumber::Singular),
                Some(SemGender::Masculine),
            ));
            c.tam.tense = Some(SemTense::Past);
        }
        assert_eq!(
            realize_derivation(DerivationOp::Caus, &c_pat, "zork", PosCat::Verb, &l, &ex).text,
            "made him zork"
        );
        let c_no_pat = verb_node("e1");
        assert_eq!(
            realize_derivation(DerivationOp::Caus, &c_no_pat, "zork", PosCat::Verb, &l, &ex).text,
            "cause to zork"
        );

        // Appl with and without recipient
        let mut a_rec = verb_node("e2");
        if let MeaningNode::Clause(c) = &mut a_rec {
            c.args.recipient = Some(pron(SemPerson::First, Some(SemNumber::Singular), None));
        }
        let r_rec = realize_derivation(DerivationOp::Appl, &a_rec, "plim", PosCat::Verb, &l, &ex);
        assert_eq!(r_rec.text, "plim for me");
        assert_eq!(r_rec.tier, RealizationTier::Tier1Direct);

        let r_appl =
            realize_derivation(DerivationOp::Appl, &c_no_pat, "plim", PosCat::Verb, &l, &ex);
        assert_eq!(r_appl.text, "plim for (appl.)");
        assert_eq!(r_appl.tier, RealizationTier::Tier2Annotated);

        // Recp
        assert_eq!(
            realize_derivation(DerivationOp::Recp, &c_no_pat, "treg", PosCat::Verb, &l, &ex).text,
            "treg each other"
        );

        // Refl
        let mut r_1sg = verb_node("e3");
        if let MeaningNode::Clause(c) = &mut r_1sg {
            c.args.actor = Some(pron(SemPerson::First, Some(SemNumber::Singular), None));
        }
        assert_eq!(
            realize_derivation(DerivationOp::Refl, &r_1sg, "glon", PosCat::Verb, &l, &ex).text,
            "glon myself"
        );
        assert_eq!(
            realize_derivation(DerivationOp::Refl, &c_no_pat, "glon", PosCat::Verb, &l, &ex).text,
            "glon oneself"
        );

        // Pass
        assert_eq!(
            realize_derivation(DerivationOp::Pass, &c_no_pat, "blen", PosCat::Verb, &l, &ex).text,
            "be blenned"
        );
    }

    #[test]
    fn nominalizations_and_modifiers_cover_all_variants() {
        let ex = Exceptions::default();
        let l = EmptyLookup;
        let v = verb_node("e1");
        let n_sg = noun_node("e2", false, false);
        let n_pl = noun_node("e2", true, false);
        let a = adj_node("e3");

        assert_eq!(
            realize_derivation(DerivationOp::Nmlz, &v, "blen", PosCat::Verb, &l, &ex).text,
            "blenning"
        );
        let adj_nmlz =
            realize_derivation(DerivationOp::Nmlz, &a, "drel", PosCat::Adjective, &l, &ex);
        assert_eq!(adj_nmlz.text, "being drel");
        assert_eq!(adj_nmlz.tier, RealizationTier::Tier2Annotated);

        assert_eq!(
            realize_derivation(DerivationOp::AgentNmlz, &v, "plim", PosCat::Verb, &l, &ex).text,
            "one who plims"
        );
        assert_eq!(
            realize_derivation(
                DerivationOp::AgentNmlz,
                &n_pl,
                "plim",
                PosCat::Verb,
                &l,
                &ex
            )
            .text,
            "ones who plim"
        );

        assert_eq!(
            realize_derivation(
                DerivationOp::InstrumentNmlz,
                &v,
                "frel",
                PosCat::Verb,
                &l,
                &ex
            )
            .text,
            "thing for frelling"
        );
        assert_eq!(
            realize_derivation(DerivationOp::ActionNmlz, &v, "kran", PosCat::Verb, &l, &ex).text,
            "kranning"
        );
        let place = realize_derivation(DerivationOp::PlaceNmlz, &v, "zork", PosCat::Verb, &l, &ex);
        assert_eq!(place.text, "place for zorking");
        assert_eq!(place.tier, RealizationTier::Tier2Annotated);

        assert_eq!(
            realize_derivation(DerivationOp::Dim, &n_pl, "kalos", PosCat::Noun, &l, &ex).text,
            "small kalos"
        );
        assert_eq!(
            realize_derivation(DerivationOp::Dim, &a, "drel", PosCat::Adjective, &l, &ex).text,
            "somewhat drel"
        );
        assert_eq!(
            realize_derivation(DerivationOp::Aug, &n_sg, "kalo", PosCat::Noun, &l, &ex).text,
            "large kalo"
        );
        assert_eq!(
            realize_derivation(DerivationOp::Aug, &a, "drel", PosCat::Adjective, &l, &ex).text,
            "very drel"
        );

        assert_eq!(
            realize_derivation(DerivationOp::Priv, &n_sg, "vexa", PosCat::Noun, &l, &ex).text,
            "without vexa"
        );
        assert_eq!(
            realize_derivation(DerivationOp::Assoc, &n_sg, "vexa", PosCat::Noun, &l, &ex).text,
            "with vexa"
        );
    }

    #[test]
    fn ordinals_cover_words_teens_and_fallback() {
        let ex = Exceptions::default();
        let l = EmptyLookup;
        let num = noun_node("num", false, false);

        for (input, expected) in [
            ("1", "first"),
            ("2", "second"),
            ("3", "third"),
            ("10", "tenth"),
            ("11", "11th"),
            ("12", "12th"),
            ("13", "13th"),
            ("21", "21st"),
            ("22", "22nd"),
            ("23", "23rd"),
            ("111", "111th"),
            ("112", "112th"),
            ("113", "113th"),
            ("121", "121st"),
            ("four", "fourth"),
        ] {
            let res = realize_derivation(DerivationOp::Ord, &num, input, PosCat::Numeral, &l, &ex);
            assert_eq!(res.text, expected, "ordinal for {input}");
            assert_eq!(res.tier, RealizationTier::Tier1Direct);
        }

        let fallback =
            realize_derivation(DerivationOp::Ord, &num, "zort", PosCat::Numeral, &l, &ex);
        assert_eq!(fallback.text, "zort (ord.)");
        assert_eq!(fallback.tier, RealizationTier::Tier2Annotated);
    }

    #[test]
    fn participles_gerund_relativizer_vblz_inf_and_lookup_fallback() {
        let ex = Exceptions::default();
        let l = MapLookup(&[("e_v", "to skrem")]);
        let v = verb_node("e_v");
        let mut neg_v = verb_node("e_v");
        if let MeaningNode::Clause(c) = &mut neg_v {
            c.tam.negated = true;
        }
        let n_sg = noun_node("e_n", false, false);
        let n_pl = noun_node("e_n", true, false);
        let a = adj_node("e_a");

        assert_eq!(
            realize_derivation(DerivationOp::PrsPtcp, &v, "", PosCat::Verb, &l, &ex).text,
            "skremming"
        );
        assert_eq!(
            realize_derivation(
                DerivationOp::PrsPtcp,
                &neg_v,
                "skrem",
                PosCat::Verb,
                &l,
                &ex
            )
            .text,
            "not skremming"
        );
        assert_eq!(
            realize_derivation(DerivationOp::PstPtcp, &v, "skrem", PosCat::Verb, &l, &ex).text,
            "skremmed"
        );
        assert_eq!(
            realize_derivation(DerivationOp::Ptcp, &v, "skrem", PosCat::Verb, &l, &ex).text,
            "skrem (ptcp.)"
        );
        assert_eq!(
            realize_derivation(DerivationOp::Ger, &neg_v, "skrem", PosCat::Verb, &l, &ex).text,
            "not skremming"
        );
        assert_eq!(
            realize_derivation(
                DerivationOp::Relativizer,
                &n_sg,
                "in my kalo",
                PosCat::Noun,
                &l,
                &ex
            )
            .text,
            "the one in my kalo"
        );
        assert_eq!(
            realize_derivation(
                DerivationOp::Relativizer,
                &n_pl,
                "in my kalos",
                PosCat::Noun,
                &l,
                &ex
            )
            .text,
            "the ones in my kalos"
        );
        assert_eq!(
            realize_derivation(DerivationOp::Vblz, &a, "drel", PosCat::Adjective, &l, &ex).text,
            "become drel"
        );
        assert_eq!(
            realize_derivation(DerivationOp::Vblz, &n_sg, "kalo", PosCat::Noun, &l, &ex).text,
            "make kalo"
        );
        assert_eq!(
            realize_derivation(DerivationOp::Inf, &v, "skrem", PosCat::Verb, &l, &ex).text,
            "to skrem"
        );
        assert_eq!(
            realize_derivation(DerivationOp::Inf, &neg_v, "skrem", PosCat::Verb, &l, &ex).text,
            "not to skrem"
        );
    }

    #[test]
    fn adjz_advz_and_pos_shift_preserve_proper_noun_capitalization() {
        let ex = Exceptions::default();
        let l = EmptyLookup;
        let prop = noun_node("p1", false, true);
        let n = noun_node("n1", false, false);

        let p_adj = realize_derivation(
            DerivationOp::Adjz,
            &prop,
            "To-City",
            PosCat::ProperNoun,
            &l,
            &ex,
        );
        assert_eq!(p_adj.text, "of To-City");
        assert_eq!(p_adj.tier, RealizationTier::Tier2Annotated);

        assert_eq!(
            realize_derivation(DerivationOp::Adjz, &n, "kalo", PosCat::Noun, &l, &ex).text,
            "kalo (adj.)"
        );
        assert_eq!(
            realize_derivation(DerivationOp::Advz, &n, "kalo", PosCat::Noun, &l, &ex).text,
            "kalo (adv.)"
        );

        let shift_prop = realize_derivation(
            DerivationOp::PosShift {
                from: PosCat::ProperNoun,
                to: PosCat::Adjective,
            },
            &prop,
            "Kelnor",
            PosCat::ProperNoun,
            &l,
            &ex,
        );
        assert_eq!(shift_prop.text, "of Kelnor");
        assert_eq!(shift_prop.tier, RealizationTier::Tier2Annotated);

        assert_eq!(
            realize_derivation(
                DerivationOp::PosShift {
                    from: PosCat::Verb,
                    to: PosCat::Noun,
                },
                &verb_node("v1"),
                "blen",
                PosCat::Verb,
                &l,
                &ex,
            )
            .text,
            "blenning (n.)"
        );
        assert_eq!(
            realize_derivation(
                DerivationOp::PosShift {
                    from: PosCat::Adjective,
                    to: PosCat::Noun,
                },
                &adj_node("a1"),
                "drel",
                PosCat::Adjective,
                &l,
                &ex,
            )
            .text,
            "being drel (n.)"
        );
        assert_eq!(
            realize_derivation(
                DerivationOp::PosShift {
                    from: PosCat::Noun,
                    to: PosCat::Verb,
                },
                &n,
                "kalo",
                PosCat::Noun,
                &l,
                &ex,
            )
            .text,
            "kalo (v.)"
        );
        assert_eq!(
            realize_derivation(
                DerivationOp::PosShift {
                    from: PosCat::Verb,
                    to: PosCat::Adverb,
                },
                &verb_node("v1"),
                "blen",
                PosCat::Verb,
                &l,
                &ex,
            )
            .text,
            "blenning (adv.)"
        );
        let unsupported = realize_derivation(
            DerivationOp::PosShift {
                from: PosCat::Numeral,
                to: PosCat::Adverb,
            },
            &n,
            "tri",
            PosCat::Numeral,
            &l,
            &ex,
        );
        assert_eq!(unsupported.tier, RealizationTier::Tier3Fallback);
        assert_eq!(unsupported.unconsumed.len(), 1);
    }
}
