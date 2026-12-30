//! Three-tier English realizer for `MeaningNode`.

use pg_grammar_model::sem_op::{
    SemAspect, SemClauseLink, SemDefiniteness, SemDegree, SemGender, SemNumber, SemPerson,
};

use crate::meaning_node::{
    ArgSlot, ClauseNode, DirOp, DiscourseOp, EvidOp, GlossLookup, MeaningNode, ModHead, ModalOp,
    ModifierNode, NomHead, NominalNode, PersonSpec, Pivot, Predicate, RealizationTier,
    RealizeResult, ValencyOp, WrapOp,
};
use crate::realize_helpers::{
    append_possessive_mark, apply_case, be_form, build_modal_phrase, classify_tense,
    gerund_of_gloss, indefinite_article, infer_pos_cat, inner_nominal_is_plural, is_plural_num,
    is_prepositional_verb, is_third_sg, lookup_clean_gloss, merge_loose_person,
    modal_fallback_label, pluralize_noun, push_aside, push_person, push_word, split_gloss_neg,
    strip_leading_to, Acc, ModalCtx, PronCase, TenseBucket,
};
use crate::word_forms::{self, inflect, Exceptions, Form, HeadKind};

#[path = "realize_tests.rs"]
#[cfg(test)]
mod realize_tests;

/// Realizes a `MeaningNode` into English prose with three-tier provenance tracking.
pub(crate) fn realize_node(
    node: &MeaningNode,
    lookup: &impl GlossLookup,
    exceptions: &Exceptions,
) -> RealizeResult {
    let mut acc = Acc::new();
    let text = realize_inner(node, lookup, exceptions, &mut acc);
    acc.finish(text)
}

fn realize_inner(
    node: &MeaningNode,
    lookup: &impl GlossLookup,
    exceptions: &Exceptions,
    acc: &mut Acc,
) -> String {
    match node {
        MeaningNode::Clause(clause) => realize_clause(clause, None, lookup, exceptions, acc),
        MeaningNode::Nominal(nom) => realize_nominal(nom, lookup, exceptions, acc),
        MeaningNode::Modifier(modifier) => realize_modifier(modifier, lookup, exceptions, acc),
        MeaningNode::Wrap { op, inner, piece } => {
            realize_wrap(op, inner, *piece, lookup, exceptions, acc)
        }
    }
}

fn realize_wrap(
    op: &WrapOp,
    inner: &MeaningNode,
    piece: Option<usize>,
    lookup: &impl GlossLookup,
    exceptions: &Exceptions,
    acc: &mut Acc,
) -> String {
    match op {
        WrapOp::NegOuter => match inner {
            MeaningNode::Wrap {
                op: WrapOp::Modal { op: mop, negated },
                inner: m_inner,
                piece: m_piece,
            } => realize_wrap(
                &WrapOp::Modal {
                    op: *mop,
                    negated: !*negated,
                },
                m_inner,
                *m_piece,
                lookup,
                exceptions,
                acc,
            ),
            MeaningNode::Clause(clause) => {
                let mut negated_clause = clause.clone();
                negated_clause.tam.negated = !negated_clause.tam.negated;
                realize_clause(&negated_clause, None, lookup, exceptions, acc)
            }
            _ => {
                let text = realize_inner(inner, lookup, exceptions, acc);
                if text.is_empty() {
                    "not".to_string()
                } else {
                    acc.annotate(piece, "neg.");
                    format!("not {text}")
                }
            }
        },
        WrapOp::Modal { op: mop, negated } => match inner {
            MeaningNode::Clause(clause) => {
                let ctx = ModalCtx {
                    op: *mop,
                    negated: *negated,
                    piece,
                };
                realize_clause(clause, Some(ctx), lookup, exceptions, acc)
            }
            MeaningNode::Wrap {
                op: WrapOp::NegOuter,
                inner: next,
                ..
            } => realize_wrap(
                &WrapOp::Modal {
                    op: *mop,
                    negated: !*negated,
                },
                next,
                piece,
                lookup,
                exceptions,
                acc,
            ),
            _ => {
                let text = realize_inner(inner, lookup, exceptions, acc);
                match mop {
                    ModalOp::Speculative => {
                        acc.annotate(piece, "probably");
                        format!("probably {text}")
                    }
                    ModalOp::Dubitative => {
                        acc.annotate(piece, "doubt");
                        format!("{text} (doubt)")
                    }
                    _ => {
                        acc.fallback(piece, "modal wrapper requires a clause predicate");
                        format!("{text} ({})", modal_fallback_label(*mop, *negated))
                    }
                }
            }
        },
        WrapOp::Evidential { op: eop } => {
            let text = realize_inner(inner, lookup, exceptions, acc);
            let (prefix, suffix, label) = match eop {
                EvidOp::Evidential | EvidOp::Reportative => {
                    (Some("reportedly"), None, "reportedly")
                }
                EvidOp::Quotative => (None, Some("(quot.)"), "quot."),
                EvidOp::Inferential | EvidOp::Deductive => (Some("apparently"), None, "apparently"),
                EvidOp::Assumptive => (Some("presumably"), None, "presumably"),
                EvidOp::Visual => (None, Some("(seen)"), "seen"),
                EvidOp::NonVisual => (None, Some("(non-vis.)"), "non-vis."),
                EvidOp::Auditory => (None, Some("(heard)"), "heard"),
                EvidOp::Sensory => (None, Some("(sensed)"), "sensed"),
                EvidOp::Mirative => (None, Some("(surprisingly)"), "surprisingly"),
            };
            acc.annotate(piece, label);
            wrap_affix(&text, prefix, suffix)
        }
        WrapOp::ClauseLink { link } => {
            realize_clause_link(*link, inner, piece, lookup, exceptions, acc)
        }
        WrapOp::Connegative => {
            let text = realize_inner(inner, lookup, exceptions, acc);
            acc.annotate(piece, "conneg.");
            wrap_affix(&text, None, Some("(conneg.)"))
        }
        WrapOp::Honorific => {
            let text = realize_inner(inner, lookup, exceptions, acc);
            acc.annotate(piece, "hon.");
            wrap_affix(&text, None, Some("(hon.)"))
        }
        WrapOp::Deictic => {
            let text = realize_inner(inner, lookup, exceptions, acc);
            acc.annotate(piece, "deic.");
            wrap_affix(&text, None, Some("(deic.)"))
        }
        WrapOp::Redup => {
            let text = realize_inner(inner, lookup, exceptions, acc);
            acc.annotate(piece, "redup.");
            wrap_affix(&text, None, Some("(redup.)"))
        }
        WrapOp::Pluractional => {
            let text = realize_inner(inner, lookup, exceptions, acc);
            acc.annotate(piece, "repeatedly");
            wrap_affix(&text, None, Some("(repeatedly)"))
        }
        WrapOp::Discourse { op: dop } => {
            let text = realize_inner(inner, lookup, exceptions, acc);
            let (prefix, suffix, label) = match dop {
                DiscourseOp::Emphatic => (None, Some("(emph.)"), "emph."),
                DiscourseOp::Even => (Some("even"), None, "even"),
                DiscourseOp::Only => (Some("only"), None, "only"),
                DiscourseOp::Contrast => (None, Some("(contrast)"), "contrast"),
            };
            acc.annotate(piece, label);
            wrap_affix(&text, prefix, suffix)
        }
        WrapOp::Directional { op: dop } => {
            let text = realize_inner(inner, lookup, exceptions, acc);
            let (suffix, label) = match dop {
                DirOp::Ventive => ("(hither)", "hither"),
                DirOp::Itive => ("(thither)", "thither"),
                DirOp::Upward => ("(up)", "up"),
                DirOp::Downward => ("(down)", "down"),
            };
            acc.annotate(piece, label);
            wrap_affix(&text, None, Some(suffix))
        }
    }
}

fn wrap_affix(text: &str, prefix: Option<&str>, suffix: Option<&str>) -> String {
    let mut out = String::new();
    if let Some(p) = prefix {
        push_word(&mut out, p);
    }
    push_word(&mut out, text);
    if let Some(s) = suffix {
        push_word(&mut out, s);
    }
    out
}

fn realize_clause_link(
    link: SemClauseLink,
    inner: &MeaningNode,
    piece: Option<usize>,
    lookup: &impl GlossLookup,
    exceptions: &Exceptions,
    acc: &mut Acc,
) -> String {
    if link == SemClauseLink::Conv {
        if let MeaningNode::Clause(clause) = inner {
            if let Some(conv) = try_realize_converb(clause, piece, lookup, exceptions, acc) {
                return conv;
            }
        }
    }
    if link == SemClauseLink::Ger {
        if let MeaningNode::Clause(clause) = inner {
            if let Some(ger) = try_realize_gerund(clause, lookup, exceptions, acc) {
                return ger;
            }
        }
    }
    let text = realize_inner(inner, lookup, exceptions, acc);
    match link {
        SemClauseLink::Rel => {
            acc.annotate(piece, "rel.");
            match inner {
                MeaningNode::Nominal(_) => wrap_affix(&text, Some("the one(s)"), None),
                MeaningNode::Modifier(_) => format!("who/that is {text}"),
                _ => format!("who/that {text}"),
            }
        }
        SemClauseLink::Conv => {
            acc.annotate(piece, "conv.");
            format!("while {text}")
        }
        SemClauseLink::Ger => {
            acc.annotate(piece, "ger.");
            text
        }
        SemClauseLink::Ss => {
            acc.annotate(piece, "SS");
            wrap_affix(&text, None, Some("(SS)"))
        }
        SemClauseLink::Ds => {
            acc.annotate(piece, "DS");
            wrap_affix(&text, None, Some("(DS)"))
        }
        SemClauseLink::Seq => {
            acc.annotate(piece, "seq.");
            format!("and then {text}")
        }
        SemClauseLink::Sim => {
            acc.annotate(piece, "sim.");
            format!("while {text}")
        }
        SemClauseLink::Purp => {
            acc.annotate(piece, "purp.");
            format!("in order to {}", strip_leading_to(&text))
        }
        SemClauseLink::Cond => {
            acc.annotate(piece, "cond.");
            format!("if {text}")
        }
    }
}

fn try_realize_converb(
    clause: &ClauseNode,
    piece: Option<usize>,
    lookup: &impl GlossLookup,
    exceptions: &Exceptions,
    acc: &mut Acc,
) -> Option<String> {
    let has_subject = clause.args.actor.is_some();
    if has_subject || clause.tam.question {
        return None;
    }
    match clause.pred.as_ref() {
        Predicate::Copula { inner } => {
            let inner_text = realize_inner(inner, lookup, exceptions, acc);
            acc.annotate(piece, "conv.");
            if clause.tam.negated {
                Some(format!("without being {inner_text}"))
            } else {
                Some(format!("while being {inner_text}"))
            }
        }
        Predicate::Lex { head } => {
            let gloss = lookup_clean_gloss(head, lookup, acc);
            let ing = gerund_of_gloss(&gloss, exceptions);
            acc.annotate(piece, "conv.");
            if clause.tam.negated {
                Some(format!("without {ing}"))
            } else if clause.tam.aspects.iter().any(|a| {
                matches!(
                    a,
                    SemAspect::Aorist
                        | SemAspect::Progressive
                        | SemAspect::Continuous
                        | SemAspect::Imperfective
                )
            }) {
                Some(format!("while {ing}"))
            } else {
                Some(ing)
            }
        }
        _ => None,
    }
}

fn try_realize_gerund(
    clause: &ClauseNode,
    lookup: &impl GlossLookup,
    exceptions: &Exceptions,
    acc: &mut Acc,
) -> Option<String> {
    if clause.args.actor.is_some() || clause.tam.question {
        return None;
    }
    match clause.pred.as_ref() {
        Predicate::Lex { head } => {
            let gloss = lookup_clean_gloss(head, lookup, acc);
            let ing = gerund_of_gloss(&gloss, exceptions);
            if clause.tam.negated {
                Some(format!("not {ing}"))
            } else {
                Some(ing)
            }
        }
        Predicate::Copula { inner } => {
            let inner_text = realize_inner(inner, lookup, exceptions, acc);
            if clause.tam.negated {
                Some(format!("not being {inner_text}"))
            } else {
                Some(format!("being {inner_text}"))
            }
        }
        _ => None,
    }
}

fn is_non_finite_verb_deriv(op: crate::meaning_node::DerivationOp) -> bool {
    use crate::meaning_node::DerivationOp;
    matches!(
        op,
        DerivationOp::Nmlz
            | DerivationOp::AgentNmlz
            | DerivationOp::InstrumentNmlz
            | DerivationOp::ActionNmlz
            | DerivationOp::PlaceNmlz
            | DerivationOp::Inf
            | DerivationOp::Ptcp
            | DerivationOp::PrsPtcp
            | DerivationOp::PstPtcp
            | DerivationOp::Ger
    )
}

fn peel_clause_ref(mut node: &MeaningNode) -> Option<&ClauseNode> {
    loop {
        match node {
            MeaningNode::Clause(c) => return Some(c),
            MeaningNode::Wrap { inner, .. } => node = inner,
            _ => return None,
        }
    }
}

fn base_predicate_phrase(
    pred: &Predicate,
    lookup: &impl GlossLookup,
    exceptions: &Exceptions,
    acc: &mut Acc,
) -> String {
    let mut valency = Vec::new();
    let core = unwrap_valency(pred, &mut valency);
    valency.reverse();
    let mut base = match core {
        CorePred::Lex(head) => lookup_clean_gloss(head, lookup, acc),
        CorePred::Copula(inner) => format!("be {}", realize_inner(inner, lookup, exceptions, acc)),
        CorePred::Derived { op, inner } => {
            let (text, _failed) = realize_derived(op, inner, lookup, exceptions, acc);
            text
        }
    };
    for v in valency {
        base = match v {
            ValencyOp::Passive => {
                let pp = inflect(&base, Form::PastParticiple, HeadKind::Verb, exceptions);
                format!("be {pp}")
            }
            ValencyOp::Causative => format!("cause to {base}"),
            ValencyOp::Applicative => format!("{base} for"),
            ValencyOp::Reciprocal => format!("{base} each other"),
            ValencyOp::Reflexive => format!("{base} oneself"),
        };
    }
    base
}

fn realize_derived(
    op: crate::meaning_node::DerivationOp,
    inner: &MeaningNode,
    lookup: &impl GlossLookup,
    exceptions: &Exceptions,
    acc: &mut Acc,
) -> (String, bool) {
    if is_non_finite_verb_deriv(op) {
        if let Some(clause) = peel_clause_ref(inner) {
            let has_finite = clause.args.actor.is_some()
                || clause.args.patient.is_some()
                || clause.args.recipient.is_some()
                || clause.tam.tense.is_some()
                || !clause.tam.aspects.is_empty()
                || clause.tam.mood.is_some()
                || clause.tam.question;
            if has_finite {
                let text = realize_inner(inner, lookup, exceptions, acc);
                acc.fallback(None, "finite clause inside non-finite derivation");
                return (text, true);
            }
            let base = base_predicate_phrase(&clause.pred, lookup, exceptions, acc);
            let inner_pos = infer_pos_cat(inner);
            let res = crate::derive_realize::realize_derivation(
                op, inner, &base, inner_pos, lookup, exceptions,
            );
            let failed = res.tier == RealizationTier::Tier3Fallback;
            let text = acc.absorb(res);
            return (text, failed);
        }
    }
    let inner_text = realize_inner(inner, lookup, exceptions, acc);
    let inner_pos = infer_pos_cat(inner);
    let res = crate::derive_realize::realize_derivation(
        op,
        inner,
        &inner_text,
        inner_pos,
        lookup,
        exceptions,
    );
    let failed = res.tier == RealizationTier::Tier3Fallback;
    let text = acc.absorb(res);
    (text, failed)
}

fn realize_nominal(
    nom: &NominalNode,
    lookup: &impl GlossLookup,
    exceptions: &Exceptions,
    acc: &mut Acc,
) -> String {
    // Delegate proper nouns directly so capitalization and raw gloss cleaning stay intact.
    if let NomHead::Lex { head } = nom.head.as_ref() {
        if head.is_proper_name {
            let raw = lookup
                .gloss_of(head)
                .or_else(|| head.root_key.clone())
                .unwrap_or_else(|| {
                    acc.fallback(None, "missing gloss");
                    head.entry.clone()
                });
            let res = crate::names::realize_proper_name(nom, &raw, exceptions);
            return acc.absorb(res);
        }
    }

    let (body, is_derived, derived_failed) = match nom.head.as_ref() {
        NomHead::Lex { head } => {
            let gloss = lookup_clean_gloss(head, lookup, acc);
            (gloss, false, false)
        }
        NomHead::Derived { op, inner, .. } => {
            let (text, failed) = realize_derived(*op, inner, lookup, exceptions, acc);
            (text, true, failed)
        }
    };

    let mut phrase = String::new();
    let has_owner = nom.owner.is_some();

    // Definiteness sits before the noun head (and after case prepositions, e.g. "in the house").
    let is_rel_head = body.starts_with("the one ") || body.starts_with("the ones ");
    match nom.definiteness {
        Some(SemDefiniteness::Definite) => {
            if has_owner {
                acc.concord(None, "definite article suppressed on possessed nominal");
            } else if body.starts_with("the ") {
                // Derived relativizer already emits "the one(s) ...".
            } else {
                push_word(&mut phrase, "the");
            }
        }
        Some(SemDefiniteness::Indefinite) => {
            if has_owner {
                acc.concord(None, "indefinite article suppressed on possessed nominal");
            } else if is_plural_num(nom.number) {
                acc.concord(None, "plural indefinite unmarked in English");
            } else if is_rel_head {
                // Avoid emitting "a the one ...".
            } else {
                push_word(&mut phrase, indefinite_article(&body));
            }
        }
        Some(SemDefiniteness::Specific) => {
            acc.concord(None, "specific marker unmarked in English");
        }
        Some(SemDefiniteness::NonSpecific) => {
            acc.concord(None, "non-specific marker unmarked in English");
        }
        None => {}
    }

    if let Some(ref owner) = nom.owner {
        let mut owner_str = String::new();
        match owner {
            ArgSlot::Pron(spec) => {
                let mut spec = spec.clone();
                merge_loose_person(&mut spec, None, nom.loose_clusivity);
                push_person(&mut owner_str, &spec, PronCase::Possessor, acc);
            }
            ArgSlot::Node(node) => {
                let inner_text = realize_inner(node, lookup, exceptions, acc);
                acc.fallback(None, "embedded node possessor not yet supported");
                owner_str = inner_text;
                append_possessive_mark(&mut owner_str);
            }
        }
        push_word(&mut phrase, &owner_str);
    }

    let plural = is_plural_num(nom.number);
    if plural && !is_derived && !derived_failed {
        push_word(&mut phrase, &pluralize_noun(&body, exceptions));
    } else if plural && is_derived && !derived_failed && body.starts_with("the one ") {
        let plural_rel = format!("the ones {}", &body["the one ".len()..]);
        push_word(&mut phrase, &plural_rel);
    } else {
        push_word(&mut phrase, &body);
        if plural
            && is_derived
            && !derived_failed
            && !body.starts_with("the ones")
            && !body.contains("ones ")
        {
            push_word(&mut phrase, "(pl.)");
            acc.annotate(None, "pl.");
        }
    }

    match nom.number {
        Some(SemNumber::Dual) => phrase.push_str(" (two)"),
        Some(SemNumber::Trial) => {
            acc.fallback(None, "trial number not supported in English");
            phrase.push_str(" (three)");
        }
        Some(SemNumber::Paucal) => {
            acc.fallback(None, "paucal number not supported in English");
            phrase.push_str(" (few)");
        }
        _ => {}
    }

    if nom.possessive_mark {
        // Lifted refusal: POSS+OWNER now renders "my house's".
        append_possessive_mark(&mut phrase);
    }

    // Stacked cases apply inner-to-outer so [Locative, Ablative] gives "from in the house".
    for &case in &nom.cases {
        apply_case(&mut phrase, case, acc);
    }

    phrase
}

fn realize_modifier(
    modifier: &ModifierNode,
    lookup: &impl GlossLookup,
    exceptions: &Exceptions,
    acc: &mut Acc,
) -> String {
    let base = match modifier.head.as_ref() {
        ModHead::Lex { head } => lookup_clean_gloss(head, lookup, acc),
        ModHead::Derived { op, inner, .. } => {
            let (text, failed) = realize_derived(*op, inner, lookup, exceptions, acc);
            if failed {
                return text;
            }
            text
        }
    };
    match modifier.degree {
        Some(SemDegree::Comparative) => {
            inflect(&base, Form::Comparative, HeadKind::Adjective, exceptions)
        }
        Some(SemDegree::Superlative) => {
            inflect(&base, Form::Superlative, HeadKind::Adjective, exceptions)
        }
        Some(SemDegree::Positive) => {
            acc.concord(None, "positive degree unmarked in English");
            base
        }
        None => base,
    }
}

/// Core predicate unwrapped from any inside-out `Predicate::Valency` layers.
enum CorePred<'a> {
    Lex(&'a crate::meaning_node::LexHead),
    Copula(&'a MeaningNode),
    Derived {
        op: crate::meaning_node::DerivationOp,
        inner: &'a MeaningNode,
    },
}

fn unwrap_valency<'a>(pred: &'a Predicate, ops: &mut Vec<ValencyOp>) -> CorePred<'a> {
    match pred {
        Predicate::Valency { op, inner, .. } => {
            ops.push(*op);
            unwrap_valency(inner, ops)
        }
        Predicate::Lex { head } => CorePred::Lex(head),
        Predicate::Copula { inner } => CorePred::Copula(inner),
        Predicate::Derived { op, inner, .. } => CorePred::Derived { op: *op, inner },
    }
}

fn resolve_slot(
    slot: Option<&ArgSlot>,
    acc: &mut Acc,
    lookup: &impl GlossLookup,
    exceptions: &Exceptions,
) -> (Option<PersonSpec>, Option<String>) {
    match slot {
        None => (None, None),
        Some(ArgSlot::Pron(spec)) => (Some(spec.clone()), None),
        Some(ArgSlot::Node(node)) => {
            let text = realize_inner(node, lookup, exceptions, acc);
            acc.fallback(None, "embedded node argument not yet supported");
            (None, Some(text))
        }
    }
}

fn realize_clause(
    clause: &ClauseNode,
    modal_ctx: Option<ModalCtx>,
    lookup: &impl GlossLookup,
    exceptions: &Exceptions,
    acc: &mut Acc,
) -> String {
    let mut valency_outer_to_inner = Vec::new();
    let core = unwrap_valency(&clause.pred, &mut valency_outer_to_inner);
    // Reverse to apply innermost-to-outermost.
    valency_outer_to_inner.reverse();
    let valency = valency_outer_to_inner;

    let (is_copula, copula_plural, base_gloss, core_failed) = match core {
        CorePred::Lex(head) => (false, false, lookup_clean_gloss(head, lookup, acc), false),
        CorePred::Copula(inner) => {
            let inner_text = realize_inner(inner, lookup, exceptions, acc);
            let plural = inner_nominal_is_plural(inner);
            (true, plural, format!("be {inner_text}"), false)
        }
        CorePred::Derived { op, inner } => {
            let (text, failed) = realize_derived(op, inner, lookup, exceptions, acc);
            let done = failed || op == crate::meaning_node::DerivationOp::Inf;
            (false, false, text, done)
        }
    };

    if core_failed {
        return base_gloss;
    }

    let (gloss_neg, gloss) = split_gloss_neg(&base_gloss);
    let (head, rest) = gloss.split_once(' ').unwrap_or((gloss, ""));
    let is_be = head.eq_ignore_ascii_case("be");
    let prepositional = is_prepositional_verb(gloss);
    let takes_object = !is_be || prepositional;

    // Resolve arguments, applying direct/inverse swap when marked.
    let (raw_actor, raw_patient) = if clause.args.inverse {
        (clause.args.patient.as_ref(), clause.args.actor.as_ref())
    } else {
        (clause.args.actor.as_ref(), clause.args.patient.as_ref())
    };
    let (mut actor_spec, actor_node_text) = resolve_slot(raw_actor, acc, lookup, exceptions);
    let (patient_spec, patient_node_text) = resolve_slot(raw_patient, acc, lookup, exceptions);
    let (recip_spec, recip_node_text) =
        resolve_slot(clause.args.recipient.as_ref(), acc, lookup, exceptions);
    if clause.args.erg.is_some() || clause.args.abs.is_some() {
        acc.fallback(None, "ergative/absolutive alignment not yet supported");
    }

    // Valency operations unwrap around the core predicate.
    let mut val_passive = false;
    let mut val_reflexive = false;
    let mut val_reciprocal = false;
    let mut val_applicative = false;
    let mut val_causative = false;
    for op in &valency {
        match op {
            ValencyOp::Passive => val_passive = true,
            ValencyOp::Reflexive => val_reflexive = true,
            ValencyOp::Reciprocal => val_reciprocal = true,
            ValencyOp::Applicative => val_applicative = true,
            ValencyOp::Causative => val_causative = true,
        }
    }

    // Symmetrical voice pivot mapping.
    let mut pivot_passive = false;
    let mut pivot_reflexive = false;
    let mut pivot_reciprocal = false;
    let mut impersonal_passive = false;
    let mut focus_note: Option<&'static str> = None;
    match clause.pivot {
        Pivot::Actor => {}
        Pivot::Patient | Pivot::Passive => pivot_passive = true,
        Pivot::ImpersonalPassive => {
            pivot_passive = true;
            impersonal_passive = true;
            acc.annotate(None, "impers. pass.");
        }
        Pivot::Reflexive => pivot_reflexive = true,
        Pivot::Reciprocal => pivot_reciprocal = true,
        Pivot::Antipassive => focus_note = Some("(antipass.)"),
        Pivot::Middle => focus_note = Some("(mid.)"),
        Pivot::Locative => focus_note = Some("(loc. focus)"),
        Pivot::Instrumental => focus_note = Some("(instr. focus)"),
        Pivot::Benefactive => focus_note = Some("(ben. focus)"),
        Pivot::Goal => focus_note = Some("(goal focus)"),
        Pivot::Circumstantial => focus_note = Some("(circum. focus)"),
        Pivot::Stative => pivot_passive = true,
    }
    if let Some(note) = focus_note {
        acc.annotate(None, note.trim_matches(['(', ')']));
    }

    let is_passive = (pivot_passive || val_passive) && !is_be;
    let is_reflexive = pivot_reflexive || val_reflexive;
    let is_reciprocal = pivot_reciprocal || val_reciprocal;
    if (pivot_passive || val_passive) && is_be && !is_copula {
        acc.fallback(None, "cannot passivize a be-verb");
    }
    if !takes_object
        && !val_causative
        && !is_passive
        && (patient_spec.is_some() || patient_node_text.is_some())
    {
        acc.fallback(None, "non-prepositional be-verb does not take an object");
    }

    use crate::meaning_node::CoreMood;
    let mood = clause.tam.mood;
    let imperative = mood == Some(CoreMood::Imperative);
    let infinitive = mood == Some(CoreMood::Infinitive);
    let conditional = mood == Some(CoreMood::Conditional);
    let subjunctive = mood == Some(CoreMood::Subjunctive);
    let optative = mood == Some(CoreMood::Optative);
    let jussive = mood == Some(CoreMood::Jussive);
    let irrealis = mood == Some(CoreMood::Irrealis);
    let indicative = mood.is_none() || mood == Some(CoreMood::Indicative);

    // Subject selection for active vs passive.
    let mut by_agent: Option<(Option<PersonSpec>, Option<String>)> = None;
    let (mut subject, subject_node_text) =
        if is_passive && (patient_spec.is_some() || patient_node_text.is_some()) {
            if actor_spec.is_some() || actor_node_text.is_some() {
                by_agent = Some((actor_spec.take(), actor_node_text));
            }
            (patient_spec.clone(), patient_node_text.clone())
        } else if impersonal_passive && actor_spec.is_none() && actor_node_text.is_none() {
            (
                Some(PersonSpec {
                    person: Some(SemPerson::Third),
                    number: Some(SemNumber::Singular),
                    gender: Some(SemGender::Neuter),
                    clusivity: None,
                }),
                None,
            )
        } else {
            (actor_spec.take(), actor_node_text)
        };

    // Merge loose number / clusivity onto the clause subject when appropriate.
    if let Some(ref mut spec) = subject {
        if imperative {
            if spec.person != Some(SemPerson::Second) {
                acc.fallback(None, "imperative requires second-person subject");
                subject = None;
            } else {
                merge_loose_person(spec, clause.loose_number, None);
            }
        } else if !infinitive {
            merge_loose_person(spec, clause.loose_number, clause.loose_clusivity);
        }
    } else if imperative && clause.loose_number.is_some() {
        subject = Some(PersonSpec {
            person: Some(SemPerson::Second),
            number: clause.loose_number,
            gender: None,
            clusivity: None,
        });
    } else if (clause.loose_number.is_some() || clause.loose_clusivity.is_some())
        && !is_copula
        && modal_ctx.is_none()
        && !jussive
        && !optative
    {
        acc.fallback(None, "loose number/clusivity without a subject");
    }

    let named = !imperative
        && !infinitive
        && (subject.as_ref().is_some_and(|s| s.person.is_some()) || subject_node_text.is_some());

    // Classify tense and aspects.
    let (mut bucket, tense_implies_perfect, tense_note) = classify_tense(clause.tam.tense, acc);
    let mut has_perfect = tense_implies_perfect;
    let mut has_progressive = false;
    let mut has_habitual = false;
    let mut has_perfective = false;
    let mut aspect_notes: Vec<&'static str> = Vec::new();
    let mut inchoative = false;
    let mut cessative = false;
    for &aspect in &clause.tam.aspects {
        match aspect {
            SemAspect::Perfect => has_perfect = true,
            SemAspect::Progressive | SemAspect::Continuous | SemAspect::Imperfective => {
                has_progressive = true;
            }
            SemAspect::Habitual => has_habitual = true,
            SemAspect::Perfective => has_perfective = true,
            SemAspect::Aorist => {
                acc.concord(None, "aorist absorbed as simple tense");
            }
            SemAspect::Resultative => {
                acc.annotate(None, "result.");
                aspect_notes.push("(result.)");
            }
            SemAspect::Iterative => {
                acc.annotate(None, "repeatedly");
                aspect_notes.push("(repeatedly)");
            }
            SemAspect::Frequentative => {
                acc.annotate(None, "frequently");
                aspect_notes.push("(frequently)");
            }
            SemAspect::Inchoative => {
                acc.annotate(None, "inchoative");
                inchoative = true;
            }
            SemAspect::Cessative => {
                acc.annotate(None, "cessative");
                cessative = true;
            }
            SemAspect::Durative => {
                acc.annotate(None, "dur.");
                aspect_notes.push("(dur.)");
            }
            SemAspect::Punctual => {
                acc.annotate(None, "punct.");
                aspect_notes.push("(punct.)");
            }
            SemAspect::Stative => {
                acc.annotate(None, "stat.");
                aspect_notes.push("(stat.)");
            }
            SemAspect::Distributive => {
                acc.annotate(None, "distr.");
                aspect_notes.push("(distr.)");
            }
        }
    }

    if has_perfective && bucket == TenseBucket::Present && clause.tam.tense.is_none() {
        bucket = TenseBucket::Past;
    }
    let past = bucket == TenseBucket::Past;
    let future = bucket == TenseBucket::Future;

    let negative = clause.tam.negated;
    let question = clause.tam.question;
    let neg_do = negative || gloss_neg;

    // Genuine mood+tense mismatches fall back to Tier 3.
    if (imperative || infinitive) && (past || future) {
        acc.fallback(None, "incompatible tense on imperative/infinitive");
    }
    if question && !indicative && modal_ctx.is_none() {
        acc.fallback(None, "question unsupported on non-indicative mood");
    }
    if question && modal_ctx.is_some_and(|m| m.op == ModalOp::Speculative) {
        acc.fallback(None, "question unsupported on speculative modal");
    }

    // Determine object pronoun (when active and verb takes an object).
    let (obj_spec, obj_node_text) =
        if !val_causative && !is_passive && !is_reflexive && !is_reciprocal && takes_object {
            (patient_spec.as_ref(), patient_node_text.as_deref())
        } else {
            (None, None)
        };
    let caus_obj = if val_causative && !is_passive {
        (patient_spec.as_ref(), patient_node_text.as_deref())
    } else {
        (None, None)
    };

    // Optative uses "let's <v>" (1PL) or "may <subj> <v>"; jussive uses "let <obj> <v>".
    if optative || jussive {
        let mut out = String::new();
        let is_1pl = subject
            .as_ref()
            .is_some_and(|s| s.person == Some(SemPerson::First) && is_plural_num(s.number));
        if jussive {
            push_word(&mut out, "let");
            if let Some(ref spec) = subject {
                push_person(&mut out, spec, PronCase::Object, acc);
            } else if let Some(ref nt) = subject_node_text {
                push_word(&mut out, nt);
            } else if let Some(spec) = patient_spec.as_ref() {
                push_person(&mut out, spec, PronCase::Object, acc);
            }
            if neg_do {
                push_word(&mut out, "not");
            }
        } else if is_1pl {
            push_word(&mut out, "let's");
            if neg_do {
                push_word(&mut out, "not");
            }
        } else {
            push_word(&mut out, "may");
            if let Some(ref spec) = subject {
                push_person(&mut out, spec, PronCase::Subject, acc);
            } else if let Some(ref nt) = subject_node_text {
                push_word(&mut out, nt);
            }
            if neg_do {
                push_word(&mut out, "not");
            }
        }
        append_bare_predicate(
            &mut out,
            gloss,
            is_be,
            rest,
            is_passive,
            val_causative,
            caus_obj,
            obj_spec,
            obj_node_text,
            is_reflexive,
            is_reciprocal,
            subject.as_ref(),
            prepositional,
            exceptions,
            acc,
        );
        append_post_notes(
            &mut out,
            val_applicative,
            recip_spec.as_ref(),
            recip_node_text.as_deref(),
            &by_agent,
            focus_note,
            tense_note,
            &aspect_notes,
            acc,
        );
        return out;
    }

    // Build modal phrase if wrapped in `WrapOp::Modal`.
    let modal_phrase = modal_ctx
        .map(|m| build_modal_phrase(m, bucket, subject.as_ref(), imperative, question, acc));
    let speculative_prefix = modal_phrase.as_ref().and_then(|m| m.prefix_adv);
    let modal_suffix = modal_phrase.as_ref().and_then(|m| m.suffix_note);
    let has_aux_modal = modal_phrase
        .as_ref()
        .is_some_and(|m| !m.first_aux.is_empty());

    // Effective polarity: modal negation can replace inner negation cleanly.
    let (eff_neg, fuse_cannot, double_neg) = match &modal_phrase {
        Some(m) if has_aux_modal => (
            m.neg || negative || gloss_neg,
            m.fuse_cannot && m.neg && !negative && !gloss_neg,
            m.neg && negative,
        ),
        Some(m) => (m.neg || negative || gloss_neg, false, m.neg && negative),
        None => (neg_do, false, negative && gloss_neg),
    };

    let subj_ref = subject.as_ref();
    let third = is_third_sg(subj_ref);

    // Build the verb phrase chain from first auxiliary to main verb.
    #[derive(Clone, Copy)]
    enum Helper {
        Have,
        BeProg,
        BePass,
    }
    let lead_mood_modal = if has_aux_modal || imperative || infinitive {
        ""
    } else if conditional || irrealis {
        "would"
    } else if subjunctive {
        "may"
    } else if future {
        "will"
    } else if past && has_habitual && !eff_neg && !question {
        "used to"
    } else {
        ""
    };
    if irrealis {
        acc.annotate(None, "irrealis");
        aspect_notes.push("(irrealis)");
    }

    // A past under conditional/subjunctive/irrealis is expressed with `have`.
    let need_have =
        has_perfect || (past && !indicative && !has_aux_modal && !imperative && !infinitive);
    let chain = [
        need_have.then_some(Helper::Have),
        has_progressive.then_some(Helper::BeProg),
        is_passive.then_some(Helper::BePass),
    ];

    let finite = !has_aux_modal && lead_mood_modal.is_empty() && !imperative && !infinitive;
    let mut words: Vec<String> = Vec::new();
    let mut modal_rest: Vec<String> = Vec::new();
    if let Some(ref m) = modal_phrase {
        if has_aux_modal {
            words.push(m.first_aux.clone());
            modal_rest = m.rest_words.clone();
        }
    } else if !lead_mood_modal.is_empty() {
        words.push(lead_mood_modal.to_string());
    }

    let mut form: Option<Form> = None;
    let mut helped = has_aux_modal || !lead_mood_modal.is_empty();
    if !modal_rest.is_empty() {
        words.extend(modal_rest.iter().cloned());
    }

    for helper in chain.into_iter().flatten() {
        let first = !helped && finite;
        helped = true;
        if first {
            form = past.then_some(Form::Past);
        }
        words.push(match helper {
            Helper::Have => match form {
                Some(Form::Past | Form::PastParticiple) => "had",
                Some(Form::PresentParticiple) => "having",
                _ if first && third => "has",
                _ => "have",
            }
            .to_string(),
            Helper::BeProg | Helper::BePass => {
                if !first && form.is_none() {
                    "be".to_string()
                } else if is_copula && !named && first {
                    match form {
                        Some(Form::Past) if copula_plural => "were".to_string(),
                        Some(Form::Past) => "was".to_string(),
                        None if copula_plural => "are".to_string(),
                        None => "is".to_string(),
                        _ => be_form(form, subj_ref).to_string(),
                    }
                } else {
                    be_form(form, subj_ref).to_string()
                }
            }
        });
        form = Some(match helper {
            Helper::BeProg => Form::PresentParticiple,
            Helper::Have | Helper::BePass => Form::PastParticiple,
        });
    }
    let main_first = !helped && finite;
    if main_first {
        form = if past {
            Some(Form::Past)
        } else {
            third.then_some(Form::ThirdSingular)
        };
    }

    // Do-support for non-`be` main verbs under negation or question.
    let mut tail = String::new();
    let has_object = is_reflexive || obj_spec.is_some() || obj_node_text.is_some();
    if main_first && !is_be && (eff_neg || question) {
        let support = match form {
            Some(Form::Past) => "did",
            Some(_) => "does",
            None => "do",
        };
        words.push(support.to_string());
        form = None;
    } else if imperative && eff_neg && !has_aux_modal {
        words.insert(0, "do".to_string());
    }

    // Main verb (with optional causative / inchoative / cessative wrapper).
    if val_causative {
        let caus_word = if caus_obj.0.is_some() || caus_obj.1.is_some() {
            "make"
        } else {
            "cause"
        };
        let mut cw = match form {
            Some(f) => inflect(caus_word, f, HeadKind::Verb, exceptions),
            None => caus_word.to_string(),
        };
        if let Some(ps) = caus_obj.0 {
            let mut obj = String::new();
            push_person(&mut obj, ps, PronCase::Object, acc);
            push_word(&mut cw, &obj);
        } else if let Some(nt) = caus_obj.1 {
            push_word(&mut cw, nt);
        } else {
            push_word(&mut cw, "to");
        }
        push_word(&mut cw, gloss);
        words.push(cw);
    } else if inchoative {
        let sw = match form {
            Some(f) => inflect("start", f, HeadKind::Verb, exceptions),
            None => "start".to_string(),
        };
        words.push(format!("{sw} to {gloss}"));
    } else if cessative {
        let sw = match form {
            Some(f) => inflect("stop", f, HeadKind::Verb, exceptions),
            None => "stop".to_string(),
        };
        words.push(format!("{sw} {}", gerund_of_gloss(gloss, exceptions)));
    } else if is_be {
        let be_word = match form {
            // Copula with no actor defaults to "is"/"are"/"was"/"were" instead of bare "be".
            None if is_copula && main_first && !named => {
                if copula_plural {
                    "are"
                } else {
                    "is"
                }
            }
            Some(Form::Past) if is_copula && !named => {
                if copula_plural {
                    "were"
                } else {
                    "was"
                }
            }
            None if !main_first || subj_ref.is_none_or(|s| s.person.is_none()) => "be",
            _ => be_form(form, subj_ref),
        };
        words.push(be_word.to_string());
        if !rest.is_empty() {
            words.push(rest.to_string());
        }
    } else {
        let mut verb = match form {
            Some(f) => inflect(gloss, f, HeadKind::Verb, exceptions),
            None => gloss.to_string(),
        };
        let after_head = &gloss[word_forms::head(gloss, HeadKind::Verb).1..];
        if has_object && !prepositional && verb.ends_with(after_head) {
            verb.truncate(verb.len() - after_head.len());
            tail.push_str(after_head.trim_start());
        }
        words.push(verb);
    }

    // Assemble final clause string.
    let mut out = String::new();
    if let Some(adv) = speculative_prefix {
        push_word(&mut out, adv);
    }
    let mut iter = words.into_iter();
    if question {
        push_word(&mut out, &iter.next().unwrap_or_default());
    }
    if named {
        if let Some(ref spec) = subject {
            push_person(&mut out, spec, PronCase::Subject, acc);
        } else if let Some(ref nt) = subject_node_text {
            push_word(&mut out, nt);
        }
    }

    if infinitive {
        push_word(&mut out, if eff_neg { "not to" } else { "to" });
        if double_neg {
            push_word(&mut out, "not");
        }
    } else if eff_neg && imperative {
        push_word(&mut out, &iter.next().unwrap_or_default());
        push_word(&mut out, "not");
        if double_neg {
            push_word(&mut out, "not");
        }
    }

    // "used to" covers simple positive past; otherwise "usually" follows the first aux/subject.
    let place_usually_after_first = has_habitual && lead_mood_modal != "used to";
    let mut usually_pending = place_usually_after_first
        && (!is_be || !named)
        && !is_passive
        && !eff_neg
        && !question
        && main_first;
    let mut usually_after_aux = place_usually_after_first && !usually_pending;

    let mut after_first = if question && eff_neg {
        push_word(&mut out, "not");
        false
    } else {
        eff_neg && !imperative && !infinitive
    };
    let mut extra_not = double_neg && !imperative && !infinitive;

    if usually_pending {
        push_word(&mut out, "usually");
        usually_pending = false;
    }

    let mut emitted_first = question;
    if emitted_first && std::mem::take(&mut usually_after_aux) {
        push_word(&mut out, "usually");
    }

    for word in iter {
        if !emitted_first && fuse_cannot && word == "can" {
            push_word(&mut out, "cannot");
            after_first = false;
            emitted_first = true;
            if std::mem::take(&mut usually_after_aux) {
                push_word(&mut out, "usually");
            }
            continue;
        }
        push_word(&mut out, &word);
        if !emitted_first {
            emitted_first = true;
            if std::mem::take(&mut after_first) {
                push_word(&mut out, "not");
                if std::mem::take(&mut extra_not) {
                    push_word(&mut out, "not");
                }
            }
            if std::mem::take(&mut usually_after_aux) {
                push_word(&mut out, "usually");
            }
        }
    }
    if usually_after_aux {
        push_word(&mut out, "usually");
    }
    if usually_pending {
        push_word(&mut out, "usually");
    }

    if imperative {
        let aside_spec = PersonSpec {
            person: Some(SemPerson::Second),
            number: subj_ref.and_then(|s| s.number),
            gender: None,
            clusivity: None,
        };
        push_aside(&mut out, &aside_spec);
    }

    if is_reflexive {
        if let Some(ref spec) = subject {
            if named {
                push_person(&mut out, spec, PronCase::Reflexive, acc);
            } else {
                push_word(&mut out, "oneself");
            }
        } else {
            push_word(&mut out, "oneself");
        }
    } else if is_reciprocal {
        push_word(&mut out, "each other");
    }

    if !val_causative {
        if let Some(ps) = obj_spec {
            push_person(&mut out, ps, PronCase::Object, acc);
        } else if let Some(nt) = obj_node_text {
            push_word(&mut out, nt);
        }
    }

    push_word(&mut out, &tail);
    if question {
        out.push('?');
    }

    append_post_notes(
        &mut out,
        val_applicative,
        recip_spec.as_ref(),
        recip_node_text.as_deref(),
        &by_agent,
        focus_note,
        tense_note,
        &aspect_notes,
        acc,
    );
    if let Some(note) = modal_suffix {
        push_word(&mut out, note);
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn append_bare_predicate(
    out: &mut String,
    gloss: &str,
    is_be: bool,
    rest: &str,
    is_passive: bool,
    is_causative: bool,
    caus_obj: (Option<&PersonSpec>, Option<&str>),
    obj_spec: Option<&PersonSpec>,
    obj_node_text: Option<&str>,
    is_reflexive: bool,
    is_reciprocal: bool,
    subject: Option<&PersonSpec>,
    prepositional: bool,
    exceptions: &Exceptions,
    acc: &mut Acc,
) {
    if is_passive {
        push_word(out, "be");
        push_word(
            out,
            &inflect(gloss, Form::PastParticiple, HeadKind::Verb, exceptions),
        );
    } else if is_causative {
        if caus_obj.0.is_some() || caus_obj.1.is_some() {
            push_word(out, "make");
            if let Some(ps) = caus_obj.0 {
                push_person(out, ps, PronCase::Object, acc);
            } else if let Some(nt) = caus_obj.1 {
                push_word(out, nt);
            }
            push_word(out, gloss);
        } else {
            push_word(out, "cause to");
            push_word(out, gloss);
        }
    } else if is_be {
        push_word(out, "be");
        push_word(out, rest);
    } else {
        let mut verb = gloss.to_string();
        let mut tail = String::new();
        let has_obj = is_reflexive || obj_spec.is_some() || obj_node_text.is_some();
        let after_head = &gloss[word_forms::head(gloss, HeadKind::Verb).1..];
        if has_obj && !prepositional && verb.ends_with(after_head) {
            verb.truncate(verb.len() - after_head.len());
            tail.push_str(after_head.trim_start());
        }
        push_word(out, &verb);
        if is_reflexive {
            if let Some(s) = subject {
                push_person(out, s, PronCase::Reflexive, acc);
            } else {
                push_word(out, "oneself");
            }
        } else if is_reciprocal {
            push_word(out, "each other");
        }
        if let Some(ps) = obj_spec {
            push_person(out, ps, PronCase::Object, acc);
        } else if let Some(nt) = obj_node_text {
            push_word(out, nt);
        }
        push_word(out, &tail);
    }
}

#[allow(clippy::too_many_arguments)]
fn append_post_notes(
    out: &mut String,
    val_applicative: bool,
    recip_spec: Option<&PersonSpec>,
    recip_node_text: Option<&str>,
    by_agent: &Option<(Option<PersonSpec>, Option<String>)>,
    focus_note: Option<&'static str>,
    tense_note: Option<&'static str>,
    aspect_notes: &[&'static str],
    acc: &mut Acc,
) {
    if val_applicative {
        if let Some(rs) = recip_spec {
            push_word(out, "for");
            push_person(out, rs, PronCase::Object, acc);
        } else if let Some(nt) = recip_node_text {
            push_word(out, "for");
            push_word(out, nt);
        } else {
            acc.annotate(None, "appl.");
            push_word(out, "for (appl.)");
        }
    }
    if let Some((agent_spec, agent_node)) = by_agent {
        push_word(out, "by");
        if let Some(spec) = agent_spec {
            push_person(out, spec, PronCase::Object, acc);
        } else if let Some(nt) = agent_node {
            push_word(out, nt);
        }
    }
    if let Some(note) = focus_note {
        push_word(out, note);
    }
    if let Some(note) = tense_note {
        push_word(out, note);
    }
    for note in aspect_notes {
        push_word(out, note);
    }
}
