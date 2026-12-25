//! Strict `pangloss-text-policy/v1` TOML parser and validator backed by `toml_parser`.

use toml_parser::decoder::Encoding;
use toml_parser::parser::{Event, EventKind};
use toml_parser::Raw;

use crate::envelope::ErrorBody;
use crate::toml_doc::{key_text, lex_and_parse};

use super::parse_values::{
    check_equivalence_uniqueness, concat_parts, decode_scalar, err_dup_key, err_field,
    err_unknown_key, expect_bool, expect_rule_list, expect_str, expect_str_list, fail_msg,
    fail_parts, line_col, refuse_parts, Frame, InlineKind, ListElemKind, ListParts, PartialRule,
    Section, State, Val, WHAT,
};
pub(crate) use super::parse_values::{error_body_to_validation, ValidationParse};
use super::{
    EquivalencesDelta, ListDelta, NonWordRulesDelta, PolicyCasePolicy, TextPolicyDelta,
    TextPolicyValidationError, UnicodeNormalizationPolicy, MAX_EQUIVALENCES, MAX_TEXT_POLICY_BYTES,
    TEXT_POLICY_FORMAT,
};

#[inline(never)]
fn resolve_section(
    section: Section,
    raw_key: &str,
    at: usize,
    text: &str,
) -> Result<(Section, String, String), ErrorBody> {
    if matches!(
        section,
        Section::NormEquivArray | Section::NormEquivAddArray | Section::NormEquivReplaceArray
    ) {
        if raw_key.contains('.') {
            return Err(fail_msg(
                text,
                at,
                "unexpected dotted key inside array table",
            ));
        }
        return Ok((section, raw_key.to_string(), raw_key.to_string()));
    }
    let prefix = section.name();
    let full = if prefix.is_empty() {
        raw_key.to_string()
    } else {
        concat_parts(&[prefix, ".", raw_key])
    };
    if let Some((sec, k)) = full.rsplit_once('.') {
        let Some((target, _)) = Section::from_table(sec) else {
            return Err(fail_parts(text, at, &["unknown key \"", &full, "\""]));
        };
        let key = k.to_string();
        Ok((target, key, full))
    } else {
        Ok((Section::Root, full.clone(), full))
    }
}

#[inline(never)]
fn check_no_ws_tag(text: &str, s: &str, at: usize, field: &str) -> Result<(), ErrorBody> {
    if s.trim().is_empty() || s != s.trim() || s.chars().any(char::is_whitespace) {
        return Err(fail_parts(
            text,
            at,
            &["\"", field, "\" must be a non-empty tag with no whitespace"],
        ));
    }
    Ok(())
}

#[inline(never)]
fn mark_key_seen(
    state: &mut State,
    bit: u8,
    full_key: &str,
    at: usize,
    text: &str,
) -> Result<bool, ErrorBody> {
    let mask = 1u32 << bit;
    if state.seen_keys & mask != 0 {
        state.record(err_dup_key(text, at, full_key), Some(full_key.to_string()))?;
        return Ok(false);
    }
    state.seen_keys |= mask;
    Ok(true)
}

#[inline(never)]
fn apply_list_delta_val(
    parts: &mut ListParts,
    val: Val,
    val_at: usize,
    text: &str,
    field: &str,
    elem_kind: ListElemKind,
    errors: &mut Option<&mut Vec<TextPolicyValidationError>>,
) -> Result<(), ErrorBody> {
    match val {
        Val::Array(items) => {
            let list = expect_str_list(text, items, val_at, field, elem_kind, errors)?;
            parts.set(text, 2, list, val_at)?;
        }
        Val::Inline(InlineKind::Delta {
            add,
            remove,
            replace,
            ..
        }) => {
            for (kind, opt) in [(0u8, add), (1u8, remove), (2u8, replace)] {
                if let Some((items, iat)) = opt {
                    let list = expect_str_list(text, items, iat, field, elem_kind, errors)?;
                    if let Err(err) = parts.set(text, kind, list, iat) {
                        if let Some(errs) = errors.as_deref_mut() {
                            errs.push(error_body_to_validation(err, Some(field.to_string())));
                        } else {
                            return Err(err);
                        }
                    }
                }
            }
        }
        _ => {
            return Err(err_field(
                text,
                val_at,
                field,
                "must be an array or delta table",
            ))
        }
    }
    Ok(())
}

fn apply_list_delta_key(
    state: &mut State,
    target: Section,
    key: &str,
    full_key: &str,
    val: Val,
    at: (usize, usize),
    text: &str,
) -> Result<(), ErrorBody> {
    let (key_at, val_at) = at;
    let (kind, bit_off) = match key {
        "add" => (0u8, 0u8),
        "remove" => (1u8, 1u8),
        "replace" => (2u8, 2u8),
        _ => return Err(err_unknown_key(text, key_at, full_key)),
    };
    let (field, base_bit, elem_kind) = match target {
        Section::SegJoiners => ("segmentation.joiners", 11u8, ListElemKind::SingleScalar),
        Section::SegEdgeChars => (
            "segmentation.strippable_edge_chars",
            14u8,
            ListElemKind::SingleScalar,
        ),
        _ => ("contact_languages.ordered", 17u8, ListElemKind::NonWsTag),
    };
    if !mark_key_seen(state, base_bit + bit_off, full_key, key_at, text)? {
        return Ok(());
    }
    let Val::Array(items) = val else {
        return Err(err_field(text, val_at, full_key, "must be an array"));
    };
    let mut errs = state.collect.then_some(&mut state.errors);
    let list = expect_str_list(text, items, val_at, full_key, elem_kind, &mut errs)?;
    let parts = match target {
        Section::SegJoiners => &mut state.joiners_parts,
        Section::SegEdgeChars => &mut state.edge_parts,
        _ => &mut state.contact_parts,
    };
    if (parts.replace.is_some() && kind != 2)
        || (kind == 2 && (parts.add.is_some() || parts.remove.is_some()))
    {
        return Err(err_field(
            text,
            val_at,
            field,
            "cannot combine \"replace\" with \"add\" or \"remove\"",
        ));
    }
    parts.set(text, kind, list, val_at)
}

fn nwr_bool_slot<'a>(
    nwr: &'a mut NonWordRulesDelta,
    key: &str,
) -> Option<(&'a mut Option<bool>, u16)> {
    Some(match key {
        "no_letter" => (&mut nwr.no_letter, 1),
        "urls" => (&mut nwr.urls, 2),
        "emails" => (&mut nwr.emails, 4),
        "mentions" => (&mut nwr.mentions, 8),
        "hashtags" => (&mut nwr.hashtags, 16),
        "paths_and_dates" => (&mut nwr.paths_and_dates, 32),
        "all_caps" => (&mut nwr.all_caps, 64),
        "camel_case" => (&mut nwr.camel_case, 128),
        "snake_case" => (&mut nwr.snake_case, 256),
        "digit_mixed" => (&mut nwr.digit_mixed, 512),
        "emoji_mixed" => (&mut nwr.emoji_mixed, 1024),
        _ => return None,
    })
}

#[inline(never)]
fn set_equiv_delta(
    state: &mut State,
    add: Option<(Vec<(Val, usize)>, usize)>,
    remove: Option<(Vec<(Val, usize)>, usize)>,
    replace: Option<(Vec<(Val, usize)>, usize)>,
    text: &str,
) -> Result<(), ErrorBody> {
    if let Some((items, iat)) = replace {
        let mut errs = state.collect.then_some(&mut state.errors);
        state.equiv_replace = expect_rule_list(
            text,
            items,
            iat,
            "normalization.equivalences.replace",
            &mut errs,
        )?;
        state.equiv_seen |= 4;
    }
    if let Some((items, iat)) = add {
        let mut errs = state.collect.then_some(&mut state.errors);
        state.equiv_add = expect_rule_list(
            text,
            items,
            iat,
            "normalization.equivalences.add",
            &mut errs,
        )?;
        state.equiv_seen |= 1;
    }
    if let Some((items, iat)) = remove {
        let mut errs = state.collect.then_some(&mut state.errors);
        state.equiv_remove = expect_str_list(
            text,
            items,
            iat,
            "normalization.equivalences.remove",
            ListElemKind::Plain,
            &mut errs,
        )?;
        state.equiv_seen |= 2;
    }
    Ok(())
}

fn apply_norm_kv(
    state: &mut State,
    key: &str,
    full_key: &str,
    val: Val,
    key_at: usize,
    val_at: usize,
    text: &str,
) -> Result<(), ErrorBody> {
    match key {
        "unicode" => {
            if !mark_key_seen(state, 4, full_key, key_at, text)? {
                return Ok(());
            }
            let s = expect_str(text, val, val_at, "normalization.unicode")?;
            state.delta.unicode = Some(match s.as_str() {
                "nfc" => UnicodeNormalizationPolicy::Nfc,
                "none" => UnicodeNormalizationPolicy::None,
                _ => {
                    return Err(fail_parts(
                        text,
                        val_at,
                        &["unknown \"normalization.unicode\" \"", &s, "\""],
                    ))
                }
            });
        }
        "case_policy" => {
            if !mark_key_seen(state, 5, full_key, key_at, text)? {
                return Ok(());
            }
            let s = expect_str(text, val, val_at, "normalization.case_policy")?;
            state.delta.case_policy = Some(match s.as_str() {
                "preserve" => PolicyCasePolicy::Preserve,
                "case-insensitive" => PolicyCasePolicy::CaseInsensitive,
                "title-case" => PolicyCasePolicy::TitleCase,
                _ => {
                    return Err(fail_parts(
                        text,
                        val_at,
                        &["unknown \"normalization.case_policy\" \"", &s, "\""],
                    ))
                }
            });
        }
        "case_locale" => {
            if !mark_key_seen(state, 6, full_key, key_at, text)? {
                return Ok(());
            }
            let s = expect_str(text, val, val_at, "normalization.case_locale")?;
            check_no_ws_tag(text, &s, val_at, "normalization.case_locale")?;
            state.delta.case_locale = Some(s);
        }
        "equivalences" => {
            if !mark_key_seen(state, 7, full_key, key_at, text)? {
                return Ok(());
            }
            if state.equiv_mode == 1 || state.equiv_seen != 0 || (state.seen_tables & (1 << 2)) != 0
            {
                return Err(fail_msg(text, key_at, "equivalences defined twice"));
            }
            state.equiv_mode = 2;
            match val {
                Val::Array(items) => {
                    let mut errs = state.collect.then_some(&mut state.errors);
                    state.equiv_replace = expect_rule_list(
                        text,
                        items,
                        val_at,
                        "normalization.equivalences",
                        &mut errs,
                    )?;
                    state.equiv_seen |= 4;
                }
                Val::Inline(InlineKind::Delta {
                    add,
                    remove,
                    replace,
                    ..
                }) => set_equiv_delta(state, add, remove, replace, text)?,
                _ => {
                    return Err(fail_msg(
                        text,
                        val_at,
                        "\"normalization.equivalences\" must be an array or delta table",
                    ))
                }
            }
        }
        _ => return Err(err_unknown_key(text, key_at, full_key)),
    }
    Ok(())
}

fn apply_kv(state: &mut State, val: Val, val_at: usize, text: &str) -> Result<(), ErrorBody> {
    let raw_key = std::mem::take(&mut state.key_buf);
    if state.skip_section {
        return Ok(());
    }
    let key_at = state.key_at;
    let (target, key, full_key) = match resolve_section(state.section, &raw_key, key_at, text) {
        Ok(resolved) => resolved,
        Err(err) => {
            let err_key = if state.section.name().is_empty() {
                raw_key
            } else {
                concat_parts(&[state.section.name(), ".", &raw_key])
            };
            return state.record(err, Some(err_key));
        }
    };
    if matches!(
        target,
        Section::NormEquivArray | Section::NormEquivAddArray | Section::NormEquivReplaceArray
    ) {
        let Some((rule, _, _)) = state.cur_rule.as_mut() else {
            return state.record(
                fail_msg(text, key_at, "no open rule table"),
                Some("normalization.equivalences".to_string()),
            );
        };
        if let Err(err) = rule.set(text, &key, key_at, val) {
            return state.record(
                err,
                Some(concat_parts(&["normalization.equivalences.", &key])),
            );
        }
        return Ok(());
    }
    let res = apply_kv_section(state, target, &key, &full_key, val, (key_at, val_at), text);
    if let Err(err) = res {
        state.record(err, Some(full_key))?;
    }
    Ok(())
}

fn apply_kv_section(
    state: &mut State,
    target: Section,
    key: &str,
    full_key: &str,
    val: Val,
    at: (usize, usize),
    text: &str,
) -> Result<(), ErrorBody> {
    let (key_at, val_at) = at;
    match target {
        Section::Root => match key {
            "format" => {
                if !mark_key_seen(state, 0, full_key, key_at, text)? {
                    return Ok(());
                }
                state.format = Some((expect_str(text, val, val_at, "format")?, val_at));
            }
            "language" => {
                if !mark_key_seen(state, 1, full_key, key_at, text)? {
                    return Ok(());
                }
                let s = expect_str(text, val, val_at, "language")?;
                check_no_ws_tag(text, &s, val_at, "language")?;
                state.lang_at = Some(val_at);
                state.delta.language = Some(s);
            }
            _ => return Err(err_unknown_key(text, key_at, key)),
        },
        Section::Pack => match key {
            "url" => {
                if !mark_key_seen(state, 2, full_key, key_at, text)? {
                    return Ok(());
                }
                let s = expect_str(text, val, val_at, "pack.url")?;
                if s.trim().is_empty() {
                    return Err(fail_msg(text, val_at, "\"pack.url\" must not be empty"));
                }
                state.delta.pack_url = Some(s);
            }
            "sha256" => {
                if !mark_key_seen(state, 3, full_key, key_at, text)? {
                    return Ok(());
                }
                let s = expect_str(text, val, val_at, "pack.sha256")?;
                if s.len() != 64 || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
                    return Err(fail_msg(
                        text,
                        val_at,
                        "\"pack.sha256\" must be 64 hexadecimal characters",
                    ));
                }
                state.delta.pack_sha256 = Some(s.to_ascii_lowercase());
            }
            _ => return Err(err_unknown_key(text, key_at, full_key)),
        },
        Section::Norm => apply_norm_kv(state, key, full_key, val, key_at, val_at, text)?,
        Section::NormEquivTable => {
            if state.equiv_mode == 1 {
                return Err(fail_msg(
                    text,
                    key_at,
                    "equivalences cannot mix [[normalization.equivalences]] with delta or [table] forms",
                ));
            }
            state.equiv_mode = 2;
            let (kind_bit, field_bit) = match key {
                "add" => (1u8, 8u8),
                "remove" => (2u8, 9u8),
                "replace" => (4u8, 10u8),
                _ => return Err(err_unknown_key(text, key_at, full_key)),
            };
            if !mark_key_seen(state, field_bit, full_key, key_at, text)? {
                return Ok(());
            }
            if state.equiv_seen & kind_bit != 0 {
                return Err(err_dup_key(text, key_at, full_key));
            }
            let Val::Array(items) = val else {
                return Err(err_field(text, val_at, key, "must be an array"));
            };
            let (a, r, p) = match kind_bit {
                1 => (Some((items, val_at)), None, None),
                2 => (None, Some((items, val_at)), None),
                _ => (None, None, Some((items, val_at))),
            };
            set_equiv_delta(state, a, r, p, text)?;
        }
        Section::Seg => match key {
            "joiners" => {
                if !mark_key_seen(state, 20, full_key, key_at, text)? {
                    return Ok(());
                }
                let mut errs = state.collect.then_some(&mut state.errors);
                apply_list_delta_val(
                    &mut state.joiners_parts,
                    val,
                    val_at,
                    text,
                    full_key,
                    ListElemKind::SingleScalar,
                    &mut errs,
                )?;
            }
            "strippable_edge_chars" => {
                if !mark_key_seen(state, 21, full_key, key_at, text)? {
                    return Ok(());
                }
                let mut errs = state.collect.then_some(&mut state.errors);
                apply_list_delta_val(
                    &mut state.edge_parts,
                    val,
                    val_at,
                    text,
                    full_key,
                    ListElemKind::SingleScalar,
                    &mut errs,
                )?;
            }
            _ => return Err(err_unknown_key(text, key_at, full_key)),
        },
        Section::SegJoiners | Section::SegEdgeChars | Section::ContactLangsOrdered => {
            apply_list_delta_key(state, target, key, full_key, val, (key_at, val_at), text)?;
        }
        Section::NonWordRules => {
            if key == "all_caps_min_len" {
                if !mark_key_seen(state, 22, full_key, key_at, text)? {
                    return Ok(());
                }
                let Val::Int(opt_n) = val else {
                    return Err(fail_msg(
                        text,
                        val_at,
                        "\"non_word_rules.all_caps_min_len\" must be an integer >= 1",
                    ));
                };
                let Some(n) = opt_n.filter(|&v| v >= 1) else {
                    return Err(fail_msg(
                        text,
                        val_at,
                        "\"non_word_rules.all_caps_min_len\" must be >= 1",
                    ));
                };
                state.delta.non_word_rules.all_caps_min_len = Some(n);
                return Ok(());
            }
            let Some((slot, bit)) = nwr_bool_slot(&mut state.delta.non_word_rules, key) else {
                return Err(err_unknown_key(text, key_at, full_key));
            };
            if state.nwr_seen & bit != 0 {
                return Err(err_dup_key(text, key_at, full_key));
            }
            state.nwr_seen |= bit;
            *slot = Some(expect_bool(text, val, val_at, full_key)?);
        }
        Section::ContactLangs => match key {
            "ordered" => {
                if !mark_key_seen(state, 23, full_key, key_at, text)? {
                    return Ok(());
                }
                let mut errs = state.collect.then_some(&mut state.errors);
                apply_list_delta_val(
                    &mut state.contact_parts,
                    val,
                    val_at,
                    text,
                    full_key,
                    ListElemKind::NonWsTag,
                    &mut errs,
                )?;
            }
            _ => return Err(err_unknown_key(text, key_at, full_key)),
        },
        _ => unreachable!(),
    }
    Ok(())
}

#[inline(never)]
fn attach_val(
    val: Val,
    val_at: usize,
    stack: &mut [Frame],
    state: &mut State,
    text: &str,
) -> Result<(), ErrorBody> {
    match stack.last_mut() {
        Some(Frame::Array(items, _)) => {
            items.push((val, val_at));
            Ok(())
        }
        Some(Frame::Inline {
            kind,
            key,
            key_at,
            dotted,
            seen_sep,
            ..
        }) => {
            if !*seen_sep || key.is_empty() || *dotted {
                let err = fail_msg(text, val_at, "invalid inline table entry");
                *seen_sep = false;
                key.clear();
                return state.record(err, None);
            }
            let k = std::mem::take(key);
            let kat = *key_at;
            *seen_sep = false;
            match kind {
                InlineKind::Rule(r) => {
                    if let Err(err) = r.set(text, &k, kat, val) {
                        state.record(
                            err,
                            Some(concat_parts(&["normalization.equivalences.", &k])),
                        )?;
                    }
                    Ok(())
                }
                InlineKind::Delta {
                    add,
                    remove,
                    replace,
                    seen,
                } => {
                    let (slot, bit) = match k.as_str() {
                        "add" => (add, 1),
                        "remove" => (remove, 2),
                        "replace" => (replace, 4),
                        _ => {
                            let err = err_unknown_key(text, kat, &k);
                            return state.record(err, Some(k));
                        }
                    };
                    if *seen & bit != 0 {
                        let err = err_dup_key(text, kat, &k);
                        return state.record(err, Some(k));
                    }
                    *seen |= bit;
                    let Val::Array(items) = val else {
                        let err = err_field(text, val_at, &k, "must be an array");
                        return state.record(err, Some(k));
                    };
                    *slot = Some((items, val_at));
                    Ok(())
                }
            }
        }
        None => {
            if !state.doc_seen_sep || state.key_buf.is_empty() {
                return Err(fail_msg(text, val_at, "a value with no key"));
            }
            state.doc_seen_sep = false;
            apply_kv(state, val, val_at, text)
        }
    }
}

#[inline(never)]
fn flush_rule(state: &mut State, text: &str) -> Result<(), ErrorBody> {
    let Some((rule, at, which)) = state.cur_rule.take() else {
        return Ok(());
    };
    let finished = match rule.finish(text, at) {
        Ok(done) => done,
        Err(err) => {
            return state.record(err, Some("normalization.equivalences".to_string()));
        }
    };
    let target = match which {
        0 => {
            state.equiv_seen |= 4;
            &mut state.equiv_list
        }
        1 => {
            state.equiv_seen |= 1;
            &mut state.equiv_add
        }
        _ => {
            state.equiv_seen |= 4;
            &mut state.equiv_replace
        }
    };
    if target.len() >= MAX_EQUIVALENCES {
        let len = target.len();
        if !state.collect || len == MAX_EQUIVALENCES {
            let err = fail_msg(
                text,
                at,
                "\"normalization.equivalences\" exceeds max equivalence rules",
            );
            return state.record(err, Some("normalization.equivalences".to_string()));
        }
        return Ok(());
    }
    target.push(finished);
    Ok(())
}

fn feed_events(text: &str, events: &[Event], state: &mut State) -> Result<(), ErrorBody> {
    let mut in_header = false;
    let mut header_buf = String::new();
    let mut stack: Vec<Frame> = Vec::new();

    for event in events {
        let span = event.span();
        let raw =
            |enc: Option<Encoding>| Raw::new_unchecked(&text[span.start()..span.end()], enc, span);
        match event.kind() {
            EventKind::Whitespace | EventKind::Comment | EventKind::Error => {}
            EventKind::Newline => {
                if stack.is_empty() && (!state.key_buf.is_empty() || state.doc_seen_sep) {
                    let key = state.current_key_for_error();
                    let at = state.key_at;
                    state.key_buf.clear();
                    state.doc_seen_sep = false;
                    state.record(fail_msg(text, at, "key has no value"), key)?;
                }
            }
            EventKind::StdTableOpen | EventKind::ArrayTableOpen => {
                flush_rule(state, text)?;
                state.skip_section = false;
                in_header = true;
                header_buf.clear();
            }
            EventKind::StdTableClose => {
                in_header = false;
                let Some((next, bit)) = Section::from_table(&header_buf) else {
                    state.skip_section = true;
                    state.record(
                        fail_parts(text, span.start(), &["unknown table [", &header_buf, "]"]),
                        Some(header_buf.clone()),
                    )?;
                    continue;
                };
                if state.seen_tables & bit != 0 {
                    state.record(
                        fail_parts(
                            text,
                            span.start(),
                            &["table [", &header_buf, "] is given twice"],
                        ),
                        Some(header_buf.clone()),
                    )?;
                }
                state.seen_tables |= bit;
                if next == Section::NormEquivTable
                    && (state.equiv_mode == 1 || (state.seen_keys & (1u32 << 7)) != 0)
                {
                    state.skip_section = true;
                    state.record(
                        fail_msg(
                            text,
                            span.start(),
                            "equivalences cannot be both [[array]] and [table]",
                        ),
                        Some("normalization.equivalences".to_string()),
                    )?;
                    continue;
                }
                if next == Section::NormEquivTable {
                    state.equiv_mode = 2;
                }
                state.section = next;
            }
            EventKind::ArrayTableClose => {
                in_header = false;
                let (sec, which) = match header_buf.as_str() {
                    "normalization.equivalences" => {
                        if state.equiv_mode == 2
                            || (state.equiv_seen & 3) != 0
                            || !state.equiv_replace.is_empty()
                        {
                            state.skip_section = true;
                            state.cur_rule = None;
                            state.record(
                                fail_msg(
                                    text,
                                    span.start(),
                                    "equivalences cannot mix [[normalization.equivalences]] with delta or [table] forms",
                                ),
                                Some(header_buf.clone()),
                            )?;
                            continue;
                        }
                        state.equiv_mode = 1;
                        (Section::NormEquivArray, 0)
                    }
                    "normalization.equivalences.add" => {
                        if state.equiv_mode == 1
                            || (state.seen_keys & ((1u32 << 7) | (1u32 << 8))) != 0
                        {
                            state.skip_section = true;
                            state.cur_rule = None;
                            state.record(
                                fail_msg(
                                    text,
                                    span.start(),
                                    "normalization.equivalences.add conflicts with an earlier definition",
                                ),
                                Some(header_buf.clone()),
                            )?;
                            continue;
                        }
                        state.equiv_mode = 2;
                        (Section::NormEquivAddArray, 1)
                    }
                    "normalization.equivalences.replace" => {
                        if state.equiv_mode == 1
                            || (state.seen_keys & ((1u32 << 7) | (1u32 << 10))) != 0
                        {
                            state.skip_section = true;
                            state.cur_rule = None;
                            state.record(
                                fail_msg(
                                    text,
                                    span.start(),
                                    "normalization.equivalences.replace conflicts with an earlier definition",
                                ),
                                Some(header_buf.clone()),
                            )?;
                            continue;
                        }
                        state.equiv_mode = 2;
                        (Section::NormEquivReplaceArray, 2)
                    }
                    _ => {
                        state.skip_section = true;
                        state.cur_rule = None;
                        state.record(
                            fail_parts(
                                text,
                                span.start(),
                                &["unknown table [[", &header_buf, "]]"],
                            ),
                            Some(header_buf.clone()),
                        )?;
                        continue;
                    }
                };
                state.section = sec;
                state.cur_rule = Some((PartialRule::default(), span.start(), which));
            }
            EventKind::SimpleKey => {
                let k = key_text(WHAT, text, raw(event.encoding()), span)?;
                if in_header {
                    if !header_buf.is_empty() {
                        header_buf.push('.');
                    }
                    header_buf.push_str(&k);
                } else if let Some(Frame::Inline {
                    key,
                    key_at,
                    dotted,
                    seen_sep,
                    ..
                }) = stack.last_mut()
                {
                    if *seen_sep {
                        return Err(fail_msg(text, span.start(), "unexpected key after '='"));
                    }
                    if key.is_empty() {
                        *key_at = span.start();
                    } else {
                        *dotted = true;
                    }
                    key.push_str(&k);
                } else if stack.is_empty() {
                    if state.doc_seen_sep {
                        return Err(fail_msg(text, span.start(), "unexpected key after '='"));
                    }
                    if state.key_buf.is_empty() {
                        state.key_at = span.start();
                    } else {
                        state.key_buf.push('.');
                    }
                    state.key_buf.push_str(&k);
                } else {
                    return Err(fail_msg(text, span.start(), "unexpected key inside array"));
                }
            }
            EventKind::KeySep => {}
            EventKind::KeyValSep => match stack.last_mut() {
                Some(Frame::Inline { seen_sep, .. }) => *seen_sep = true,
                None => state.doc_seen_sep = true,
                Some(Frame::Array(..)) => {
                    return Err(fail_msg(text, span.start(), "unexpected '=' inside array"));
                }
            },
            EventKind::ValueSep => {}
            EventKind::Scalar => {
                let val = match decode_scalar(text, raw(event.encoding()), span) {
                    Ok(v) => v,
                    Err(err) => {
                        let key =
                            if let Some(Frame::Inline { key, seen_sep, .. }) = stack.last_mut() {
                                *seen_sep = false;
                                (!key.is_empty()).then(|| std::mem::take(key))
                            } else if stack.is_empty() {
                                let k = state.current_key_for_error();
                                state.key_buf.clear();
                                state.doc_seen_sep = false;
                                k
                            } else {
                                state.current_key_for_error()
                            };
                        state.record(err, key)?;
                        continue;
                    }
                };
                attach_val(val, span.start(), &mut stack, state, text)?;
            }
            EventKind::ArrayOpen => stack.push(Frame::Array(Vec::new(), span.start())),
            EventKind::ArrayClose => {
                let Some(Frame::Array(items, at)) = stack.pop() else {
                    return Err(fail_msg(text, span.start(), "unexpected ']'"));
                };
                attach_val(Val::Array(items), at, &mut stack, state, text)?;
            }
            EventKind::InlineTableOpen => {
                let kind = if matches!(stack.last(), Some(Frame::Array(..))) {
                    InlineKind::Rule(PartialRule::default())
                } else {
                    InlineKind::Delta {
                        add: None,
                        remove: None,
                        replace: None,
                        seen: 0,
                    }
                };
                stack.push(Frame::Inline {
                    kind,
                    key: String::new(),
                    key_at: span.start(),
                    dotted: false,
                    seen_sep: false,
                    start: span.start(),
                });
            }
            EventKind::InlineTableClose => {
                let Some(Frame::Inline {
                    kind,
                    key,
                    seen_sep,
                    start,
                    ..
                }) = stack.pop()
                else {
                    return Err(fail_msg(text, span.start(), "unexpected '}'"));
                };
                if !key.is_empty() || seen_sep {
                    return Err(fail_msg(text, start, "key has no value"));
                }
                attach_val(Val::Inline(kind), start, &mut stack, state, text)?;
            }
        }
    }
    Ok(())
}

/// Parses and strictly validates a `pangloss-text-policy/v1` TOML document.
#[inline(never)]
pub fn parse_text_policy(text: &str) -> Result<TextPolicyDelta, ErrorBody> {
    parse_text_policy_inner(text, false).map(|v| v.delta)
}

/// Parses a `pangloss-text-policy/v1` TOML document, collecting multiple validation errors.
#[inline(never)]
pub(crate) fn validate_text_policy(text: &str) -> ValidationParse {
    match parse_text_policy_inner(text, true) {
        Ok(v) => v,
        Err(err) => ValidationParse {
            delta: TextPolicyDelta::default(),
            errors: vec![error_body_to_validation(err, None)],
            language_pos: None,
        },
    }
}

fn finish_list_part(
    parts: ListParts,
    field: &str,
    text: &str,
    state: &mut State,
) -> Result<Option<ListDelta>, ErrorBody> {
    match parts.finish(text, field) {
        Ok(v) => Ok(v),
        Err(err) => {
            state.record(err, Some(field.to_string()))?;
            Ok(None)
        }
    }
}

fn parse_text_policy_inner(text: &str, collect: bool) -> Result<ValidationParse, ErrorBody> {
    if text.len() > MAX_TEXT_POLICY_BYTES {
        return Err(refuse_parts(&[
            "text policy exceeds the maximum allowed byte limit",
        ]));
    }
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let events = lex_and_parse(WHAT, text)?;

    let mut state = State {
        collect,
        ..State::default()
    };
    feed_events(text, &events, &mut state)?;

    if !state.key_buf.is_empty() || state.doc_seen_sep {
        let key = state.current_key_for_error();
        let at = state.key_at;
        state.record(fail_msg(text, at, "key has no value"), key)?;
    }
    flush_rule(&mut state, text)?;

    match state.format.take() {
        None => {
            state.record(
                refuse_parts(&[
                    "text policy: \"format\" is missing; expected \"",
                    TEXT_POLICY_FORMAT,
                    "\"",
                ]),
                Some("format".to_string()),
            )?;
        }
        Some((format, format_at)) if format != TEXT_POLICY_FORMAT => {
            state.record(
                fail_parts(
                    text,
                    format_at,
                    &[
                        "format \"",
                        &format,
                        "\" is not the supported \"",
                        TEXT_POLICY_FORMAT,
                        "\"",
                    ],
                ),
                Some("format".to_string()),
            )?;
        }
        Some(_) => {}
    }

    if state.equiv_seen & 4 != 0 && state.equiv_seen & 3 != 0 {
        state.record(
            refuse_parts(&[
                "text policy: \"normalization.equivalences\" cannot combine \"replace\" with \"add\" or \"remove\"",
            ]),
            Some("normalization.equivalences".to_string()),
        )?;
    } else if state.equiv_seen != 0 {
        let errs = state.collect.then_some(&mut state.errors);
        if state.equiv_mode == 1 {
            check_equivalence_uniqueness(
                text,
                None,
                &state.equiv_list,
                Some("normalization.equivalences"),
                errs,
            )?;
            state.delta.equivalences = Some(EquivalencesDelta::Replace(std::mem::take(
                &mut state.equiv_list,
            )));
        } else if state.equiv_seen & 4 != 0 {
            check_equivalence_uniqueness(
                text,
                None,
                &state.equiv_replace,
                Some("normalization.equivalences"),
                errs,
            )?;
            state.delta.equivalences = Some(EquivalencesDelta::Replace(std::mem::take(
                &mut state.equiv_replace,
            )));
        } else {
            check_equivalence_uniqueness(
                text,
                None,
                &state.equiv_add,
                Some("normalization.equivalences"),
                errs,
            )?;
            state.delta.equivalences = Some(EquivalencesDelta::Modify {
                add: std::mem::take(&mut state.equiv_add),
                remove: std::mem::take(&mut state.equiv_remove),
            });
        }
    }

    let joiners_parts = std::mem::take(&mut state.joiners_parts);
    let edge_parts = std::mem::take(&mut state.edge_parts);
    let contact_parts = std::mem::take(&mut state.contact_parts);
    state.delta.joiners =
        finish_list_part(joiners_parts, "segmentation.joiners", text, &mut state)?;
    state.delta.strippable_edge_chars = finish_list_part(
        edge_parts,
        "segmentation.strippable_edge_chars",
        text,
        &mut state,
    )?;
    state.delta.contact_languages =
        finish_list_part(contact_parts, "contact_languages.ordered", text, &mut state)?;

    let language_pos = state.lang_at.map(|at| line_col(text, at));
    Ok(ValidationParse {
        delta: state.delta,
        errors: state.errors,
        language_pos,
    })
}
