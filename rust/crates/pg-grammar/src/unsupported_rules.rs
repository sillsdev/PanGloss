//! Rule shapes PanGloss has decided not to support, and the message that says so.
//!
//! A shape is one `UnsupportedShape` in `SHAPES`, under its own [`ImportWarningCode`]. The check reads the compiled [`Grammar`] and changes nothing in it.

use crate::chardef::{CharDef, CharDefId, CharDefKind, CharDefTable};
use crate::featsys::{FlatIndex, PhonFeatureSystem, TYPE_SEGMENT_BITS};
use crate::model::{
    AlphaVar, Grammar, NaturalClassKind, PatternNode, PhonRuleDef, RewriteMode, RewriteRuleDef,
    RewriteSubruleDef, VarId,
};
use pg_shape::NodeKind;
use pg_snapshot::{canonical_guid, FwClass, FwObjectRef, ImportWarningCode, Warning};
use std::collections::BTreeSet;

/// Where a linguist asks for a rule shape.
pub const REQUEST_URL: &str =
    "https://github.com/sillsdev/fieldworks-parser-conformance/issues/new?template=declined-rule.yml";

/// One rule shape that is not supported.
pub(crate) struct UnsupportedShape {
    /// Stable shape id matching `fieldworks-parser-conformance`'s `declined-shapes.tsv`.
    pub(crate) id: &'static str,
    code: ImportWarningCode,
    pub(crate) title: &'static str,
    pub(crate) explanation: &'static str,
    /// Why, as the message says it.
    why: &'static str,
    /// What to write instead.
    pub(crate) instead: &'static str,
    matches: fn(&Grammar, &CharDefTable, &RewriteRuleDef, &RewriteSubruleDef) -> bool,
}

/// One unsupported-rule match with the rule id, shape id, and warning (severity comes from the import catalog).
#[derive(Debug, Clone)]
pub struct UnsupportedRuleFinding {
    /// The rule's `id` attribute in `grammar.xml` (or source GUID for FieldWorks imports).
    pub rule_id: String,
    /// Stable shape id matching `fieldworks-parser-conformance`'s `declined-shapes.tsv`.
    pub shape: &'static str,
    /// Structured warning for `pg-load` and grammar-health diagnostics.
    pub warning: Warning,
}

/// A new shape is one entry here, its [`ImportWarningCode`] and that code's arm in the import catalog.
const SHAPES: &[UnsupportedShape] = &[
    UnsupportedShape {
        id: "insert-many",
        code: ImportWarningCode::UnsupportedMultiSegmentInsertion,
        title: "Rule inserts several sounds",
        explanation: "A phonological rule part with an empty input inserts two or more sounds. PanGloss does not support this shape, and some words may get no reading.",
        why: "it inserts two or more sounds at once",
        instead: "write one rule for each inserted sound, in order, so that each rule inserts one sound next to the one before it (for example, replace \"0 > dd / # _\" with \"0 > d / # _\" followed by \"0 > d / # _ d\")",
        matches: |_grammar, table, rule, part| {
            rule.lhs.nodes.is_empty() && most_sounds(table, &part.rhs.nodes) >= 2
        },
    },
    UnsupportedShape {
        id: "change-many-overlap",
        code: ImportWarningCode::UnsupportedSelfOverlappingMultiSegmentChange,
        title: "Rule changes several overlapping sounds",
        explanation: "A phonological rule part changes two or more sounds to two or more sounds that can overlap themselves (in the output, or in the input when simultaneous). PanGloss does not support this shape, and some words may get no reading.",
        why: "it changes two or more sounds to two or more sounds that can overlap themselves",
        instead: "Split into one rule per sound in order, each with context (for example, replace \"bb > pp\" with \"b > p / _ b\" followed by \"b > p / p _\").",
        matches: change_many_overlap,
    },
    UnsupportedShape {
        id: "merge-overlap",
        code: ImportWarningCode::UnsupportedSelfOverlappingMerge,
        title: "Rule merges overlapping sounds",
        explanation: "A simultaneous phonological rule part merges two or more sounds into one, and its input can overlap itself. PanGloss does not support this shape, and some words may get no reading.",
        why: "it merges two or more sounds into one and its input can overlap itself",
        instead: "Write one rule per environment, in the same order, and one per value of the feature if the input uses an alpha variable. Make each rule iterative: left to right, or right to left if its right environment can match an input sound (try both if both its left and right environments can). The words change: aaa becomes da (left to right) or ad.",
        matches: merge_overlap,
    },
];

/// Max variable-binding cartesian product size before conservatively assuming overlap.
const MAX_ALPHA_BINDINGS: usize = 4096;

struct Slot {
    members: Vec<u64>,
    alphas: Vec<AlphaVar>,
}

fn change_many_overlap(
    grammar: &Grammar,
    table: &CharDefTable,
    rule: &RewriteRuleDef,
    part: &RewriteSubruleDef,
) -> bool {
    let before = to_slots(grammar, table, &rule.lhs.nodes);
    if before.len() < 2 {
        return false;
    }
    let after = to_slots(grammar, table, &part.rhs.nodes);
    if after.len() < 2 {
        return false;
    }
    can_overlap(
        &before,
        &after,
        rule.mode == RewriteMode::Simultaneous,
        table,
        &grammar.phon_features,
    )
}

fn merge_overlap(
    grammar: &Grammar,
    table: &CharDefTable,
    rule: &RewriteRuleDef,
    part: &RewriteSubruleDef,
) -> bool {
    if rule.mode != RewriteMode::Simultaneous {
        return false;
    }
    let after = to_slots(grammar, table, &part.rhs.nodes);
    if after.len() != 1 {
        return false;
    }
    let before = to_slots(grammar, table, &rule.lhs.nodes);
    if before.len() < 2 {
        return false;
    }
    can_overlap(&before, &after, true, table, &grammar.phon_features)
}

fn set_bit(words: &mut [u64], id: u32) {
    words[id as usize / 64] |= 1u64 << (id % 64);
}

fn bitset_intersects(left: &[u64], right: &[u64]) -> bool {
    left.iter().zip(right).any(|(l, r)| l & r != 0)
}

fn iter_ones(words: &[u64]) -> impl Iterator<Item = u32> + '_ {
    words.iter().enumerate().flat_map(|(wi, &w)| {
        let mut rem = w;
        std::iter::from_fn(move || {
            if rem == 0 {
                return None;
            }
            let bit = rem.trailing_zeros();
            rem &= rem - 1;
            Some((wi * 64) as u32 + bit)
        })
    })
}

fn seg_feat_bits(def: &CharDef, feat: FlatIndex) -> u64 {
    if def.feature_is_defaulted(feat) {
        0
    } else {
        def.feature_lanes()[feat.0 as usize]
    }
}

fn to_slots(grammar: &Grammar, table: &CharDefTable, nodes: &[PatternNode]) -> Vec<Slot> {
    let words = table.len().div_ceil(64);
    let type_flat = grammar.phon_features.type_flat();
    let mut slots = Vec::new();
    for node in nodes {
        match node {
            PatternNode::CharDef(id) => {
                if id.0 as usize >= table.len() || table.get(*id).kind() != CharDefKind::Segment {
                    continue;
                }
                let mut members = vec![0u64; words];
                set_bit(&mut members, id.0);
                slots.push(Slot {
                    members,
                    alphas: Vec::new(),
                });
            }
            PatternNode::Context(ctx) => {
                let mut members = vec![0u64; words];
                if let Some(nc) = grammar.natural_classes.get(ctx.nat_class.0 as usize) {
                    match &nc.kind {
                        NaturalClassKind::Segments(ids) => {
                            for &cd in ids {
                                if (cd.0 as usize) < table.len()
                                    && table.get(cd).kind() == CharDefKind::Segment
                                {
                                    set_bit(&mut members, cd.0);
                                }
                            }
                        }
                        NaturalClassKind::Feature(constraints)
                        | NaturalClassKind::SharedFeatures {
                            pairs: constraints, ..
                        } => {
                            for (cd, def) in table.iter() {
                                if def.kind() != CharDefKind::Segment {
                                    continue;
                                }
                                let matches = constraints.iter().all(|&(flat, allowed)| {
                                    if allowed.0 == 0 {
                                        return true;
                                    }
                                    if flat == type_flat {
                                        return TYPE_SEGMENT_BITS & allowed.0 != 0;
                                    }
                                    // Alpha variables override the class's constraint on the same feature.
                                    if ctx.vars.iter().any(|alpha| alpha.feature == flat) {
                                        return true;
                                    }
                                    seg_feat_bits(def, flat) & allowed.0 != 0
                                });
                                if matches {
                                    set_bit(&mut members, cd.0);
                                }
                            }
                        }
                    }
                }
                slots.push(Slot {
                    members,
                    alphas: ctx.vars.clone(),
                });
            }
            PatternNode::Segments { shape, .. } => {
                for (_, kind, cd, _) in shape.shape.interior() {
                    if kind != NodeKind::Segment {
                        continue;
                    }
                    let mut members = vec![0u64; words];
                    if (cd as usize) < table.len()
                        && table.get(CharDefId(cd)).kind() == CharDefKind::Segment
                    {
                        set_bit(&mut members, cd);
                    }
                    slots.push(Slot {
                        members,
                        alphas: Vec::new(),
                    });
                }
            }
            // Boundaries and optional/repeated groups are not counted in declined-rule overlap.
            PatternNode::Anchor(_) | PatternNode::Quantifier { .. } => {}
        }
    }
    slots
}

fn slot_ok(
    def: &CharDef,
    alphas: &[AlphaVar],
    vars: &[(VarId, FlatIndex)],
    binding: &[u32],
) -> bool {
    for alpha in alphas {
        let bits = seg_feat_bits(def, alpha.feature);
        if bits == 0 {
            return false;
        }
        let Some(vi) = vars.iter().position(|&(v, _)| v == alpha.var) else {
            return false;
        };
        let val_bit = 1u64 << binding[vi];
        if alpha.plus {
            if bits & val_bit == 0 {
                return false;
            }
        } else if bits & !val_bit == 0 {
            return false;
        }
    }
    true
}

fn shifts_for(slots: &[Slot]) -> Vec<usize> {
    let m = slots.len();
    if m < 2 {
        return Vec::new();
    }
    (1..m)
        .filter(|&k| {
            (0..m - k).all(|i| bitset_intersects(&slots[i].members, &slots[i + k].members))
        })
        .collect()
}

fn eval_binding(
    slots: &[Slot],
    words: usize,
    table: &CharDefTable,
    vars: &[(VarId, FlatIndex)],
    binding: &[u32],
) -> Option<Vec<u64>> {
    let mut tuple = vec![0u64; slots.len() * words];
    for (si, slot) in slots.iter().enumerate() {
        let base = si * words;
        let mut non_empty = false;
        for seg_id in iter_ones(&slot.members) {
            if slot_ok(table.get(CharDefId(seg_id)), &slot.alphas, vars, binding) {
                tuple[base + (seg_id as usize / 64)] |= 1u64 << (seg_id % 64);
                non_empty = true;
            }
        }
        if !non_empty {
            return None;
        }
    }
    Some(tuple)
}

fn tuple_overlaps(valid: &BTreeSet<Vec<u64>>, len: usize, words: usize, shifts: &[usize]) -> bool {
    for &k in shifts {
        for b1 in valid {
            for b2 in valid {
                let overlaps = (0..len - k).all(|i| {
                    let s2 = &b2[i * words..(i + 1) * words];
                    let s1 = &b1[(i + k) * words..(i + k + 1) * words];
                    bitset_intersects(s2, s1)
                });
                if overlaps {
                    return true;
                }
            }
        }
    }
    false
}

/// Whether `after` (or `before` when `simultaneous`) can overlap itself under a joint alpha binding across both sides.
fn can_overlap(
    before: &[Slot],
    after: &[Slot],
    simultaneous: bool,
    table: &CharDefTable,
    phon_features: &PhonFeatureSystem,
) -> bool {
    let after_shifts = shifts_for(after);
    let before_shifts = if simultaneous {
        shifts_for(before)
    } else {
        Vec::new()
    };
    if after_shifts.is_empty() && before_shifts.is_empty() {
        return false;
    }

    let mut vars: Vec<(VarId, FlatIndex)> = Vec::new();
    for slot in before.iter().chain(after.iter()) {
        for alpha in &slot.alphas {
            if !vars.iter().any(|&(v, _)| v == alpha.var) {
                vars.push((alpha.var, alpha.feature));
            }
        }
    }
    if vars.is_empty() {
        return true;
    }

    let mut domains: Vec<Vec<u32>> = Vec::with_capacity(vars.len());
    for &(var, feat) in &vars {
        let sym_count = phon_features.symbol_count(feat) as u32;
        if sym_count == 0 {
            return true;
        }
        let mut candidates = phon_features.mask(feat);
        for slot in before.iter().chain(after.iter()) {
            for alpha in &slot.alphas {
                if alpha.var != var || !alpha.plus {
                    continue;
                }
                let mut allowed = 0u64;
                for seg_id in iter_ones(&slot.members) {
                    allowed |= seg_feat_bits(table.get(CharDefId(seg_id)), alpha.feature);
                }
                candidates &= allowed;
            }
        }
        let domain: Vec<u32> = (0..sym_count)
            .filter(|&idx| candidates & (1u64 << idx) != 0)
            .collect();
        if domain.is_empty() {
            return false;
        }
        domains.push(domain);
    }

    let mut total: usize = 1;
    for domain in &domains {
        total = match total.checked_mul(domain.len()) {
            Some(t) if t <= MAX_ALPHA_BINDINGS => t,
            _ => return true,
        };
    }

    let words = table.len().div_ceil(64);
    let mut valid_after: BTreeSet<Vec<u64>> = BTreeSet::new();
    let mut valid_before: BTreeSet<Vec<u64>> = BTreeSet::new();
    let mut binding = vec![0u32; vars.len()];
    let mut combo = vec![0usize; vars.len()];
    loop {
        for (vi, &ci) in combo.iter().enumerate() {
            binding[vi] = domains[vi][ci];
        }
        if let (Some(b_tuple), Some(a_tuple)) = (
            eval_binding(before, words, table, &vars, &binding),
            eval_binding(after, words, table, &vars, &binding),
        ) {
            if !after_shifts.is_empty() {
                valid_after.insert(a_tuple);
            }
            if !before_shifts.is_empty() {
                valid_before.insert(b_tuple);
            }
        }
        let mut pos = combo.len();
        let mut done = false;
        while pos > 0 {
            pos -= 1;
            combo[pos] += 1;
            if combo[pos] < domains[pos].len() {
                break;
            }
            combo[pos] = 0;
            if pos == 0 {
                done = true;
            }
        }
        if done {
            break;
        }
    }

    tuple_overlaps(&valid_after, after.len(), words, &after_shifts)
        || tuple_overlaps(&valid_before, before.len(), words, &before_shifts)
}

/// The largest number of sounds `nodes` can stand for; boundaries are not sounds, and an unbounded repeat saturates.
fn most_sounds(table: &CharDefTable, nodes: &[PatternNode]) -> u64 {
    nodes
        .iter()
        .map(|node| match node {
            PatternNode::Context(_) => 1,
            PatternNode::CharDef(id) => u64::from(table.get(*id).kind() == CharDefKind::Segment),
            PatternNode::Segments { shape, .. } => shape
                .shape
                .interior()
                .filter(|(_, kind, _, _)| *kind == NodeKind::Segment)
                .count() as u64,
            PatternNode::Quantifier { max, children, .. } => {
                most_sounds(table, children).saturating_mul(max.map_or(u64::MAX, u64::from))
            }
            PatternNode::Anchor(_) => 0,
        })
        .fold(0, u64::saturating_add)
}

pub(crate) fn shape_for(code: &ImportWarningCode) -> Option<&'static UnsupportedShape> {
    SHAPES.iter().find(|shape| shape.code == *code)
}

/// The shape ids, as `declined-shapes.tsv` names them.
pub fn unsupported_shape_ids() -> impl Iterator<Item = &'static str> {
    SHAPES.iter().map(|shape| shape.id)
}

/// One finding per matching subrule over active stratum rules; callers that report once per rule shape (such as `rule-diagnostics`) must deduplicate by `(rule_id, shape)`.
pub fn unsupported_rule_findings(grammar: &Grammar) -> Vec<UnsupportedRuleFinding> {
    let mut findings = Vec::new();
    let mut seen = BTreeSet::new();
    for stratum in &grammar.strata {
        let Some(table) = grammar.char_tables.get(stratum.table.0 as usize) else {
            continue;
        };
        for &id in &stratum.prules {
            if !seen.insert(id) {
                continue;
            }
            let Some(PhonRuleDef::Rewrite(rule)) = grammar.prules.get(id.0 as usize) else {
                continue;
            };
            for (index, part) in rule.subrules.iter().enumerate() {
                for shape in SHAPES {
                    if (shape.matches)(grammar, table, rule, part) {
                        findings.push(UnsupportedRuleFinding {
                            rule_id: rule.xml_id.clone(),
                            shape: shape.id,
                            warning: warning(shape, rule, index),
                        });
                    }
                }
            }
        }
    }
    findings
}

/// One warning for each rule part of `grammar` that has an unsupported shape, over the rules a stratum runs.
pub fn unsupported_rule_warnings(grammar: &Grammar) -> Vec<Warning> {
    unsupported_rule_findings(grammar)
        .into_iter()
        .map(|finding| finding.warning)
        .collect()
}

fn warning(shape: &UnsupportedShape, rule: &RewriteRuleDef, index: usize) -> Warning {
    let name = rule
        .name
        .as_deref()
        .filter(|name| !name.trim().is_empty())
        .unwrap_or(&rule.xml_id);
    let part = (rule.subrules.len() > 1)
        .then(|| format!("subrule {} of {}", index + 1, rule.subrules.len()));
    let subrule = part
        .as_ref()
        .map_or_else(String::new, |part| format!(", {part},"));
    let instead = shape.instead.trim_end_matches('.');
    let message = format!(
        "Rule \"{name}\"{subrule} is not supported: {}, and some words may get no reading. Do this instead: {instead}. If your language needs this rule, open an issue at {REQUEST_URL} and say which rule is needed for which language.",
        shape.why
    );
    let mut subject = FwObjectRef::new(FwClass::PhRegularRule).name(name);
    if let Some(guid) = canonical_guid(&rule.xml_id) {
        subject = subject.guid(guid);
    }
    if let Some(part) = part {
        subject = subject.field(part);
    }
    Warning::new(shape.code.clone(), message).with_subject(subject)
}

#[cfg(test)]
mod tests;
