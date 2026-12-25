//! Equivalence-rule array-of-tables and inline-array splicers for `text_policy::patch`.

use std::collections::BTreeSet;

use crate::envelope::ErrorBody;
use crate::toml_patch::{
    apply_edits, decode_scalar_string, line_bounds, line_indent, plan_string_array_edits,
    ArrayItem, KeyValue, ParsedToml, SpanEdit, ValueSpan,
};
use crate::word_lists::toml_string;

use super::super::{EquivalenceRule, EquivalencesDelta};
use super::patch_splice::{
    append_section_edit, cleanup_empty_table, delete_entry_line_span, delete_entry_ref,
    delete_inline_entry_edits, find_entry, find_std_table, format_inline_rule, format_rule_array,
    format_rule_kv_lines, has_comment_in_spans, insert_after_last_dotted_edit,
    insert_into_inline_table_edit, insert_into_table_edit, insert_subkey_in_container,
    is_blank_line, is_comment_only_line, is_horizontal_ws, kv_in_parsed, write_string_array_subkey,
};
use super::refuse;

fn decode_rule_from_entries(
    text: &str,
    entries: &[KeyValue],
) -> Result<EquivalenceRule, ErrorBody> {
    let mut id = None;
    let mut from = None;
    let mut to = None;
    let mut note = None;
    for kv in entries {
        let Some(k) = kv.key_path.first().map(String::as_str) else {
            continue;
        };
        let ValueSpan::Scalar { span, encoding } = kv.value else {
            return Err(refuse("text policy: equivalence field must be a string"));
        };
        let val = decode_scalar_string("text policy", text, span, encoding)?;
        match k {
            "id" => id = Some(val),
            "from" => from = Some(val),
            "to" => to = Some(val),
            "note" => note = Some(val),
            _ => {}
        }
    }
    Ok(EquivalenceRule {
        id: id.ok_or_else(|| refuse("text policy: equivalence is missing \"id\""))?,
        from: from.ok_or_else(|| refuse("text policy: equivalence is missing \"from\""))?,
        to: to.ok_or_else(|| refuse("text policy: equivalence is missing \"to\""))?,
        note,
    })
}

fn update_rule_kv_edits(
    text: &str,
    parsed: &ParsedToml,
    entries: &[KeyValue],
    old_rule: &EquivalenceRule,
    new_rule: &EquivalenceRule,
    inline_bounds: Option<(usize, usize)>,
    eol: &str,
) -> Vec<SpanEdit> {
    let mut edits = Vec::new();
    for (field, old_v, new_v) in [
        ("id", Some(old_rule.id.as_str()), Some(new_rule.id.as_str())),
        (
            "from",
            Some(old_rule.from.as_str()),
            Some(new_rule.from.as_str()),
        ),
        ("to", Some(old_rule.to.as_str()), Some(new_rule.to.as_str())),
        ("note", old_rule.note.as_deref(), new_rule.note.as_deref()),
    ] {
        if old_v == new_v {
            continue;
        }
        let existing_idx = entries
            .iter()
            .position(|e| e.key_path.len() == 1 && e.key_path[0] == field);
        match (existing_idx, new_v) {
            (Some(idx), Some(val)) => {
                let s = entries[idx].value.span();
                edits.push(SpanEdit::replace(s.start(), s.end(), toml_string(val)));
            }
            (Some(idx), None) => {
                if inline_bounds.is_some() {
                    edits.extend(delete_inline_entry_edits(parsed, entries, idx));
                } else {
                    edits.push(delete_entry_line_span(text, &entries[idx]));
                }
            }
            (None, Some(val)) => {
                let kv_txt = format!("{field} = {}", toml_string(val));
                if let Some((open, close)) = inline_bounds {
                    edits.push(insert_into_inline_table_edit(
                        text, open, close, entries, &kv_txt,
                    ));
                } else if let Some(last) = entries.last() {
                    let indent = line_indent(text, last.key_span.start());
                    let (_, le) = line_bounds(text, last.value.span().end());
                    let payload = if le == text.len() && !text.ends_with('\n') {
                        format!("{eol}{indent}{kv_txt}{eol}")
                    } else {
                        format!("{indent}{kv_txt}{eol}")
                    };
                    edits.push(SpanEdit::insert(le, payload));
                }
            }
            (None, None) => {}
        }
    }
    edits
}

fn find_array_table_blocks(
    text: &str,
    parsed: &ParsedToml,
    path: &[&str],
) -> Vec<(usize, usize, usize, usize, Vec<KeyValue>)> {
    let mut blocks = Vec::new();
    for (ti, t) in parsed.tables.iter().enumerate() {
        if !t.is_array_table || t.path.iter().map(String::as_str).collect::<Vec<_>>() != path {
            continue;
        }
        let start = line_bounds(text, t.open).0;
        let mut keep = t.body_end;
        while keep > t.body_start {
            let prev_start = line_bounds(text, keep - 1).0;
            if is_blank_line(&text[prev_start..keep]) {
                keep = prev_start;
            } else {
                break;
            }
        }
        // Keep standalone comments immediately preceding a following header attached to that header.
        if ti + 1 < parsed.tables.len() {
            let mut c = keep;
            while c > t.body_start {
                let prev_start = line_bounds(text, c - 1).0;
                if is_comment_only_line(&text[prev_start..c]) {
                    c = prev_start;
                } else {
                    break;
                }
            }
            if c < keep {
                while c > t.body_start {
                    let prev_start = line_bounds(text, c - 1).0;
                    if is_blank_line(&text[prev_start..c]) {
                        c = prev_start;
                    } else {
                        break;
                    }
                }
                keep = c;
            }
        }
        let kvs: Vec<KeyValue> = parsed
            .entries
            .iter()
            .filter(|e| e.key_span.start() >= t.body_start && e.key_span.end() <= t.body_end)
            .cloned()
            .collect();
        blocks.push((start, t.body_start, t.body_end, keep, kvs));
    }
    blocks
}

fn delete_range_tidy_blank(
    text: &str,
    parsed: &ParsedToml,
    start: usize,
    body_start: usize,
    end: usize,
    eol: &str,
) -> SpanEdit {
    if let Some(c) = parsed
        .comments
        .iter()
        .find(|c| c.start() >= start && c.end() <= body_start)
    {
        let (_, cle) = line_bounds(text, c.start());
        let comment = text[c.start()..cle].trim_end();
        return SpanEdit::replace(start, end, format!("{comment}{eol}"));
    }
    let mut ds = start;
    let mut de = end;
    if ds > 0 && de < text.len() {
        let prev_start = line_bounds(text, ds - 1).0;
        let (_, next_end) = line_bounds(text, de);
        if is_blank_line(&text[prev_start..ds]) && is_blank_line(&text[de..next_end]) {
            de = next_end;
        }
    } else if de == text.len() && ds > 0 {
        let prev_start = line_bounds(text, ds - 1).0;
        if is_blank_line(&text[prev_start..ds]) {
            ds = prev_start;
        }
    }
    SpanEdit::delete(ds, de)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum EmptyArrayTarget {
    Delete,
    FullEquivalences,
    ReplaceSubkey,
}

fn rewrite_equiv_array_tables(
    text: &str,
    eol: &str,
    path: &[&str],
    desired: &[EquivalenceRule],
    empty_as: EmptyArrayTarget,
) -> Result<String, ErrorBody> {
    let parsed = ParsedToml::parse("text policy", text)?;
    let blocks = find_array_table_blocks(text, &parsed, path);
    if blocks.is_empty() {
        return Ok(text.to_string());
    }
    let mut current = Vec::with_capacity(blocks.len());
    for (_, _, _, _, kvs) in &blocks {
        current.push(decode_rule_from_entries(text, kvs)?);
    }
    if current == desired {
        return Ok(text.to_string());
    }

    if desired.is_empty() {
        // Delete all blocks back-to-front.
        let mut cur = text.to_string();
        for &(start, body_start, _, keep, _) in blocks.iter().rev() {
            let p = ParsedToml::parse("text policy", &cur)?;
            cur = apply_edits(
                &cur,
                &[delete_range_tidy_blank(
                    &cur, &p, start, body_start, keep, eol,
                )],
            )?;
        }
        match empty_as {
            EmptyArrayTarget::FullEquivalences => {
                let p = ParsedToml::parse("text policy", &cur)?;
                if let Some(norm_table) = find_std_table(&p, &["normalization"]) {
                    let edit =
                        insert_into_table_edit(&cur, &p, norm_table, "equivalences = []", eol);
                    return apply_edits(&cur, &[edit]);
                }
                if let Some(edit) = insert_after_last_dotted_edit(
                    &cur,
                    &p,
                    &[],
                    &["normalization"],
                    "normalization.equivalences = []",
                    eol,
                ) {
                    return apply_edits(&cur, &[edit]);
                }
                let edit = append_section_edit(
                    &cur,
                    "normalization",
                    &format!("equivalences = []{eol}"),
                    eol,
                );
                return apply_edits(&cur, &[edit]);
            }
            EmptyArrayTarget::ReplaceSubkey => {
                return insert_subkey_in_container(
                    &cur,
                    eol,
                    &["normalization", "equivalences"],
                    "replace",
                    "[]",
                );
            }
            EmptyArrayTarget::Delete => return Ok(cur),
        }
    }

    // Update matching rules in place, remove dropped blocks, append added rules after the last block.
    let desired_ids: BTreeSet<&str> = desired.iter().map(|r| r.id.as_str()).collect();
    let current_ids: BTreeSet<&str> = current.iter().map(|r| r.id.as_str()).collect();
    let mut cur = text.to_string();

    // Update or remove existing blocks back-to-front so earlier offsets stay stable.
    for (idx, (start, body_start, _, keep, kvs)) in blocks.iter().enumerate().rev() {
        let old_rule = &current[idx];
        if !desired_ids.contains(old_rule.id.as_str()) {
            let p = ParsedToml::parse("text policy", &cur)?;
            cur = apply_edits(
                &cur,
                &[delete_range_tidy_blank(
                    &cur,
                    &p,
                    *start,
                    *body_start,
                    *keep,
                    eol,
                )],
            )?;
            continue;
        }
        let new_rule = desired
            .iter()
            .find(|r| r.id == old_rule.id)
            .expect("checked in desired_ids");
        if new_rule != old_rule {
            let p = ParsedToml::parse("text policy", &cur)?;
            let edits = update_rule_kv_edits(&cur, &p, kvs, old_rule, new_rule, None, eol);
            cur = apply_edits(&cur, &edits)?;
        }
    }

    // Append any newly added rules after the last remaining block of this array-of-tables.
    let additions: Vec<&EquivalenceRule> = desired
        .iter()
        .filter(|r| !current_ids.contains(r.id.as_str()))
        .collect();
    if !additions.is_empty() {
        let p = ParsedToml::parse("text policy", &cur)?;
        let header = path.join(".");
        let mut snippet = String::new();
        for rule in additions {
            snippet.push_str(&format!(
                "{eol}[[{header}]]{eol}{}",
                format_rule_kv_lines(rule, "", eol)
            ));
        }
        let rem_blocks = find_array_table_blocks(&cur, &p, path);
        let ins_at = rem_blocks
            .last()
            .map_or(cur.len(), |(_, _, _, keep, _)| *keep);
        let payload = if ins_at == cur.len() && !cur.ends_with('\n') {
            format!("{eol}{snippet}")
        } else {
            snippet
        };
        cur = apply_edits(&cur, &[SpanEdit::insert(ins_at, payload)])?;
    }

    Ok(cur)
}

fn rewrite_inline_rule_array(
    text: &str,
    eol: &str,
    parsed: &ParsedToml,
    open: usize,
    close: usize,
    elements: &[ArrayItem],
    desired: &[EquivalenceRule],
) -> Result<String, ErrorBody> {
    let mut current = Vec::with_capacity(elements.len());
    for item in elements {
        let ValueSpan::InlineTable { entries, .. } = &item.value else {
            return Err(refuse(
                "text policy: \"normalization.equivalences\" entries must be rule tables",
            ));
        };
        current.push(decode_rule_from_entries(text, entries)?);
    }
    if current == desired {
        return Ok(text.to_string());
    }
    let has_comments = has_comment_in_spans(&parsed.comments, open + 1, close);
    if desired.is_empty() && !has_comments {
        return apply_edits(text, &[SpanEdit::replace(open, close + 1, "[]")]);
    }

    // Check subsequence match by `id` for surgical in-place update/remove/tail-append.
    let mut edits = Vec::new();
    let mut remove_indices = BTreeSet::new();
    let mut kept_pairs: Vec<(usize, &EquivalenceRule)> = Vec::new();
    let mut d_pos = 0usize;
    for (idx, old_rule) in current.iter().enumerate() {
        if d_pos < desired.len() && desired[d_pos].id == old_rule.id {
            kept_pairs.push((idx, &desired[d_pos]));
            d_pos += 1;
        } else {
            remove_indices.insert(idx);
        }
    }
    let additions = &desired[d_pos..];
    let is_simple_delta = kept_pairs.len() + additions.len() == desired.len();
    let is_multiline = has_comments || text[open + 1..close].contains('\n');
    if is_simple_delta && !elements.is_empty() && !is_multiline {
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
        let mut parts: Vec<String> = Vec::with_capacity(kept_pairs.len() + additions.len());
        for &(idx, new_rule) in &kept_pairs {
            let el_span = elements[idx].value.span();
            let old_rule = &current[idx];
            if new_rule == old_rule {
                parts.push(text[el_span.start()..el_span.end()].to_string());
            } else {
                let ValueSpan::InlineTable {
                    open: ro,
                    close: rc,
                    entries,
                } = &elements[idx].value
                else {
                    unreachable!();
                };
                let raw_edits = update_rule_kv_edits(
                    text,
                    parsed,
                    entries,
                    old_rule,
                    new_rule,
                    Some((*ro, *rc)),
                    eol,
                );
                let base = el_span.start();
                let shifted: Vec<SpanEdit> = raw_edits
                    .into_iter()
                    .map(|e| SpanEdit::replace(e.start - base, e.end - base, e.replacement))
                    .collect();
                parts.push(apply_edits(&text[base..el_span.end()], &shifted)?);
            }
        }
        parts.extend(additions.iter().map(format_inline_rule));
        let mut rendered = format!("{lead_ws}{}", parts.join(&sep));
        if has_trailing && !parts.is_empty() {
            rendered.push(',');
        }
        rendered.push_str(trail_ws);
        return apply_edits(text, &[SpanEdit::replace(open + 1, close, rendered)]);
    }
    if is_simple_delta && !elements.is_empty() {
        // Apply field-level updates to kept inline rules.
        for &(idx, new_rule) in &kept_pairs {
            let old_rule = &current[idx];
            if new_rule != old_rule {
                let ValueSpan::InlineTable {
                    open: ro,
                    close: rc,
                    entries,
                } = &elements[idx].value
                else {
                    unreachable!();
                };
                edits.extend(update_rule_kv_edits(
                    text,
                    parsed,
                    entries,
                    old_rule,
                    new_rule,
                    Some((*ro, *rc)),
                    eol,
                ));
            }
        }
        // Apply removals via `plan_string_array_edits`.
        if !remove_indices.is_empty() {
            let dummy_keys: Vec<String> = current.iter().map(|r| r.id.clone()).collect();
            edits.extend(plan_string_array_edits(
                text,
                eol,
                open,
                close,
                elements,
                &dummy_keys,
                &remove_indices,
                &[],
                &parsed.comments,
            ));
        }
        // Apply multiline tail appends.
        if !additions.is_empty() {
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
            let block: String = additions
                .iter()
                .map(|r| format!("{item_indent}{},{eol}", format_inline_rule(r)))
                .collect();
            let (cls, _) = line_bounds(text, close);
            if let Some(&(last_idx, _)) = kept_pairs.last() {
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
                } else if has_comments && is_horizontal_ws(&text[cls..close]) {
                    edits.push(SpanEdit::insert(cls, block));
                } else {
                    edits.push(SpanEdit::insert(lle, block));
                }
            } else if is_horizontal_ws(&text[cls..close]) {
                edits.push(SpanEdit::insert(cls, block));
            } else {
                edits.push(SpanEdit::insert(
                    close,
                    format!("{eol}{block}{base_indent}"),
                ));
            }
        }
        return apply_edits(text, &edits);
    }

    let base_indent = line_indent(text, open);
    let mut rendered = format_rule_array(desired, base_indent, eol);
    if has_comments {
        let mut with_comments = format!("[{eol}");
        for line in text[open + 1..close].lines() {
            if is_comment_only_line(line) {
                with_comments.push_str(line);
                with_comments.push_str(eol);
            }
        }
        for rule in desired {
            with_comments.push_str(&format!(
                "{base_indent}  {},{eol}",
                format_inline_rule(rule)
            ));
        }
        with_comments.push_str(&format!("{base_indent}]"));
        rendered = with_comments;
    }
    apply_edits(text, &[SpanEdit::replace(open, close + 1, rendered)])
}

fn write_equiv_rule_subkey(
    text: &str,
    eol: &str,
    subkey: &str,
    desired: Option<&[EquivalenceRule]>,
) -> Result<String, ErrorBody> {
    let parsed = ParsedToml::parse("text policy", text)?;
    let arr_table_path = ["normalization", "equivalences", subkey];
    let has_sub_tables = !find_array_table_blocks(text, &parsed, &arr_table_path).is_empty();
    if has_sub_tables {
        let target_rules = desired.unwrap_or(&[]);
        let empty_as = if subkey == "replace" && desired.is_some() {
            EmptyArrayTarget::ReplaceSubkey
        } else {
            EmptyArrayTarget::Delete
        };
        return rewrite_equiv_array_tables(text, eol, &arr_table_path, target_rules, empty_as);
    }

    let container = ["normalization", "equivalences"];
    let full = ["normalization", "equivalences", subkey];
    if let Some(eref) = find_entry(&parsed, &full) {
        let kv = kv_in_parsed(&parsed, &eref);
        let Some(rules) = desired else {
            return delete_entry_ref(text, &parsed, &eref);
        };
        let ValueSpan::Array {
            open,
            close,
            elements,
        } = &kv.value
        else {
            let indent = line_indent(text, kv.key_span.start());
            return apply_edits(
                text,
                &[SpanEdit::replace(
                    kv.value.span().start(),
                    kv.value.span().end(),
                    format_rule_array(rules, indent, eol),
                )],
            );
        };
        return rewrite_inline_rule_array(text, eol, &parsed, *open, *close, elements, rules);
    }

    let Some(rules) = desired else {
        return Ok(text.to_string());
    };
    let arr_lit = format_rule_array(rules, "", eol);
    insert_subkey_in_container(text, eol, &container, subkey, &arr_lit)
}

pub(super) fn apply_equivalences_field(
    text: &str,
    eol: &str,
    desired: Option<&EquivalencesDelta>,
) -> Result<String, ErrorBody> {
    let eq_path = ["normalization", "equivalences"];
    let add_path = ["normalization", "equivalences", "add"];
    let rep_path = ["normalization", "equivalences", "replace"];

    let Some(target) = desired else {
        let mut cur = text.to_string();
        for p in [eq_path.as_slice(), add_path.as_slice(), rep_path.as_slice()] {
            cur = rewrite_equiv_array_tables(&cur, eol, p, &[], EmptyArrayTarget::Delete)?;
        }
        cur = write_string_array_subkey(&cur, eol, &eq_path, "remove", None)?;
        cur = write_equiv_rule_subkey(&cur, eol, "add", None)?;
        cur = write_equiv_rule_subkey(&cur, eol, "replace", None)?;
        let p = ParsedToml::parse("text policy", &cur)?;
        if let Some(eref) = find_entry(&p, &eq_path) {
            cur = delete_entry_ref(&cur, &p, &eref)?;
        }
        cur = cleanup_empty_table(&cur, &eq_path)?;
        cur = cleanup_empty_table(&cur, &["normalization"])?;
        return Ok(cur);
    };

    let parsed = ParsedToml::parse("text policy", text)?;
    let has_full_tables = !find_array_table_blocks(text, &parsed, &eq_path).is_empty();
    let existing_direct = find_entry(&parsed, &eq_path);
    let is_full_array = existing_direct
        .as_ref()
        .is_some_and(|eref| matches!(kv_in_parsed(&parsed, eref).value, ValueSpan::Array { .. }));

    match target {
        EquivalencesDelta::Replace(rules) => {
            if has_full_tables {
                return rewrite_equiv_array_tables(
                    text,
                    eol,
                    &eq_path,
                    rules,
                    EmptyArrayTarget::FullEquivalences,
                );
            }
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
                return rewrite_inline_rule_array(
                    text, eol, &parsed, *open, *close, elements, rules,
                );
            }
            let mut cur = text.to_string();
            cur = write_equiv_rule_subkey(&cur, eol, "add", None)?;
            cur = write_string_array_subkey(&cur, eol, &eq_path, "remove", None)?;
            write_equiv_rule_subkey(&cur, eol, "replace", Some(rules))
        }
        EquivalencesDelta::Modify { add, remove } => {
            let mut cur = text.to_string();
            if has_full_tables {
                cur =
                    rewrite_equiv_array_tables(&cur, eol, &eq_path, &[], EmptyArrayTarget::Delete)?;
            } else if is_full_array {
                let p = ParsedToml::parse("text policy", &cur)?;
                if let Some(eref) = find_entry(&p, &eq_path) {
                    cur = delete_entry_ref(&cur, &p, &eref)?;
                }
            }
            cur = write_equiv_rule_subkey(&cur, eol, "replace", None)?;
            let add_opt = (!add.is_empty()).then_some(add.as_slice());
            let rem_opt = (!remove.is_empty()).then_some(remove.as_slice());
            cur = write_equiv_rule_subkey(&cur, eol, "add", add_opt)?;
            write_string_array_subkey(&cur, eol, &eq_path, "remove", rem_opt)
        }
    }
}
