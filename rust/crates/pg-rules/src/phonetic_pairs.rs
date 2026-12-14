//! Phonetic confusion pairs derived from a compiled grammar: letter changes the grammar itself states, as the input to a sound-alike spelling-correction candidate generator (PanGloss #1186, epic #1168).
//!
//! [`derive_phonetic_pairs`] is a pure function of the [`Grammar`]; it keeps nothing between calls. The unit is a grapheme code (a [`CharDef`] representation), so a multigraph is one unit. Codes are in the form the table segments words against: NFD, then case-folded (lowercased, NFD again), so a phoneme's case variants are one letter and no pair joins them. Boundary definitions and codes with no letter in them (the trigger phonemes of a diacritic scheme) never enter a pair.
//!
//! Rules are read once per stratum that lists them, against that stratum's character table; a pair records the table it came from. Segment ids in the model carry no table of their own, so an id outside the stratum's table is reported as skipped, never indexed. A pair stated by several rules or strata is kept once, under the first rule that states it. A natural class counts only when it lists exactly one phoneme; a class of several members is skipped, with its size.
//!
//! Featured grammars (a non-empty phonological feature system): a rule's segment or one-member class on either side may be a feature change, not a letter, so a subrule counts only when [`pattern_has_single_spellings`] holds for both its input and its output; otherwise it is skipped as [`SkipReason::FeatureChange`]. Featureless grammars read a segment as that letter. Multigraphs are read from the tables the strata reference (as `Grammar::orthographic_characters` does), over authored phonemes only; a compiler-supplied provisional letter pairs with nothing. Pairs from different strata's tables share one flat list; each carries its table index.
//!
//! Not read, because none changes which letters alternate: rule mode (iterative or simultaneous), direction, subrule gating (required part of speech, MPR features) and the environments beyond their first or last node, which only tell a collapse from a deletion. Rules the grammar never compiled (`Grammar::skipped_prules`) are not in [`PhoneticPairs::skipped`], which lists compiled rules only. A deletion beside the same phoneme (`a -> 0 / a _`) is a geminate, not a `ruleDeletion`. A class of one member is read as that phoneme.
//!
//! Sources, in rank order ([`PairSource`]):
//!
//! 1. `rule`: a rewrite subrule whose input is one phoneme and whose output is one other phoneme. Both directions.
//! 2. `geminate`: a rewrite subrule that collapses or creates a doubled phoneme. Doubled against single, both directions.
//! 3. `ruleDeletion`: a rewrite subrule that deletes one phoneme. Deletion only.
//! 4. `multigraph`: a multigraph code of one phoneme against a code of another phoneme that is a prefix or suffix of it. Both directions.
//!
//! Left out: alternative codes of one phoneme (the parser already accepts them), natural classes, sibling multigraphs, insertion of a deleted letter, and anything that needs sound data the grammars do not carry. A subrule that yields no pair is listed in [`PhoneticPairs::skipped`] with a reason, even when a sibling subrule of the same rule yields one; nothing is dropped silently.

use std::collections::BTreeMap;

use hashbrown::HashSet;
use unicode_segmentation::UnicodeSegmentation;

use pg_grammar_model::chardef::{CharDef, CharDefId, CharDefKind, CharDefTable};
use pg_grammar_model::model::{
    Grammar, NaturalClassKind, Pattern, PatternNode, PhonRuleDef, RewriteRuleDef,
    RewriteSubruleDef, TableId,
};
use pg_grammar_model::nfd::nfd;

use crate::rewrite::mut_shape::pattern_has_single_spellings;

/// Where a pair came from; the derivation order is the rank order (`Rule` first).
#[derive(Copy, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub enum PairSource {
    Rule,
    Geminate,
    RuleDeletion,
    Multigraph,
}

impl PairSource {
    /// Every source, in rank order.
    pub const ALL: [PairSource; 4] = [
        PairSource::Rule,
        PairSource::Geminate,
        PairSource::RuleDeletion,
        PairSource::Multigraph,
    ];

    /// The wire name used in diagnostics and, later, the facts export.
    pub fn as_str(self) -> &'static str {
        match self {
            PairSource::Rule => "rule",
            PairSource::Geminate => "geminate",
            PairSource::RuleDeletion => "ruleDeletion",
            PairSource::Multigraph => "multigraph",
        }
    }
}

/// One sound-alike change between grapheme codes, as the generator applies it.
///
/// `from` and `to` are case-folded codes (a doubled letter is the code twice). `to` is empty for a deletion. A `bidirectional` pair is also applied as `to` to `from`; a deletion is not.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct PhoneticPair {
    pub source: PairSource,
    pub from: String,
    pub to: String,
    pub bidirectional: bool,
    /// The rule that states the pair; `None` for a multigraph pair.
    pub rule: Option<String>,
    /// Index into `Grammar::char_tables` of the table the codes are segmented against.
    pub table: usize,
}

/// Why a rule produced no pair.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum SkipReason {
    /// A metathesis rule swaps two segments; it names no single-letter change.
    Metathesis,
    /// The rule is on no stratum, so its character table is unknown.
    NoStratum,
    /// A pattern node that is not a plain segment or a segment-list class: a feature class, a quantifier, a literal shape or an anchor in the changed part.
    UnlistableNode { side: &'static str },
    /// The changed part names a class of several phonemes; which member becomes which is not stated.
    ClassOfMany { side: &'static str, members: usize },
    /// The change inserts a phoneme with no doubling, or otherwise has a shape no pair source covers.
    UnsupportedShape { input: usize, output: usize },
    /// The change involves a boundary marker.
    Boundary,
    /// The two phonemes' codes fold to the same letter (separate upper and lower case phonemes).
    CaseOnly,
    /// The phoneme's codes are all modifier letters (a trigger phoneme, or a glottal mark written as one).
    ModifierLetterOnly,
    /// The phoneme's codes hold no letter or combining mark (digits, punctuation, symbols).
    NoLetterCode,
    /// On a featured grammar, the input or output may spell more than one letter, or a feature change spells none.
    FeatureChange,
    /// A segment or class member id lies outside the stratum's character table.
    IdOutsideTable,
}

impl SkipReason {
    /// A stable code for structured output.
    pub fn code(&self) -> &'static str {
        match self {
            SkipReason::Metathesis => "metathesis",
            SkipReason::NoStratum => "noStratum",
            SkipReason::UnlistableNode { .. } => "unlistableNode",
            SkipReason::ClassOfMany { .. } => "classOfMany",
            SkipReason::UnsupportedShape { .. } => "unsupportedShape",
            SkipReason::Boundary => "boundary",
            SkipReason::CaseOnly => "caseOnly",
            SkipReason::ModifierLetterOnly => "modifierLetterOnly",
            SkipReason::NoLetterCode => "noLetterCode",
            SkipReason::FeatureChange => "featureChange",
            SkipReason::IdOutsideTable => "idOutsideTable",
        }
    }
}

impl SkipReason {
    /// Every code [`SkipReason::code`] returns, for a contract that lists them.
    pub const CODES: [&'static str; 11] = [
        "metathesis",
        "noStratum",
        "unlistableNode",
        "classOfMany",
        "unsupportedShape",
        "boundary",
        "caseOnly",
        "modifierLetterOnly",
        "noLetterCode",
        "featureChange",
        "idOutsideTable",
    ];

    /// What the code leaves out, as short text (`side input, 3 members`), or `None` when the code says it all.
    pub fn detail(&self) -> Option<String> {
        match self {
            SkipReason::UnlistableNode { side } => Some(format!("side {side}")),
            SkipReason::ClassOfMany { side, members } => {
                Some(format!("side {side}, {members} members"))
            }
            SkipReason::UnsupportedShape { input, output } => {
                Some(format!("{input} input, {output} output"))
            }
            _ => None,
        }
    }
}

/// A rewrite subrule, or a whole rule, that yielded no pair, with the reason.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct SkippedRule {
    /// The authored rule name, else its id.
    pub rule: String,
    /// The subrule's index in the rule; `None` when the whole rule is skipped.
    pub subrule: Option<usize>,
    pub reason: SkipReason,
}

/// The pairs derived from one grammar, in a fixed order, and the rules that gave none.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct PhoneticPairs {
    /// Ordered by source rank, then by first appearance in the grammar.
    pub pairs: Vec<PhoneticPair>,
    pub skipped: Vec<SkippedRule>,
}

impl PhoneticPairs {
    /// The number of pairs from `source`.
    pub fn count(&self, source: PairSource) -> usize {
        self.pairs.iter().filter(|p| p.source == source).count()
    }

    pub fn is_empty(&self) -> bool {
        self.pairs.is_empty()
    }
}

/// What a pattern node names, for a rule's changed part.
enum Named {
    /// Letters of the listed phonemes (every member, case-folded codes, grouped by phoneme).
    Phonemes(Vec<CharDefId>),
    Boundary,
    OutsideTable,
    Unlistable,
}

/// The change one subrule states, reduced to phonemes.
enum Change {
    Substitute(CharDefId, CharDefId),
    Delete(CharDefId),
    Collapse(CharDefId),
    Double(CharDefId),
}

/// Derives the phonetic pairs of `grammar`; the same grammar always gives the same list.
pub fn derive_phonetic_pairs(grammar: &Grammar) -> PhoneticPairs {
    let mut out = Builder::default();
    for (index, rule) in grammar.prules.iter().enumerate() {
        match rule {
            PhonRuleDef::Metathesis(r) => out.skip(SkippedRule {
                rule: r.name.clone().unwrap_or_else(|| r.xml_id.clone()),
                subrule: None,
                reason: SkipReason::Metathesis,
            }),
            PhonRuleDef::Rewrite(r) => {
                let mut on_a_stratum = false;
                for stratum in grammar
                    .strata
                    .iter()
                    .filter(|s| s.prules.iter().any(|id| id.0 as usize == index))
                {
                    on_a_stratum = true;
                    rule_pairs(grammar, stratum.table, r, &mut out);
                }
                if !on_a_stratum {
                    out.skip(SkippedRule {
                        rule: rule_label(r),
                        subrule: None,
                        reason: SkipReason::NoStratum,
                    });
                }
            }
        }
    }
    let mut used: Vec<usize> = grammar.strata.iter().map(|s| s.table.0 as usize).collect();
    used.sort_unstable();
    used.dedup();
    for index in used {
        multigraph_pairs(index, &grammar.char_tables[index], &mut out);
    }
    out.finish()
}

fn rule_label(r: &RewriteRuleDef) -> String {
    r.name.clone().unwrap_or_else(|| r.xml_id.clone())
}

#[derive(Default)]
struct Builder {
    by_source: BTreeMap<PairSource, Vec<PhoneticPair>>,
    seen: HashSet<(usize, PairSource, String, String)>,
    skipped: Vec<SkippedRule>,
}

impl Builder {
    fn add(&mut self, pair: PhoneticPair) {
        if pair.from == pair.to {
            return;
        }
        let key = if pair.bidirectional && pair.to < pair.from {
            (pair.table, pair.source, pair.to.clone(), pair.from.clone())
        } else {
            (pair.table, pair.source, pair.from.clone(), pair.to.clone())
        };
        if self.seen.insert(key) {
            self.by_source.entry(pair.source).or_default().push(pair);
        }
    }

    /// Records a skip once, however many strata read the rule.
    fn skip(&mut self, skipped: SkippedRule) {
        if !self.skipped.contains(&skipped) {
            self.skipped.push(skipped);
        }
    }

    fn finish(self) -> PhoneticPairs {
        PhoneticPairs {
            pairs: self.by_source.into_values().flatten().collect(),
            skipped: self.skipped,
        }
    }
}

/// A spacing modifier letter (Unicode Lm) in the blocks where letters and modifiers mix; how a diacritic scheme writes its trigger phonemes.
fn is_modifier_letter(c: char) -> bool {
    matches!(
        c as u32,
        0x02B0..=0x02C1
            | 0x02C6..=0x02D1
            | 0x02E0..=0x02E4
            | 0x02EC
            | 0x02EE
            | 0x1D2C..=0x1D6A
            | 0x1D78
            | 0x1D9B..=0x1DBF
            | 0x2071
            | 0x207F
            | 0x2090..=0x209C
            | 0x2C7C..=0x2C7D
            | 0xA69C..=0xA69D
            | 0xA770
            | 0xA7F8..=0xA7F9
            | 0xFF9E..=0xFF9F
    )
}

/// Whether a code point makes a code a letter code: a letter or a combining mark (a virama is one), but not a modifier letter.
fn is_letter_char(c: char) -> bool {
    !is_modifier_letter(c)
        && (c.is_alphabetic() || unicode_normalization::char::canonical_combining_class(c) != 0)
}

/// A definition of `table`, or `None` for an id outside it.
fn def_of(table: &CharDefTable, id: CharDefId) -> Option<&CharDef> {
    ((id.0 as usize) < table.len()).then(|| table.get(id))
}

/// The code in the form words are segmented against: NFD, case-folded, NFD again.
fn fold(code_nfd: &str) -> String {
    nfd(&code_nfd.to_lowercase())
}

/// A character definition's letters: its NFD, case-folded codes that contain a letter code point, one per distinct fold.
fn letters(table: &CharDefTable, id: CharDefId) -> Vec<String> {
    let Some(def) = def_of(table, id) else {
        return Vec::new();
    };
    if def.kind() != CharDefKind::Segment {
        return Vec::new();
    }
    let mut out: Vec<String> = Vec::new();
    for code in def.representations_nfd() {
        let folded = fold(code);
        if folded.chars().any(is_letter_char) && !out.contains(&folded) {
            out.push(folded);
        }
    }
    out
}

/// Why a phoneme with no letter codes gives no pair.
fn no_letter_reason(table: &CharDefTable, id: CharDefId) -> SkipReason {
    let modifier_only = def_of(table, id).is_some_and(|d| {
        d.representations()
            .iter()
            .any(|r| !r.is_empty() && r.chars().all(is_modifier_letter))
    });
    if modifier_only {
        SkipReason::ModifierLetterOnly
    } else {
        SkipReason::NoLetterCode
    }
}

fn name_node(grammar: &Grammar, table: TableId, node: &PatternNode) -> Named {
    let t = &grammar.char_tables[table.0 as usize];
    match node {
        PatternNode::CharDef(id) => match def_of(t, *id).map(|d| d.kind()) {
            None => Named::OutsideTable,
            Some(CharDefKind::Boundary) => Named::Boundary,
            Some(CharDefKind::Segment) => Named::Phonemes(vec![*id]),
        },
        PatternNode::Context(c) if c.vars.is_empty() => {
            match &grammar.natural_classes[c.nat_class.0 as usize].kind {
                NaturalClassKind::Segments(members) => {
                    if members.iter().any(|m| def_of(t, *m).is_none()) {
                        Named::OutsideTable
                    } else {
                        Named::Phonemes(members.clone())
                    }
                }
                NaturalClassKind::Feature(_) => Named::Unlistable,
            }
        }
        _ => Named::Unlistable,
    }
}

/// A part of a rule as one phoneme: a segment, or a class that lists exactly one.
fn single(
    grammar: &Grammar,
    table: TableId,
    node: &PatternNode,
    side: &'static str,
) -> Result<CharDefId, SkipReason> {
    match name_node(grammar, table, node) {
        Named::Phonemes(v) if v.len() == 1 => Ok(v[0]),
        Named::Phonemes(v) => Err(SkipReason::ClassOfMany {
            side,
            members: v.len(),
        }),
        Named::Boundary => Err(SkipReason::Boundary),
        Named::OutsideTable => Err(SkipReason::IdOutsideTable),
        Named::Unlistable => Err(SkipReason::UnlistableNode { side }),
    }
}

/// The phoneme a context edge names, when it names exactly one.
fn edge(grammar: &Grammar, table: TableId, node: Option<&PatternNode>) -> Option<CharDefId> {
    match name_node(grammar, table, node?) {
        Named::Phonemes(v) if v.len() == 1 => Some(v[0]),
        _ => None,
    }
}

fn classify(
    grammar: &Grammar,
    table: TableId,
    lhs: &Pattern,
    sub: &RewriteSubruleDef,
) -> Result<Change, SkipReason> {
    let (input, output) = (&lhs.nodes, &sub.rhs.nodes);
    let featured = !grammar.phon_features.is_empty();
    if featured {
        let t = &grammar.char_tables[table.0 as usize];
        let in_table = |nodes: &[PatternNode]| {
            nodes
                .iter()
                .all(|n| !matches!(name_node(grammar, table, n), Named::OutsideTable))
        };
        if in_table(input)
            && in_table(output)
            && !(pattern_has_single_spellings(grammar, t, input)
                && pattern_has_single_spellings(grammar, t, output))
        {
            return Err(SkipReason::FeatureChange);
        }
    }
    let unsupported = || SkipReason::UnsupportedShape {
        input: input.len(),
        output: output.len(),
    };
    let left_edge = || {
        sub.left_env
            .as_ref()
            .and_then(|p| edge(grammar, table, p.nodes.last()))
    };
    let right_edge = || {
        sub.right_env
            .as_ref()
            .and_then(|p| edge(grammar, table, p.nodes.first()))
    };
    match (input.len(), output.len()) {
        (1, 1) => {
            let a = single(grammar, table, &input[0], "input")?;
            let b = single(grammar, table, &output[0], "output")?;
            if a == b {
                Err(unsupported())
            } else {
                Ok(Change::Substitute(a, b))
            }
        }
        // A deletion beside the same phoneme is a geminate collapse, not a `ruleDeletion`.
        (1, 0) => {
            let a = single(grammar, table, &input[0], "input")?;
            if left_edge() == Some(a) || right_edge() == Some(a) {
                Ok(Change::Collapse(a))
            } else {
                Ok(Change::Delete(a))
            }
        }
        (2, 1) => {
            let a = single(grammar, table, &input[0], "input")?;
            let b = single(grammar, table, &input[1], "input")?;
            let c = single(grammar, table, &output[0], "output")?;
            if a == b && b == c {
                Ok(Change::Collapse(a))
            } else {
                Err(unsupported())
            }
        }
        (1, 2) => {
            let a = single(grammar, table, &input[0], "input")?;
            let b = single(grammar, table, &output[0], "output")?;
            let c = single(grammar, table, &output[1], "output")?;
            if a == b && b == c {
                Ok(Change::Double(a))
            } else {
                Err(unsupported())
            }
        }
        (0, 1) => {
            let a = single(grammar, table, &output[0], "output")?;
            if left_edge() == Some(a) || right_edge() == Some(a) {
                Ok(Change::Double(a))
            } else {
                Err(unsupported())
            }
        }
        _ => Err(unsupported()),
    }
}

fn rule_pairs(grammar: &Grammar, table: TableId, rule: &RewriteRuleDef, out: &mut Builder) {
    let table_index = table.0 as usize;
    let table_ref = &grammar.char_tables[table_index];
    let label = rule_label(rule);
    for (index, sub) in rule.subrules.iter().enumerate() {
        let skip = |reason| SkippedRule {
            rule: label.clone(),
            subrule: Some(index),
            reason,
        };
        let change = match classify(grammar, table, &rule.lhs, sub) {
            Ok(c) => c,
            Err(reason) => {
                out.skip(skip(reason));
                continue;
            }
        };
        let (source, ids): (PairSource, Vec<CharDefId>) = match &change {
            Change::Substitute(a, b) => (PairSource::Rule, vec![*a, *b]),
            Change::Delete(a) => (PairSource::RuleDeletion, vec![*a]),
            Change::Collapse(a) | Change::Double(a) => (PairSource::Geminate, vec![*a]),
        };
        if let Some(bare) = ids.iter().find(|id| letters(table_ref, **id).is_empty()) {
            out.skip(skip(no_letter_reason(table_ref, *bare)));
            continue;
        }
        if let Change::Substitute(a, b) = &change {
            let (xs, ys) = (letters(table_ref, *a), letters(table_ref, *b));
            if xs.iter().all(|x| ys.iter().all(|y| x == y)) {
                out.skip(skip(SkipReason::CaseOnly));
                continue;
            }
        }
        let mut add = |from: String, to: String, bidirectional: bool| {
            out.add(PhoneticPair {
                source,
                from,
                to,
                bidirectional,
                rule: Some(label.clone()),
                table: table_index,
            });
        };
        match change {
            Change::Substitute(a, b) => {
                for x in letters(table_ref, a) {
                    for y in letters(table_ref, b) {
                        add(x.clone(), y, true);
                    }
                }
            }
            Change::Delete(a) => {
                for x in letters(table_ref, a) {
                    add(x, String::new(), false);
                }
            }
            Change::Collapse(a) | Change::Double(a) => {
                for x in letters(table_ref, a) {
                    add(format!("{x}{x}"), x, true);
                }
            }
        }
    }
}

fn clusters(code: &str) -> Vec<&str> {
    code.graphemes(true).collect()
}

/// A multigraph code against each other-phoneme code that is a prefix or suffix of it.
fn multigraph_pairs(table_index: usize, table: &CharDefTable, out: &mut Builder) {
    let letter_codes: Vec<(CharDefId, String)> = table
        .iter()
        .filter(|(_, d)| !d.is_provisional())
        .flat_map(|(id, _)| letters(table, id).into_iter().map(move |l| (id, l)))
        .collect();
    for (id, code) in &letter_codes {
        let parts = clusters(code);
        if parts.len() < 2 {
            continue;
        }
        for (other_id, other) in &letter_codes {
            if other_id == id {
                continue;
            }
            let o = clusters(other);
            if o.len() < parts.len() && (parts.starts_with(&o) || parts.ends_with(&o)) {
                out.add(PhoneticPair {
                    source: PairSource::Multigraph,
                    from: (*code).to_string(),
                    to: (*other).to_string(),
                    bidirectional: true,
                    rule: None,
                    table: table_index,
                });
            }
        }
    }
}
