//! Byte-span lookup, insertion, deletion, scalar, and ordered-list splicers for `text_policy::patch`.

use std::collections::BTreeSet;

use toml_parser::Span;

use crate::envelope::ErrorBody;
use crate::toml_patch::{
    apply_edits, decode_scalar_string, line_bounds, line_indent, plan_string_array_edits,
    ArrayItem, KeyValue, ParsedToml, SpanEdit, TableHeader, ValueSpan,
};
use crate::word_lists::toml_string;

use super::super::{EquivalenceRule, ListDelta};
use super::{refuse, PolicyListField};

pub(super) fn is_horizontal_ws(s: &str) -> bool {
    s.bytes().all(|b| b == b' ' || b == b'\t')
}

pub(super) fn is_blank_line(s: &str) -> bool {
    s.trim().is_empty()
}

pub(super) fn is_comment_only_line(s: &str) -> bool {
    s.trim_start().starts_with('#')
}

fn format_string_array(values: &[String]) -> String {
    if values.is_empty() {
        return "[]".to_string();
    }
    let items: Vec<String> = values.iter().map(|s| toml_string(s)).collect();
    format!("[{}]", items.join(", "))
}

pub(super) fn format_inline_rule(rule: &EquivalenceRule) -> String {
    let mut parts = vec![
        format!("id = {}", toml_string(&rule.id)),
        format!("from = {}", toml_string(&rule.from)),
        format!("to = {}", toml_string(&rule.to)),
    ];
    if let Some(note) = &rule.note {
        parts.push(format!("note = {}", toml_string(note)));
    }
    format!("{{ {} }}", parts.join(", "))
}

pub(super) fn format_rule_array(rules: &[EquivalenceRule], indent: &str, eol: &str) -> String {
    if rules.is_empty() {
        return "[]".to_string();
    }
    let mut out = format!("[{eol}");
    for rule in rules {
        out.push_str(indent);
        out.push_str("  ");
        out.push_str(&format_inline_rule(rule));
        out.push(',');
        out.push_str(eol);
    }
    out.push_str(indent);
    out.push(']');
    out
}

pub(super) fn format_rule_kv_lines(rule: &EquivalenceRule, indent: &str, eol: &str) -> String {
    let mut out = format!(
        "{indent}id = {}{eol}{indent}from = {}{eol}{indent}to = {}{eol}",
        toml_string(&rule.id),
        toml_string(&rule.from),
        toml_string(&rule.to),
    );
    if let Some(note) = &rule.note {
        out.push_str(&format!("{indent}note = {}{eol}", toml_string(note)));
    }
    out
}

#[derive(Debug, Clone)]
pub(super) struct EntryRef {
    root_idx: usize,
    /// Inline-table hops `(open, close, entry_idx)` from outermost to innermost.
    inline_chain: Vec<(usize, usize, usize)>,
}

pub(super) fn kv_in_parsed<'a>(parsed: &'a ParsedToml, eref: &EntryRef) -> &'a KeyValue {
    let mut kv = &parsed.entries[eref.root_idx];
    for &(_, _, idx) in &eref.inline_chain {
        let ValueSpan::InlineTable { entries, .. } = &kv.value else {
            unreachable!("inline_chain only records InlineTable hops");
        };
        kv = &entries[idx];
    }
    kv
}

fn find_entry_in_inline(
    prefix: &[&str],
    entries: &[KeyValue],
    open: usize,
    close: usize,
    target: &[&str],
    root_idx: usize,
    chain: &mut Vec<(usize, usize, usize)>,
) -> Option<EntryRef> {
    for (idx, kv) in entries.iter().enumerate() {
        let mut full: Vec<&str> = prefix.to_vec();
        full.extend(kv.key_path.iter().map(String::as_str));
        if full.as_slice() == target {
            chain.push((open, close, idx));
            return Some(EntryRef {
                root_idx,
                inline_chain: chain.clone(),
            });
        }
        if target.len() > full.len() && target.starts_with(&full) {
            if let ValueSpan::InlineTable {
                open: inner_open,
                close: inner_close,
                entries: inner,
            } = &kv.value
            {
                chain.push((open, close, idx));
                let found = find_entry_in_inline(
                    &full,
                    inner,
                    *inner_open,
                    *inner_close,
                    target,
                    root_idx,
                    chain,
                );
                if found.is_some() {
                    return found;
                }
                chain.pop();
            }
        }
    }
    None
}

pub(super) fn find_entry(parsed: &ParsedToml, target: &[&str]) -> Option<EntryRef> {
    for (root_idx, kv) in parsed.entries.iter().enumerate() {
        let full = kv.full_path();
        if full.as_slice() == target {
            return Some(EntryRef {
                root_idx,
                inline_chain: Vec::new(),
            });
        }
        if target.len() > full.len() && target.starts_with(&full) {
            if let ValueSpan::InlineTable {
                open,
                close,
                entries,
            } = &kv.value
            {
                let mut chain = Vec::new();
                if let Some(found) = find_entry_in_inline(
                    &full, entries, *open, *close, target, root_idx, &mut chain,
                ) {
                    return Some(found);
                }
            }
        }
    }
    None
}

pub(super) fn find_std_table<'a>(parsed: &'a ParsedToml, path: &[&str]) -> Option<&'a TableHeader> {
    parsed.tables.iter().find(|t| {
        !t.is_array_table && t.path.iter().map(String::as_str).collect::<Vec<_>>() == path
    })
}

fn table_has_entries(parsed: &ParsedToml, path: &[&str]) -> bool {
    parsed
        .entries
        .iter()
        .any(|e| e.table.iter().map(String::as_str).collect::<Vec<_>>() == path)
}

pub(super) fn delete_inline_entry_edits(
    parsed: &ParsedToml,
    entries: &[KeyValue],
    idx: usize,
) -> Vec<SpanEdit> {
    let target = &entries[idx];
    if idx + 1 < entries.len() {
        let next = &entries[idx + 1];
        if !has_comment_in_spans(
            &parsed.comments,
            target.value.span().end(),
            next.key_span.start(),
        ) {
            vec![SpanEdit::delete(
                target.key_span.start(),
                next.key_span.start(),
            )]
        } else {
            let mut edits = vec![SpanEdit::delete(
                target.key_span.start(),
                target.value.span().end(),
            )];
            if let Some(comma) = target.trailing_comma {
                edits.push(SpanEdit::delete(comma.start(), comma.end()));
            }
            edits
        }
    } else {
        let prev = &entries[idx - 1];
        if let Some(comma) = prev.trailing_comma {
            if !has_comment_in_spans(&parsed.comments, comma.end(), target.key_span.start()) {
                let mut edits = vec![SpanEdit::delete(comma.start(), target.value.span().end())];
                if let Some(tc) = target.trailing_comma {
                    edits.push(SpanEdit::delete(tc.start(), tc.end()));
                }
                edits
            } else {
                let mut edits = vec![
                    SpanEdit::delete(comma.start(), comma.end()),
                    SpanEdit::delete(target.key_span.start(), target.value.span().end()),
                ];
                if let Some(tc) = target.trailing_comma {
                    edits.push(SpanEdit::delete(tc.start(), tc.end()));
                }
                edits
            }
        } else {
            let mut edits = vec![SpanEdit::delete(
                prev.value.span().end(),
                target.value.span().end(),
            )];
            if let Some(tc) = target.trailing_comma {
                edits.push(SpanEdit::delete(tc.start(), tc.end()));
            }
            edits
        }
    }
}

pub(super) fn delete_entry_line_span(text: &str, kv: &KeyValue) -> SpanEdit {
    let (ls, _) = line_bounds(text, kv.key_span.start());
    let (_, le) = line_bounds(text, kv.value.span().end());
    SpanEdit::delete(ls, le)
}

pub(super) fn cleanup_empty_table(text: &str, path: &[&str]) -> Result<String, ErrorBody> {
    let parsed = ParsedToml::parse("text policy", text)?;
    let Some(table) = find_std_table(&parsed, path) else {
        return Ok(text.to_string());
    };
    if table_has_entries(&parsed, path) {
        return Ok(text.to_string());
    }
    let (hstart, _) = line_bounds(text, table.open);
    if has_comment_in_spans(&parsed.comments, hstart, table.body_end) {
        return Ok(text.to_string());
    }
    let mut del_end = table.body_end;
    // Collapse a redundant blank line when the header sits between two blank lines.
    if hstart > 0 && del_end < text.len() {
        let prev_line_start = line_bounds(text, hstart - 1).0;
        let (_, next_end) = line_bounds(text, del_end);
        if is_blank_line(&text[prev_line_start..hstart]) && is_blank_line(&text[del_end..next_end])
        {
            del_end = next_end;
        }
    }
    let mut del_start = hstart;
    if del_end == text.len() && del_start > 0 {
        let prev_line_start = line_bounds(text, del_start - 1).0;
        if is_blank_line(&text[prev_line_start..del_start]) {
            del_start = prev_line_start;
        }
    }
    apply_edits(text, &[SpanEdit::delete(del_start, del_end)])
}

pub(super) fn delete_entry_ref(
    text: &str,
    parsed: &ParsedToml,
    eref: &EntryRef,
) -> Result<String, ErrorBody> {
    if eref.inline_chain.is_empty() {
        let kv = &parsed.entries[eref.root_idx];
        let table_path: Vec<String> = kv.table.clone();
        let next = apply_edits(text, &[delete_entry_line_span(text, kv)])?;
        if !table_path.is_empty() {
            let refs: Vec<&str> = table_path.iter().map(String::as_str).collect();
            return cleanup_empty_table(&next, &refs);
        }
        return Ok(next);
    }

    // Walk outward from the innermost inline table, cascading removal when one becomes empty.
    let mut depth = eref.inline_chain.len();
    loop {
        if depth == 0 {
            let kv = &parsed.entries[eref.root_idx];
            let table_path: Vec<String> = kv.table.clone();
            let next = apply_edits(text, &[delete_entry_line_span(text, kv)])?;
            if !table_path.is_empty() {
                let refs: Vec<&str> = table_path.iter().map(String::as_str).collect();
                return cleanup_empty_table(&next, &refs);
            }
            return Ok(next);
        }
        let parent_ref = EntryRef {
            root_idx: eref.root_idx,
            inline_chain: eref.inline_chain[..depth - 1].to_vec(),
        };
        let parent_kv = kv_in_parsed(parsed, &parent_ref);
        let ValueSpan::InlineTable { entries, .. } = &parent_kv.value else {
            unreachable!("inline_chain parent must be an inline table");
        };
        let idx = eref.inline_chain[depth - 1].2;
        if entries.len() == 1 {
            depth -= 1;
            continue;
        }
        let edits = delete_inline_entry_edits(parsed, entries, idx);
        return apply_edits(text, &edits);
    }
}

pub(super) fn insert_into_inline_table_edit(
    text: &str,
    open: usize,
    close: usize,
    entries: &[KeyValue],
    kv_text: &str,
) -> SpanEdit {
    if entries.is_empty() {
        return SpanEdit::replace(open + 1, close, format!(" {kv_text} "));
    }
    let last = entries.last().expect("entries non-empty");
    if let Some(comma) = last.trailing_comma {
        let after = &text[comma.end()..close];
        if is_horizontal_ws(after) {
            SpanEdit::replace(comma.end(), close, format!(" {kv_text} "))
        } else {
            SpanEdit::insert(comma.end(), format!(" {kv_text},"))
        }
    } else {
        SpanEdit::insert(last.value.span().end(), format!(", {kv_text}"))
    }
}

pub(super) fn insert_into_table_edit(
    text: &str,
    parsed: &ParsedToml,
    table: &TableHeader,
    key_and_val: &str,
    eol: &str,
) -> SpanEdit {
    let table_path: Vec<&str> = table.path.iter().map(String::as_str).collect();
    let indent = parsed
        .entries
        .iter()
        .find(|e| e.table.iter().map(String::as_str).collect::<Vec<_>>() == table_path)
        .map_or("", |e| line_indent(text, e.key_span.start()));
    let line = format!("{indent}{key_and_val}{eol}");

    let mut last_content_end = table.body_start;
    let mut pos = table.body_start;
    while pos < table.body_end {
        let (_, le) = line_bounds(text, pos);
        let seg = &text[pos..le];
        if !is_blank_line(seg) {
            last_content_end = le;
        }
        if le <= pos {
            break;
        }
        pos = le;
    }

    if last_content_end == text.len() && !text.ends_with('\n') {
        SpanEdit::insert(last_content_end, format!("{eol}{line}"))
    } else {
        SpanEdit::insert(last_content_end, line)
    }
}

pub(super) fn append_section_edit(text: &str, header: &str, body: &str, eol: &str) -> SpanEdit {
    let mut prefix = String::new();
    if !text.is_empty() {
        if !text.ends_with('\n') {
            prefix.push_str(eol);
        }
        let trimmed = text.trim_end_matches([' ', '\t', '\r', '\n']);
        if !trimmed.is_empty() {
            let tail = &text[trimmed.len()..];
            if tail.matches('\n').count() < 2 {
                prefix.push_str(eol);
            }
        }
    }
    SpanEdit::insert(text.len(), format!("{prefix}[{header}]{eol}{body}"))
}

pub(super) fn insert_after_last_dotted_edit(
    text: &str,
    parsed: &ParsedToml,
    table_scope: &[&str],
    dotted_prefix: &[&str],
    line_content: &str,
    eol: &str,
) -> Option<SpanEdit> {
    let last = parsed.entries.iter().rfind(|e| {
        let e_table: Vec<&str> = e.table.iter().map(String::as_str).collect();
        if e_table != table_scope {
            return false;
        }
        e.key_path.len() > dotted_prefix.len()
            && e.key_path
                .iter()
                .zip(dotted_prefix.iter())
                .all(|(a, b)| a == b)
    })?;
    let indent = line_indent(text, last.key_span.start());
    let (_, le) = line_bounds(text, last.value.span().end());
    let payload = if le == text.len() && !text.ends_with('\n') {
        format!("{eol}{indent}{line_content}{eol}")
    } else {
        format!("{indent}{line_content}{eol}")
    };
    Some(SpanEdit::insert(le, payload))
}

pub(super) fn apply_nwr_scalar(
    text: &str,
    eol: &str,
    key: &str,
    value_lit: Option<&str>,
) -> Result<String, ErrorBody> {
    let parsed = ParsedToml::parse("text policy", text)?;
    let full = ["non_word_rules", key];

    if let Some(eref) = find_entry(&parsed, &full) {
        let kv = kv_in_parsed(&parsed, &eref);
        return match value_lit {
            Some(lit) => {
                let s = kv.value.span();
                apply_edits(text, &[SpanEdit::replace(s.start(), s.end(), lit)])
            }
            None => delete_entry_ref(text, &parsed, &eref),
        };
    }

    let Some(lit) = value_lit else {
        return Ok(text.to_string());
    };

    if let Some(table) = find_std_table(&parsed, &["non_word_rules"]) {
        let edit = insert_into_table_edit(text, &parsed, table, &format!("{key} = {lit}"), eol);
        return apply_edits(text, &[edit]);
    }
    if let Some(eref) = find_entry(&parsed, &["non_word_rules"]) {
        let kv = kv_in_parsed(&parsed, &eref);
        if let ValueSpan::InlineTable {
            open,
            close,
            entries,
        } = &kv.value
        {
            let edit = insert_into_inline_table_edit(
                text,
                *open,
                *close,
                entries,
                &format!("{key} = {lit}"),
            );
            return apply_edits(text, &[edit]);
        }
    }
    if let Some(edit) = insert_after_last_dotted_edit(
        text,
        &parsed,
        &[],
        &["non_word_rules"],
        &format!("non_word_rules.{key} = {lit}"),
        eol,
    ) {
        return apply_edits(text, &[edit]);
    }

    let edit = append_section_edit(text, "non_word_rules", &format!("{key} = {lit}{eol}"), eol);
    apply_edits(text, &[edit])
}

fn decode_string_array(text: &str, elements: &[ArrayItem]) -> Result<Vec<String>, ErrorBody> {
    let mut out = Vec::with_capacity(elements.len());
    for item in elements {
        let ValueSpan::Scalar { span, encoding } = item.value else {
            return Err(refuse("text policy: expected string element in array"));
        };
        out.push(decode_scalar_string("text policy", text, span, encoding)?);
    }
    Ok(out)
}

fn plan_ordered_string_array_edits(
    text: &str,
    eol: &str,
    bounds: (usize, usize),
    elements: &[ArrayItem],
    current: &[String],
    desired: &[String],
    comments: &[Span],
) -> Vec<SpanEdit> {
    let (open, close) = bounds;
    if current == desired {
        return Vec::new();
    }
    let has_comments = has_comment_in_spans(comments, open + 1, close);
    if desired.is_empty() && !has_comments {
        return vec![SpanEdit::replace(open, close + 1, "[]")];
    }

    // Detect whether `desired` preserves relative order of kept elements plus optional tail appends.
    let mut kept_indices = Vec::new();
    let mut remove_indices = BTreeSet::new();
    let mut d_pos = 0usize;
    for (idx, item) in current.iter().enumerate() {
        if d_pos < desired.len() && desired[d_pos] == *item {
            kept_indices.push(idx);
            d_pos += 1;
        } else {
            remove_indices.insert(idx);
        }
    }
    let tail_appends = &desired[d_pos..];

    // If all removals are simple and appends stay at the tail, splice minimally preserving comments.
    if tail_appends.is_empty() && !remove_indices.is_empty() {
        return plan_string_array_edits(
            text,
            eol,
            open,
            close,
            elements,
            current,
            &remove_indices,
            &[],
            comments,
        );
    }
    if !remove_indices.is_empty() || !tail_appends.is_empty() {
        let is_multiline = has_comments || text[open + 1..close].contains('\n');
        // Keep-order tail append on a pure subsequence match.
        let kept_matches_prefix = kept_indices.len() + tail_appends.len() == desired.len()
            && kept_indices
                .iter()
                .zip(desired.iter())
                .all(|(&i, d)| current[i] == *d);
        if kept_matches_prefix && !elements.is_empty() {
            if !is_multiline {
                let first_span = elements[0].value.span();
                let lead_ws = &text[open + 1..first_span.start()];
                let last_el = elements.last().expect("elements non-empty");
                let last_end = last_el
                    .comma_span
                    .map_or(last_el.value.span().end(), |c| c.end());
                let trail_ws = &text[last_end..close];
                let has_trailing = last_el.comma_span.is_some();
                let sep = if elements.len() >= 2 {
                    elements[0].comma_span.map_or(", ".to_string(), |cs| {
                        format!(",{}", &text[cs.end()..elements[1].value.span().start()])
                    })
                } else {
                    ", ".to_string()
                };
                let mut parts: Vec<String> = kept_indices
                    .iter()
                    .map(|&i| {
                        let s = elements[i].value.span();
                        text[s.start()..s.end()].to_string()
                    })
                    .collect();
                parts.extend(tail_appends.iter().map(|s| toml_string(s)));
                let mut rendered = format!("{lead_ws}{}", parts.join(&sep));
                if has_trailing && !parts.is_empty() {
                    rendered.push(',');
                }
                rendered.push_str(trail_ws);
                return vec![SpanEdit::replace(open + 1, close, rendered)];
            }
            // Multiline tail-append (plus optional removals).
            let mut edits = plan_string_array_edits(
                text,
                eol,
                open,
                close,
                elements,
                current,
                &remove_indices,
                &[],
                comments,
            );
            let base_indent = line_indent(text, open);
            let default_indent = format!("{base_indent}  ");
            let item_indent = elements
                .iter()
                .find_map(|el| {
                    let s = el.value.span().start();
                    let (ls, _) = line_bounds(text, s);
                    is_horizontal_ws(&text[ls..s]).then_some(&text[ls..s])
                })
                .unwrap_or(&default_indent);
            let block: String = tail_appends
                .iter()
                .map(|s| format!("{item_indent}{},{eol}", toml_string(s)))
                .collect();
            let (cls, _) = line_bounds(text, close);
            if let Some(&last_idx) = kept_indices.last() {
                let last = &elements[last_idx];
                let last_end_pos = last.value.span().end();
                let comma_was_removed = edits.iter().any(|e| {
                    e.start == last_end_pos && e.end > last_end_pos && e.replacement.is_empty()
                });
                if last.comma_span.is_none() || comma_was_removed {
                    edits.push(SpanEdit::insert(last_end_pos, ","));
                }
                let last_end = last.comma_span.map_or(last_end_pos, |c| c.end());
                let (_, lle) = line_bounds(text, last_end);
                if close < lle {
                    edits.push(SpanEdit::insert(
                        close,
                        format!("{eol}{block}{base_indent}"),
                    ));
                } else {
                    let (ins_at, ins_txt) = if has_comments && is_horizontal_ws(&text[cls..close]) {
                        (cls, block)
                    } else {
                        (lle, block)
                    };
                    edits.push(SpanEdit::insert(ins_at, ins_txt));
                }
            } else if is_horizontal_ws(&text[cls..close]) {
                edits.push(SpanEdit::insert(cls, block));
            } else {
                edits.push(SpanEdit::insert(
                    close,
                    format!("{eol}{block}{base_indent}"),
                ));
            }
            return edits;
        }
    }

    // Reorder fallback: preserve any standalone comment lines above the reordered values.
    let inner = &text[open + 1..close];
    if !has_comments && !inner.contains('\n') {
        return vec![SpanEdit::replace(
            open,
            close + 1,
            format_string_array(desired),
        )];
    }
    let base_indent = line_indent(text, open);
    let item_indent = format!("{base_indent}  ");
    let mut rendered = format!("[{eol}");
    for line in inner.lines() {
        if is_comment_only_line(line) {
            rendered.push_str(line);
            rendered.push_str(eol);
        }
    }
    for s in desired {
        rendered.push_str(&item_indent);
        rendered.push_str(&toml_string(s));
        rendered.push(',');
        rendered.push_str(eol);
    }
    rendered.push_str(base_indent);
    rendered.push(']');
    vec![SpanEdit::replace(open, close + 1, rendered)]
}

pub(super) fn has_comment_in_spans(comments: &[Span], start: usize, end: usize) -> bool {
    comments
        .iter()
        .any(|c| c.start() >= start && c.end() <= end)
}

pub(super) fn write_string_array_subkey(
    text: &str,
    eol: &str,
    container: &[&str],
    subkey: &str,
    desired: Option<&[String]>,
) -> Result<String, ErrorBody> {
    let parsed = ParsedToml::parse("text policy", text)?;
    let mut full = container.to_vec();
    full.push(subkey);

    if let Some(eref) = find_entry(&parsed, &full) {
        let kv = kv_in_parsed(&parsed, &eref);
        let Some(values) = desired else {
            return delete_entry_ref(text, &parsed, &eref);
        };
        let ValueSpan::Array {
            open,
            close,
            elements,
        } = &kv.value
        else {
            return apply_edits(
                text,
                &[SpanEdit::replace(
                    kv.value.span().start(),
                    kv.value.span().end(),
                    format_string_array(values),
                )],
            );
        };
        let current = decode_string_array(text, elements)?;
        let edits = plan_ordered_string_array_edits(
            text,
            eol,
            (*open, *close),
            elements,
            &current,
            values,
            &parsed.comments,
        );
        return apply_edits(text, &edits);
    }

    let Some(values) = desired else {
        return Ok(text.to_string());
    };
    let arr_lit = format_string_array(values);
    insert_subkey_in_container(text, eol, container, subkey, &arr_lit)
}

pub(super) fn insert_subkey_in_container(
    text: &str,
    eol: &str,
    container: &[&str],
    subkey: &str,
    val_lit: &str,
) -> Result<String, ErrorBody> {
    let parsed = ParsedToml::parse("text policy", text)?;
    let kv_text = format!("{subkey} = {val_lit}");

    if let Some(table) = find_std_table(&parsed, container) {
        let edit = insert_into_table_edit(text, &parsed, table, &kv_text, eol);
        return apply_edits(text, &[edit]);
    }
    if let Some(eref) = find_entry(&parsed, container) {
        let kv = kv_in_parsed(&parsed, &eref);
        if let ValueSpan::InlineTable {
            open,
            close,
            entries,
        } = &kv.value
        {
            let edit = insert_into_inline_table_edit(text, *open, *close, entries, &kv_text);
            return apply_edits(text, &[edit]);
        }
    }
    // Dotted sibling at top level.
    if let Some(edit) = insert_after_last_dotted_edit(
        text,
        &parsed,
        &[],
        container,
        &format!("{}.{subkey} = {val_lit}", container.join(".")),
        eol,
    ) {
        return apply_edits(text, &[edit]);
    }
    // Dotted sibling inside parent `[section]`.
    if container.len() == 2 {
        let parent = &container[..1];
        let child = &container[1..2];
        if let Some(edit) = insert_after_last_dotted_edit(
            text,
            &parsed,
            parent,
            child,
            &format!("{}.{subkey} = {val_lit}", child[0]),
            eol,
        ) {
            return apply_edits(text, &[edit]);
        }
        // Parent itself is an inline table: cannot reopen with `[parent.child]`.
        if let Some(parent_ref) = find_entry(&parsed, parent) {
            let pkv = kv_in_parsed(&parsed, &parent_ref);
            if let ValueSpan::InlineTable {
                open,
                close,
                entries,
            } = &pkv.value
            {
                let nested = format!("{} = {{ {kv_text} }}", container[1]);
                let edit = insert_into_inline_table_edit(text, *open, *close, entries, &nested);
                return apply_edits(text, &[edit]);
            }
        }
    }

    let edit = append_section_edit(text, &container.join("."), &format!("{kv_text}{eol}"), eol);
    apply_edits(text, &[edit])
}

pub(super) fn apply_list_field(
    text: &str,
    eol: &str,
    field: PolicyListField,
    desired: Option<&ListDelta>,
) -> Result<String, ErrorBody> {
    let (section, key) = field.path();
    let container = [section, key];

    let Some(target) = desired else {
        let mut cur = text.to_string();
        for sub in ["add", "remove", "replace"] {
            let parsed = ParsedToml::parse("text policy", &cur)?;
            if let Some(eref) = find_entry(&parsed, &[section, key, sub]) {
                cur = delete_entry_ref(&cur, &parsed, &eref)?;
            }
        }
        let parsed = ParsedToml::parse("text policy", &cur)?;
        if let Some(eref) = find_entry(&parsed, &container) {
            cur = delete_entry_ref(&cur, &parsed, &eref)?;
        }
        cur = cleanup_empty_table(&cur, &container)?;
        cur = cleanup_empty_table(&cur, &[section])?;
        return Ok(cur);
    };

    let parsed = ParsedToml::parse("text policy", text)?;
    let existing_direct = find_entry(&parsed, &container);
    let is_full_array = existing_direct
        .as_ref()
        .is_some_and(|eref| matches!(kv_in_parsed(&parsed, eref).value, ValueSpan::Array { .. }));

    match target {
        ListDelta::Replace(values) => {
            if is_full_array {
                let eref = existing_direct.expect("checked");
                let kv = kv_in_parsed(&parsed, &eref);
                let ValueSpan::Array {
                    open,
                    close,
                    elements,
                } = &kv.value
                else {
                    unreachable!();
                };
                let current = decode_string_array(text, elements)?;
                let edits = plan_ordered_string_array_edits(
                    text,
                    eol,
                    (*open, *close),
                    elements,
                    &current,
                    values,
                    &parsed.comments,
                );
                return apply_edits(text, &edits);
            }
            let mut cur = text.to_string();
            for sub in ["add", "remove"] {
                cur = write_string_array_subkey(&cur, eol, &container, sub, None)?;
            }
            write_string_array_subkey(&cur, eol, &container, "replace", Some(values))
        }
        ListDelta::Modify { add, remove } => {
            let mut cur = text.to_string();
            if is_full_array {
                let p = ParsedToml::parse("text policy", &cur)?;
                if let Some(eref) = find_entry(&p, &container) {
                    cur = delete_entry_ref(&cur, &p, &eref)?;
                }
            }
            cur = write_string_array_subkey(&cur, eol, &container, "replace", None)?;
            let add_opt = (!add.is_empty()).then_some(add.as_slice());
            let rem_opt = (!remove.is_empty()).then_some(remove.as_slice());
            cur = write_string_array_subkey(&cur, eol, &container, "add", add_opt)?;
            write_string_array_subkey(&cur, eol, &container, "remove", rem_opt)
        }
    }
}
