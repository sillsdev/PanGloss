//! Helper routines for the three-tier English realizer.

use pg_grammar_model::sem_op::{SemCase, SemClusivity, SemGender, SemNumber, SemPerson, SemTense};

use crate::gloss::clean;
use crate::meaning_node::{
    AnnotationNote, ConcordNote, GlossLookup, LexHead, MeaningNode, ModalOp, NomHead, PersonSpec,
    PosCat, RealizationTier, RealizeResult, UnconsumedOp,
};
use crate::word_forms::{inflect, lookup_keys, Exceptions, Form, HeadKind};

/// Accumulator for tier classification and provenance notes during realization.
#[derive(Debug, Clone)]
pub(crate) struct Acc {
    pub tier: RealizationTier,
    pub concord_absorbed: Vec<ConcordNote>,
    pub annotations: Vec<AnnotationNote>,
    pub unconsumed: Vec<UnconsumedOp>,
}

impl Acc {
    pub fn new() -> Self {
        Self {
            tier: RealizationTier::Tier1Direct,
            concord_absorbed: Vec::new(),
            annotations: Vec::new(),
            unconsumed: Vec::new(),
        }
    }

    pub fn concord(&mut self, piece: Option<usize>, reason: impl Into<String>) {
        self.tier = self.tier.max(RealizationTier::Tier2Transparent);
        self.concord_absorbed.push(ConcordNote {
            piece,
            reason: reason.into(),
        });
    }

    pub fn annotate(&mut self, piece: Option<usize>, label: impl Into<String>) {
        self.tier = self.tier.max(RealizationTier::Tier2Annotated);
        self.annotations.push(AnnotationNote {
            piece,
            label: label.into(),
        });
    }

    pub fn fallback(&mut self, piece: Option<usize>, reason: impl Into<String>) {
        self.tier = RealizationTier::Tier3Fallback;
        self.unconsumed.push(UnconsumedOp {
            piece,
            reason: reason.into(),
            deriv_depth_exceeded: None,
        });
    }

    pub fn absorb(&mut self, other: RealizeResult) -> String {
        self.tier = self.tier.max(other.tier);
        self.concord_absorbed.extend(other.concord_absorbed);
        self.annotations.extend(other.annotations);
        self.unconsumed.extend(other.unconsumed);
        other.text
    }

    pub fn finish(self, text: String) -> RealizeResult {
        RealizeResult {
            text,
            tier: self.tier,
            concord_absorbed: self.concord_absorbed,
            annotations: self.annotations,
            unconsumed: self.unconsumed,
        }
    }
}

/// Grammatical case for English personal pronouns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PronCase {
    Subject = 0,
    Object = 1,
    Possessor = 2,
    Reflexive = 3,
}

/// True when `number` denotes more than one referent.
pub(crate) fn is_plural_num(number: Option<SemNumber>) -> bool {
    matches!(
        number,
        Some(SemNumber::Plural | SemNumber::Dual | SemNumber::Trial | SemNumber::Paucal)
    )
}

/// Selects the English pronoun form matching `spec` and `case`.
pub(crate) fn pronoun(spec: &PersonSpec, case: PronCase) -> &'static str {
    let plural = is_plural_num(spec.number);
    let words: [&str; 4] = match (spec.person, plural) {
        (Some(SemPerson::First), false) => ["I", "me", "my", "myself"],
        (Some(SemPerson::First), true) => ["we", "us", "our", "ourselves"],
        (Some(SemPerson::Second), false) => ["you", "you", "your", "yourself"],
        (Some(SemPerson::Second), true) => ["you", "you", "your", "yourselves"],
        (Some(SemPerson::Impersonal), _) => ["one", "one", "one's", "oneself"],
        (_, true) => ["they", "them", "their", "themselves"],
        _ => match spec.gender {
            Some(SemGender::Masculine) => ["he", "him", "his", "himself"],
            Some(SemGender::Feminine) => ["she", "her", "her", "herself"],
            Some(SemGender::Neuter | SemGender::Inanimate) => ["it", "it", "its", "itself"],
            _ => ["he/she", "him/her", "his/her", "himself/herself"],
        },
    };
    words[case as usize]
}

/// Appends `word` to `out` separated by a single space when both are non-empty.
pub(crate) fn push_word(out: &mut String, word: &str) {
    if !out.is_empty() && !word.is_empty() {
        out.push(' ');
    }
    out.push_str(word);
}

/// Appends parenthetical person/number/clusivity details left unsaid by the English pronoun.
pub(crate) fn push_aside(out: &mut String, spec: &PersonSpec) {
    out.push_str(match spec.number {
        Some(SemNumber::Dual) => " (two)",
        Some(SemNumber::Trial) => " (three)",
        Some(SemNumber::Paucal) => " (few)",
        Some(SemNumber::Plural) if spec.person == Some(SemPerson::Second) => " (pl)",
        _ => "",
    });
    if spec.person == Some(SemPerson::First) && is_plural_num(spec.number) {
        out.push_str(match spec.clusivity {
            Some(SemClusivity::Inclusive) => " (incl.)",
            Some(SemClusivity::Exclusive) => " (excl.)",
            None => "",
        });
    }
}

/// Appends a pronoun and its parenthetical qualifiers, recording any unsupported sub-features.
pub(crate) fn push_person(out: &mut String, spec: &PersonSpec, case: PronCase, acc: &mut Acc) {
    if matches!(
        spec.person,
        Some(SemPerson::ThirdProx | SemPerson::ThirdObv)
    ) {
        acc.fallback(
            None,
            "obviation person distinction not supported in English",
        );
    }
    if matches!(spec.number, Some(SemNumber::Trial | SemNumber::Paucal)) {
        acc.fallback(None, "trial/paucal number not supported in English");
    }
    if spec.gender.is_some()
        && !(spec.person == Some(SemPerson::Third) && !is_plural_num(spec.number))
    {
        acc.concord(None, "gender unmarked on this pronoun in English");
    }
    if spec.clusivity.is_some()
        && !(spec.person == Some(SemPerson::First) && is_plural_num(spec.number))
    {
        acc.fallback(None, "clusivity requires first-person non-singular");
    }
    push_word(out, pronoun(spec, case));
    push_aside(out, spec);
}

/// Merges loose number/clusivity features onto a `PersonSpec` when its own fields are empty.
pub(crate) fn merge_loose_person(
    spec: &mut PersonSpec,
    loose_number: Option<SemNumber>,
    loose_clusivity: Option<SemClusivity>,
) {
    if spec.number.is_none() {
        spec.number = loose_number;
    }
    if spec.clusivity.is_none()
        && spec.person == Some(SemPerson::First)
        && is_plural_num(spec.number)
    {
        spec.clusivity = loose_clusivity;
    }
}

/// True when `spec` takes third-person singular agreement in the English present.
pub(crate) fn is_third_sg(spec: Option<&PersonSpec>) -> bool {
    matches!(
        spec,
        Some(s)
            if matches!(s.person, Some(SemPerson::Third | SemPerson::Impersonal))
                && !is_plural_num(s.number)
    )
}

/// Inflects English `be` for `form` and subject agreement.
pub(crate) fn be_form(form: Option<Form>, spec: Option<&PersonSpec>) -> &'static str {
    let plural =
        spec.is_some_and(|s| is_plural_num(s.number) || s.person == Some(SemPerson::Second));
    let no_person = spec.is_none_or(|s| s.person.is_none());
    let is_first = spec.is_some_and(|s| s.person == Some(SemPerson::First));
    match form {
        Some(Form::Past) if plural => "were",
        Some(Form::Past) => "was",
        Some(Form::PastParticiple) => "been",
        Some(Form::PresentParticiple) => "being",
        Some(_) => "is",
        None if plural || no_person => "are",
        None if is_first => "am",
        None => "is",
    }
}

/// Selects `"a"` or `"an"` using compact vowel, silent-h, and consonant-u rules.
pub(crate) fn indefinite_article(phrase: &str) -> &'static str {
    let first: String = phrase
        .trim_start()
        .chars()
        .take_while(|c| c.is_ascii_alphabetic())
        .map(|c| c.to_ascii_lowercase())
        .collect();
    if first.is_empty() {
        return "a";
    }
    const SILENT_H: &[&str] = &[
        "hour",
        "hours",
        "hourly",
        "honest",
        "honestly",
        "honesty",
        "honor",
        "honour",
        "honorable",
        "honourable",
        "honorary",
        "heir",
        "heiress",
        "heirloom",
    ];
    if SILENT_H.contains(&first.as_str()) {
        return "an";
    }
    const CONSONANT_START: &[&str] = &[
        "one",
        "once",
        "use",
        "user",
        "used",
        "useful",
        "useless",
        "usual",
        "usually",
        "usurp",
        "utensil",
        "utility",
        "utilize",
        "utopia",
        "uranium",
        "ukulele",
        "urea",
        "unanimous",
        "unilateral",
        "uniform",
        "unify",
        "union",
        "unique",
        "unit",
        "unite",
        "united",
        "unity",
        "universal",
        "universe",
        "university",
        "unicorn",
        "unicycle",
    ];
    if first.starts_with("eu") || CONSONANT_START.contains(&first.as_str()) {
        return "a";
    }
    if matches!(first.as_bytes()[0], b'a' | b'e' | b'i' | b'o' | b'u') {
        "an"
    } else {
        "a"
    }
}

/// Checks whether a noun gloss is already plural so no extra `-s` is attached.
pub(crate) fn already_plural(gloss: &str, exceptions: &Exceptions) -> bool {
    let keys = lookup_keys(gloss, HeadKind::Noun);
    if keys
        .iter()
        .any(|key| exceptions.get(key, Form::Plural).is_some())
    {
        return false;
    }
    let head = keys.last().map_or(gloss, String::as_str);
    matches!(head, "people" | "men" | "women" | "children")
        || head.ends_with('s')
            && !["ss", "us", "is"].iter().any(|end| head.ends_with(end))
            && !matches!(head, "gas" | "lens" | "atlas" | "canvas")
}

/// Pluralizes a noun gloss unless it is already plural.
pub(crate) fn pluralize_noun(gloss: &str, exceptions: &Exceptions) -> String {
    if already_plural(gloss, exceptions) {
        gloss.to_string()
    } else {
        inflect(gloss, Form::Plural, HeadKind::Noun, exceptions)
    }
}

/// Appends English possessive `'s` or `'` depending on trailing `s`.
pub(crate) fn append_possessive_mark(out: &mut String) {
    out.push_str(if out.ends_with('s') { "'" } else { "'s" });
}

/// Prepositions that keep a verb's object after the preposition (e.g. "look at me").
const PREPOSITIONS: &[&str] = &[
    "about", "after", "against", "around", "at", "by", "for", "from", "in", "into", "like", "of",
    "on", "onto", "over", "to", "toward", "towards", "upon", "with", "without",
];

/// True when a multi-word verb gloss ends with a preposition.
pub(crate) fn is_prepositional_verb(gloss: &str) -> bool {
    gloss
        .rsplit_once(' ')
        .is_some_and(|(_, last)| PREPOSITIONS.iter().any(|p| last.eq_ignore_ascii_case(p)))
}

/// Splits a leading `"not "` from a verb gloss, matching `english.rs`.
pub(crate) fn split_gloss_neg(gloss: &str) -> (bool, &str) {
    match gloss.split_once(' ') {
        Some((first, rest)) if first.eq_ignore_ascii_case("not") && !rest.is_empty() => {
            (true, rest)
        }
        _ => (false, gloss),
    }
}

/// Looks up and cleans a gloss for a lexical head, recording Tier 3 fallback when missing.
pub(crate) fn lookup_clean_gloss(
    head: &LexHead,
    lookup: &impl GlossLookup,
    acc: &mut Acc,
) -> String {
    if let Some(raw) = lookup.gloss_of(head) {
        let cleaned = clean(&raw);
        if !cleaned.is_empty() {
            return cleaned;
        }
    }
    acc.fallback(None, "missing gloss");
    head.root_key
        .clone()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| head.entry.clone())
}

/// Infers the syntactic category of a `MeaningNode` for delegation to `derive_realize`.
pub(crate) fn infer_pos_cat(node: &MeaningNode) -> PosCat {
    match node {
        MeaningNode::Wrap { inner, .. } => infer_pos_cat(inner),
        MeaningNode::Clause(_) => PosCat::Verb,
        MeaningNode::Nominal(n) => match n.head.as_ref() {
            NomHead::Lex { head } if head.is_proper_name => PosCat::ProperNoun,
            _ => PosCat::Noun,
        },
        MeaningNode::Modifier(m) => {
            if m.adverbial {
                PosCat::Adverb
            } else {
                PosCat::Adjective
            }
        }
    }
}

/// Coarse temporal bucket used to pick English auxiliaries and modal forms.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TenseBucket {
    Present,
    Past,
    Future,
}

/// Classifies a `SemTense` into present/past/future plus optional Tier 2 annotation.
pub(crate) fn classify_tense(
    tense: Option<SemTense>,
    acc: &mut Acc,
) -> (TenseBucket, bool, Option<&'static str>) {
    // Returns (bucket, implies_perfect, annotation_suffix).
    match tense {
        None | Some(SemTense::Present) => (TenseBucket::Present, false, None),
        Some(SemTense::NonPast | SemTense::RelativePresent) => {
            acc.concord(None, "non-past/relative-present rendered as present");
            (TenseBucket::Present, false, None)
        }
        Some(SemTense::Past | SemTense::Preterite) => (TenseBucket::Past, false, None),
        Some(SemTense::NonFuture | SemTense::RelativePast) => {
            acc.concord(None, "non-future/relative-past rendered as past");
            (TenseBucket::Past, false, None)
        }
        Some(SemTense::RemotePast) => {
            acc.annotate(None, "remote past");
            (TenseBucket::Past, false, Some("(remote past)"))
        }
        Some(SemTense::RecentPast) => {
            acc.annotate(None, "recent past");
            (TenseBucket::Past, false, Some("(recent)"))
        }
        Some(SemTense::HodiernalPast) => {
            acc.annotate(None, "hodiernal past");
            (TenseBucket::Past, false, Some("(today)"))
        }
        Some(SemTense::ImmediatePast) => {
            acc.annotate(None, "immediate past");
            (TenseBucket::Past, false, Some("(just now)"))
        }
        Some(SemTense::Future) => (TenseBucket::Future, false, None),
        Some(SemTense::RelativeFuture) => {
            acc.concord(None, "relative future rendered as future");
            (TenseBucket::Future, false, None)
        }
        Some(SemTense::NearFuture) => {
            acc.annotate(None, "near future");
            (TenseBucket::Future, false, Some("(soon)"))
        }
        Some(SemTense::RemoteFuture) => {
            acc.annotate(None, "remote future");
            (TenseBucket::Future, false, Some("(remote future)"))
        }
        Some(SemTense::FuturePerfect) => (TenseBucket::Future, true, None),
        Some(SemTense::PastPerfect) => (TenseBucket::Past, true, None),
    }
}

/// Applies one nominal `SemCase` to `phrase`, keeping stacked cases in inner-to-outer order.
pub(crate) fn apply_case(phrase: &mut String, case: SemCase, acc: &mut Acc) {
    let prep = match case {
        SemCase::Nominative
        | SemCase::Accusative
        | SemCase::Ergative
        | SemCase::Absolutive
        | SemCase::Vocative => {
            acc.concord(None, "case unmarked in English");
            return;
        }
        SemCase::Possessive => {
            append_possessive_mark(phrase);
            return;
        }
        SemCase::Oblique => {
            acc.annotate(None, "obl.");
            push_word(phrase, "(obl.)");
            return;
        }
        SemCase::Locative | SemCase::Inessive => "in",
        SemCase::Illative | SemCase::Translative => "into",
        SemCase::Dative | SemCase::Allative => "to",
        SemCase::Instrumental | SemCase::Comitative => "with",
        SemCase::Ablative | SemCase::Elative => "from",
        SemCase::Genitive | SemCase::Partitive | SemCase::Attributive => "of",
        SemCase::Benefactive => "for",
        SemCase::Essive => "as",
        SemCase::Equative => "like",
        SemCase::Abessive => "without",
    };
    if phrase.is_empty() {
        *phrase = prep.to_string();
    } else {
        *phrase = format!("{prep} {phrase}");
    }
}

/// Checks whether a `MeaningNode` is a `Nominal` with a non-singular number (for copula agreement).
pub(crate) fn inner_nominal_is_plural(node: &MeaningNode) -> bool {
    match node {
        MeaningNode::Nominal(n) => is_plural_num(n.number),
        MeaningNode::Wrap { inner, .. } => inner_nominal_is_plural(inner),
        _ => false,
    }
}

/// Strips a leading `"to "` from an infinitive clause string when composing `"in order to <v>"`.
pub(crate) fn strip_leading_to(text: &str) -> &str {
    text.strip_prefix("to ").unwrap_or(text)
}

/// Builds `"verb-ing"` from a base gloss for converbs and gerunds.
pub(crate) fn gerund_of_gloss(gloss: &str, exceptions: &Exceptions) -> String {
    let (neg, rest) = split_gloss_neg(gloss);
    let ing = if rest
        .split_once(' ')
        .unwrap_or((rest, ""))
        .0
        .eq_ignore_ascii_case("be")
    {
        let tail = rest.split_once(' ').map_or("", |(_, r)| r);
        if tail.is_empty() {
            "being".to_string()
        } else {
            format!("being {tail}")
        }
    } else {
        inflect(rest, Form::PresentParticiple, HeadKind::Verb, exceptions)
    };
    if neg {
        format!("not {ing}")
    } else {
        ing
    }
}

/// Outer modal wrapper passed down into clause realization for natural English word order.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ModalCtx {
    pub op: ModalOp,
    pub negated: bool,
    pub piece: Option<usize>,
}

/// Modal helper phrase breakdown for unified clause assembly.
pub(crate) struct ModalPhrase {
    pub first_aux: String,
    pub rest_words: Vec<String>,
    pub neg: bool,
    pub fuse_cannot: bool,
    pub suffix_note: Option<&'static str>,
    pub prefix_adv: Option<&'static str>,
}

impl ModalPhrase {
    fn new(first: &str, rest: &[&str], neg: bool) -> Self {
        Self {
            first_aux: first.to_string(),
            rest_words: rest.iter().map(|s| (*s).to_string()).collect(),
            neg,
            fuse_cannot: false,
            suffix_note: None,
            prefix_adv: None,
        }
    }
}

/// Fallback label when a modal wraps a non-clause node without a copula.
pub(crate) fn modal_fallback_label(op: ModalOp, negated: bool) -> &'static str {
    match (op, negated) {
        (ModalOp::Ability, false) => "can",
        (ModalOp::Ability, true) => "cannot",
        (ModalOp::Potential | ModalOp::Possibility, false) => "may",
        (ModalOp::Potential | ModalOp::Possibility, true) => "may not",
        (ModalOp::Obligation, false) => "must",
        (ModalOp::Obligation, true) => "must not",
        (ModalOp::Necessity, false) => "need to",
        (ModalOp::Necessity, true) => "do not need to",
        (ModalOp::Permission, false) => "may",
        (ModalOp::Permission, true) => "may not",
        (ModalOp::Prohibitive, _) => "must not",
        (ModalOp::Volitive, false) => "want to",
        (ModalOp::Volitive, true) => "do not want to",
        (ModalOp::Dubitative, false) => "might",
        (ModalOp::Dubitative, true) => "might not",
        (ModalOp::Speculative, false) => "probably",
        (ModalOp::Speculative, true) => "probably not",
    }
}

/// Builds the auxiliary/rest breakdown for a modal wrapping a clause.
pub(crate) fn build_modal_phrase(
    ctx: ModalCtx,
    bucket: TenseBucket,
    subject: Option<&PersonSpec>,
    imperative: bool,
    question: bool,
    acc: &mut Acc,
) -> ModalPhrase {
    let third = is_third_sg(subject);
    let subj_plural =
        subject.is_some_and(|s| is_plural_num(s.number) || s.person == Some(SemPerson::Second));
    let use_do = ctx.negated || question;
    let do_pres = if third { "does" } else { "do" };

    match ctx.op {
        ModalOp::Ability => match bucket {
            TenseBucket::Present => {
                let mut m = ModalPhrase::new("can", &[], ctx.negated);
                m.fuse_cannot = ctx.negated;
                m
            }
            TenseBucket::Past => ModalPhrase::new("could", &[], ctx.negated),
            TenseBucket::Future => ModalPhrase::new("will", &["be", "able", "to"], ctx.negated),
        },
        ModalOp::Potential | ModalOp::Possibility => match bucket {
            TenseBucket::Past => ModalPhrase::new("might", &[], ctx.negated),
            TenseBucket::Present | TenseBucket::Future => ModalPhrase::new("may", &[], ctx.negated),
        },
        ModalOp::Obligation => match bucket {
            TenseBucket::Present => ModalPhrase::new("must", &[], ctx.negated),
            TenseBucket::Past if use_do => ModalPhrase::new("did", &["have", "to"], ctx.negated),
            TenseBucket::Past => ModalPhrase::new("had", &["to"], false),
            TenseBucket::Future => ModalPhrase::new("will", &["have", "to"], ctx.negated),
        },
        ModalOp::Necessity => match bucket {
            TenseBucket::Present if use_do => {
                ModalPhrase::new(do_pres, &["need", "to"], ctx.negated)
            }
            TenseBucket::Present => {
                ModalPhrase::new(if third { "needs" } else { "need" }, &["to"], false)
            }
            TenseBucket::Past if use_do => ModalPhrase::new("did", &["need", "to"], ctx.negated),
            TenseBucket::Past => ModalPhrase::new("needed", &["to"], false),
            TenseBucket::Future => ModalPhrase::new("will", &["need", "to"], ctx.negated),
        },
        ModalOp::Permission => match bucket {
            TenseBucket::Present => ModalPhrase::new("may", &[], ctx.negated),
            TenseBucket::Past => ModalPhrase::new(
                if subj_plural { "were" } else { "was" },
                &["allowed", "to"],
                ctx.negated,
            ),
            TenseBucket::Future => ModalPhrase::new("will", &["be", "allowed", "to"], ctx.negated),
        },
        ModalOp::Prohibitive => ModalPhrase::new(if imperative { "do" } else { "must" }, &[], true),
        ModalOp::Volitive => match bucket {
            TenseBucket::Present if use_do => {
                ModalPhrase::new(do_pres, &["want", "to"], ctx.negated)
            }
            TenseBucket::Present => {
                ModalPhrase::new(if third { "wants" } else { "want" }, &["to"], false)
            }
            TenseBucket::Past if use_do => ModalPhrase::new("did", &["want", "to"], ctx.negated),
            TenseBucket::Past => ModalPhrase::new("wanted", &["to"], false),
            TenseBucket::Future => ModalPhrase::new("will", &["want", "to"], ctx.negated),
        },
        ModalOp::Dubitative => {
            acc.annotate(ctx.piece, "doubt");
            let mut m = ModalPhrase::new("might", &[], ctx.negated);
            m.suffix_note = Some("(doubt)");
            m
        }
        ModalOp::Speculative => {
            acc.annotate(ctx.piece, "probably");
            let mut m = ModalPhrase::new("", &[], ctx.negated);
            m.prefix_adv = Some("probably");
            m
        }
    }
}
