//! Display metadata helpers for non-root morphemes referenced in `stems` choices.

use std::collections::{BTreeMap, HashMap};

use unicode_normalization::UnicodeNormalization;

use super::stems::MorphemeDisplayInfo;

/// Display metadata for each distinct non-root morpheme key referenced in the returned choices, once each.
pub(super) fn morpheme_info_of(
    grammar: &pg_grammar::model::Grammar,
    used: Vec<(String, u32)>,
) -> BTreeMap<String, MorphemeDisplayInfo> {
    let mut pending: HashMap<u32, String> = HashMap::new();
    for (key, id) in used {
        pending.entry(id).or_insert(key);
    }
    if pending.is_empty() {
        return BTreeMap::new();
    }
    let mut info = BTreeMap::new();
    for rule in &grammar.mrules {
        if pending.is_empty() {
            break;
        }
        let Some(mid) = rule.morpheme() else {
            continue;
        };
        if let Some(key) = pending.remove(&mid.0) {
            info.insert(
                key.clone(),
                display_info_for_rule(grammar, &key, mid.0, rule),
            );
        }
    }
    if !pending.is_empty() {
        for entry in &grammar.entries {
            if pending.is_empty() {
                break;
            }
            if let Some(key) = pending.remove(&entry.morpheme.0) {
                info.insert(
                    key.clone(),
                    display_info_for_entry(grammar, &key, entry.morpheme.0, entry),
                );
            }
        }
    }
    for (id, key) in pending {
        info.insert(key.clone(), display_info_fallback(grammar, &key, id));
    }
    info
}

fn morpheme_parts(
    grammar: &pg_grammar::model::Grammar,
    id: u32,
) -> (Option<String>, Option<String>) {
    let m = &grammar.morphemes[id as usize];
    let trim_nfc = |s: &Option<String>| {
        s.as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(|v| v.nfc().collect::<String>())
    };
    (trim_nfc(&m.gloss), trim_nfc(&m.morph_id))
}

fn display_info_for_rule(
    grammar: &pg_grammar::model::Grammar,
    key: &str,
    id: u32,
    rule: &pg_grammar::model::MorphRuleDef,
) -> MorphemeDisplayInfo {
    let (gloss, morph_id) = morpheme_parts(grammar, id);
    let (allo_form, allo_kind) = rule
        .affix_allomorphs()
        .map(|allos| affix_rule_display(grammar, allos))
        .unwrap_or((None, None));
    let rule_name = rule
        .authored_name()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(|name| name.nfc().collect::<String>());
    let form = allo_form
        .or(rule_name)
        .or(morph_id)
        .or_else(|| gloss.clone())
        .unwrap_or_else(|| key.nfc().collect());
    MorphemeDisplayInfo {
        form,
        gloss,
        kind: allo_kind.map(str::to_string),
    }
}

fn display_info_for_entry(
    grammar: &pg_grammar::model::Grammar,
    key: &str,
    id: u32,
    entry: &pg_grammar::model::LexEntryDef,
) -> MorphemeDisplayInfo {
    let (gloss, morph_id) = morpheme_parts(grammar, id);
    let entry_form = entry.allomorphs.iter().find_map(|allo| {
        source_form_text_of(grammar, allo.id).or_else(|| {
            let t = allo.shape.text.trim();
            (!t.is_empty()).then(|| t.nfc().collect())
        })
    });
    let form = entry_form
        .or(morph_id)
        .or_else(|| gloss.clone())
        .unwrap_or_else(|| key.nfc().collect());
    MorphemeDisplayInfo {
        form,
        gloss,
        kind: None,
    }
}

fn display_info_fallback(
    grammar: &pg_grammar::model::Grammar,
    key: &str,
    id: u32,
) -> MorphemeDisplayInfo {
    let (gloss, morph_id) = morpheme_parts(grammar, id);
    let form = morph_id
        .or_else(|| gloss.clone())
        .unwrap_or_else(|| key.nfc().collect());
    MorphemeDisplayInfo {
        form,
        gloss,
        kind: None,
    }
}

pub(crate) fn source_form_text_of(
    grammar: &pg_grammar::model::Grammar,
    allo_id: pg_grammar::model::AllomorphId,
) -> Option<String> {
    let source = grammar.allomorph_sources.get(allo_id.0 as usize)?;
    let texts: Vec<String> = source
        .form_texts
        .iter()
        .flatten()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(|s| s.nfc().collect())
        .collect();
    (!texts.is_empty()).then(|| texts.join(" ... "))
}

fn affix_rule_display(
    grammar: &pg_grammar::model::Grammar,
    allos: &[pg_grammar::model::AffixAllomorphDef],
) -> (Option<String>, Option<&'static str>) {
    let mut fallback_kind = None;
    for allo in allos {
        let (form, kind) = affix_allomorph_display(grammar, allo);
        if fallback_kind.is_none() {
            fallback_kind = kind;
        }
        if form.is_some() {
            return (form, kind);
        }
    }
    (None, fallback_kind.or(Some("affix")))
}

pub(crate) fn affix_allomorph_display(
    grammar: &pg_grammar::model::Grammar,
    allo: &pg_grammar::model::AffixAllomorphDef,
) -> (Option<String>, Option<&'static str>) {
    let (rhs_form, rhs_kind) = affix_rhs_display(grammar, &allo.rhs);
    if let Some(source) = grammar.allomorph_sources.get(allo.id.0 as usize) {
        let texts: Vec<String> = source
            .form_texts
            .iter()
            .flatten()
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .map(|s| s.nfc().collect())
            .collect();
        if !texts.is_empty() {
            let form = texts.join(" ... ");
            let kind = if texts.len() >= 2 {
                Some("circumfix")
            } else {
                rhs_kind
                    .filter(|&k| k != "affix")
                    .or_else(|| {
                        if matches!(
                            source.placement,
                            pg_grammar::model::SourceMorphPlacement::InsertBeforeLast
                        ) {
                            Some("infix")
                        } else {
                            kind_from_formatted_text(&texts[0]).or(rhs_kind)
                        }
                    })
                    .or(Some("affix"))
            };
            return (Some(form), kind);
        }
    }
    (rhs_form, rhs_kind.or(Some("affix")))
}

fn kind_from_formatted_text(text: &str) -> Option<&'static str> {
    let starts = text.starts_with('-');
    let ends = text.ends_with('-');
    match (starts, ends) {
        (false, true) if text.len() > 1 => Some("prefix"),
        (true, false) if text.len() > 1 => Some("suffix"),
        (true, true) if text.len() > 2 => Some("infix"),
        _ => None,
    }
}

fn affix_rhs_display(
    grammar: &pg_grammar::model::Grammar,
    rhs: &[pg_grammar::model::OutputAction],
) -> (Option<String>, Option<&'static str>) {
    use pg_grammar::model::OutputAction;
    let first_stem = rhs
        .iter()
        .position(|a| matches!(a, OutputAction::Copy(_) | OutputAction::Modify(_, _)));
    let last_stem = rhs
        .iter()
        .rposition(|a| matches!(a, OutputAction::Copy(_) | OutputAction::Modify(_, _)));

    let (Some(first), Some(last)) = (first_stem, last_stem) else {
        let mut unanchored = String::new();
        for action in rhs {
            if let OutputAction::InsertSegments { table, shape } = action {
                push_inserted_segments(grammar, *table, shape, &mut unanchored);
            }
        }
        return (
            (!unanchored.is_empty()).then_some(unanchored),
            Some("affix"),
        );
    };

    let mut prefix = String::new();
    let mut infix = String::new();
    let mut suffix = String::new();
    for (index, action) in rhs.iter().enumerate() {
        if let OutputAction::InsertSegments { table, shape } = action {
            let target = if index < first {
                &mut prefix
            } else if index > last {
                &mut suffix
            } else {
                &mut infix
            };
            push_inserted_segments(grammar, *table, shape, target);
        }
    }

    match (!prefix.is_empty(), !infix.is_empty(), !suffix.is_empty()) {
        (true, false, false) => (Some(format!("{prefix}-")), Some("prefix")),
        (false, false, true) => (Some(format!("-{suffix}")), Some("suffix")),
        (false, true, false) => (Some(format!("-{infix}-")), Some("infix")),
        (true, false, true) => (Some(format!("{prefix}- ... -{suffix}")), Some("circumfix")),
        (false, false, false) => (None, Some("affix")),
        _ => {
            let parts: Vec<String> = [
                (!prefix.is_empty()).then(|| format!("{prefix}-")),
                (!infix.is_empty()).then(|| format!("-{infix}-")),
                (!suffix.is_empty()).then(|| format!("-{suffix}")),
            ]
            .into_iter()
            .flatten()
            .collect();
            (Some(parts.join(" ... ")), Some("affix"))
        }
    }
}

fn push_inserted_segments(
    grammar: &pg_grammar::model::Grammar,
    table: pg_grammar::model::TableId,
    shape: &pg_grammar::model::SegmentedText,
    out: &mut String,
) {
    let nfd: String = shape.text.nfd().collect();
    if let Some(table_ref) = grammar.char_tables.get(table.0 as usize) {
        if let Some(spans) =
            pg_rules::pattern_match::segment_byte_spans(table_ref, &shape.shape, &nfd)
        {
            let segs: String = spans.into_iter().map(|(s, e)| &nfd[s..e]).collect();
            out.extend(segs.nfc());
            return;
        }
    }
    if !shape.shape.is_empty() {
        out.extend(shape.text.trim().nfc());
    }
}
