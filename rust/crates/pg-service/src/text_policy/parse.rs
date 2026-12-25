//! Strict `pangloss-text-policy/v1` TOML parser and validator backed by `toml_parser`.

use toml_parser::decoder::{Encoding, IntegerRadix, ScalarKind};
use toml_parser::parser::{Event, EventKind};
use toml_parser::{ParseError, Raw, Span};

use crate::envelope::{ErrorBody, ErrorCode};
use crate::toml_doc::{fail_str, key_text, lex_and_parse};

use super::{
    EquivalenceRule, EquivalencesDelta, ListDelta, NonWordRulesDelta, PolicyCasePolicy,
    TextPolicyDelta, UnicodeNormalizationPolicy, MAX_EQUIVALENCES, MAX_LIST_ENTRIES,
    MAX_TEXT_POLICY_BYTES, TEXT_POLICY_FORMAT,
};

const WHAT: &str = "text policy";

#[inline(never)]
fn concat_parts(parts: &[&str]) -> String {
    let cap: usize = parts.iter().map(|s| s.len()).sum();
    let mut out = String::with_capacity(cap);
    for p in parts {
        out.push_str(p);
    }
    out
}

#[inline(never)]
fn fail_msg(text: &str, at: usize, msg: &str) -> ErrorBody {
    fail_str(WHAT, text, at, msg)
}

#[inline(never)]
fn fail_parts(text: &str, at: usize, parts: &[&str]) -> ErrorBody {
    fail_str(WHAT, text, at, &concat_parts(parts))
}

#[inline(never)]
fn err_unknown_key(text: &str, at: usize, key: &str) -> ErrorBody {
    fail_parts(text, at, &["unknown key \"", key, "\""])
}

#[inline(never)]
fn err_dup_key(text: &str, at: usize, key: &str) -> ErrorBody {
    fail_parts(text, at, &["key \"", key, "\" is given twice"])
}

#[inline(never)]
fn err_field(text: &str, at: usize, field: &str, suffix: &str) -> ErrorBody {
    fail_parts(text, at, &["\"", field, "\" ", suffix])
}

#[inline(never)]
fn refuse_parts(parts: &[&str]) -> ErrorBody {
    ErrorBody::new(ErrorCode::BadRequest, concat_parts(parts))
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum Section {
    #[default]
    Root,
    Pack,
    Norm,
    NormEquivTable,
    NormEquivArray,
    NormEquivAddArray,
    NormEquivReplaceArray,
    Seg,
    SegJoiners,
    SegEdgeChars,
    NonWordRules,
    ContactLangs,
    ContactLangsOrdered,
}

impl Section {
    fn name(self) -> &'static str {
        match self {
            Self::Root => "",
            Self::Pack => "pack",
            Self::Norm => "normalization",
            Self::NormEquivTable => "normalization.equivalences",
            Self::Seg => "segmentation",
            Self::SegJoiners => "segmentation.joiners",
            Self::SegEdgeChars => "segmentation.strippable_edge_chars",
            Self::NonWordRules => "non_word_rules",
            Self::ContactLangs => "contact_languages",
            Self::ContactLangsOrdered => "contact_languages.ordered",
            Self::NormEquivArray | Self::NormEquivAddArray | Self::NormEquivReplaceArray => "",
        }
    }

    fn from_table(name: &str) -> Option<(Self, u16)> {
        Some(match name {
            "pack" => (Self::Pack, 1 << 0),
            "normalization" => (Self::Norm, 1 << 1),
            "normalization.equivalences" => (Self::NormEquivTable, 1 << 2),
            "segmentation" => (Self::Seg, 1 << 3),
            "segmentation.joiners" => (Self::SegJoiners, 1 << 4),
            "segmentation.strippable_edge_chars" => (Self::SegEdgeChars, 1 << 5),
            "non_word_rules" => (Self::NonWordRules, 1 << 6),
            "contact_languages" => (Self::ContactLangs, 1 << 7),
            "contact_languages.ordered" => (Self::ContactLangsOrdered, 1 << 8),
            _ => return None,
        })
    }
}

#[derive(Default)]
struct PartialRule {
    id: Option<String>,
    from: Option<String>,
    to: Option<String>,
    note: Option<String>,
    seen: u8,
}

impl PartialRule {
    fn set(&mut self, text: &str, key: &str, at: usize, val: Val) -> Result<(), ErrorBody> {
        let bit = match key {
            "id" => 1,
            "from" => 2,
            "to" => 4,
            "note" => 8,
            _ => return Err(err_unknown_key(text, at, key)),
        };
        if self.seen & bit != 0 {
            return Err(err_dup_key(text, at, key));
        }
        self.seen |= bit;
        let Val::Str(s) = val else {
            return Err(err_field(text, at, key, "must be a string"));
        };
        if (bit == 1 || bit == 2) && s.is_empty() {
            return Err(err_field(text, at, key, "must not be empty"));
        }
        match bit {
            1 => self.id = Some(s),
            2 => self.from = Some(s),
            4 => self.to = Some(s),
            _ => self.note = Some(s),
        }
        Ok(())
    }

    fn finish(self, text: &str, at: usize) -> Result<EquivalenceRule, ErrorBody> {
        let id = self
            .id
            .ok_or_else(|| fail_msg(text, at, "equivalence is missing \"id\""))?;
        let from = self
            .from
            .ok_or_else(|| fail_msg(text, at, "equivalence is missing \"from\""))?;
        let to = self
            .to
            .ok_or_else(|| fail_msg(text, at, "equivalence is missing \"to\""))?;
        Ok(EquivalenceRule {
            id,
            from,
            to,
            note: self.note,
        })
    }
}

enum Val {
    Str(String),
    Bool(bool),
    Int(Option<usize>),
    Array(Vec<(Val, usize)>),
    Inline(InlineKind),
}

enum InlineKind {
    Rule(PartialRule),
    Delta {
        add: Option<(Vec<(Val, usize)>, usize)>,
        remove: Option<(Vec<(Val, usize)>, usize)>,
        replace: Option<(Vec<(Val, usize)>, usize)>,
        seen: u8,
    },
}

enum Frame {
    Array(Vec<(Val, usize)>, usize),
    Inline {
        kind: InlineKind,
        key: String,
        key_at: usize,
        dotted: bool,
        seen_sep: bool,
        start: usize,
    },
}

#[derive(Default)]
struct State {
    section: Section,
    key_buf: String,
    key_at: usize,
    doc_seen_sep: bool,
    delta: TextPolicyDelta,
    seen_keys: u32,
    seen_tables: u16,
    format: Option<(String, usize)>,
    nwr_seen: u16,
    equiv_mode: u8,
    equiv_list: Vec<EquivalenceRule>,
    equiv_add: Vec<EquivalenceRule>,
    equiv_remove: Vec<String>,
    equiv_replace: Vec<EquivalenceRule>,
    equiv_seen: u8,
    cur_rule: Option<(PartialRule, usize, u8)>,
    joiners_parts: ListParts,
    edge_parts: ListParts,
    contact_parts: ListParts,
}

#[derive(Default)]
struct ListParts {
    add: Option<Vec<String>>,
    remove: Option<Vec<String>>,
    replace: Option<Vec<String>>,
    at: usize,
}

impl ListParts {
    fn set(
        &mut self,
        text: &str,
        kind: u8,
        items: Vec<String>,
        at: usize,
    ) -> Result<(), ErrorBody> {
        let slot = match kind {
            0 => &mut self.add,
            1 => &mut self.remove,
            _ => &mut self.replace,
        };
        if slot.is_some() {
            return Err(fail_msg(text, at, "list delta key is given twice"));
        }
        *slot = Some(items);
        if self.at == 0 {
            self.at = at;
        }
        Ok(())
    }

    fn finish(self, text: &str, field: &str) -> Result<Option<ListDelta>, ErrorBody> {
        if self.replace.is_some() && (self.add.is_some() || self.remove.is_some()) {
            return Err(err_field(
                text,
                self.at,
                field,
                "cannot combine \"replace\" with \"add\" or \"remove\"",
            ));
        }
        Ok(if let Some(r) = self.replace {
            Some(ListDelta::Replace(r))
        } else if self.add.is_some() || self.remove.is_some() {
            Some(ListDelta::Modify {
                add: self.add.unwrap_or_default(),
                remove: self.remove.unwrap_or_default(),
            })
        } else {
            None
        })
    }
}

fn parse_dec_i64(s: &str) -> Option<Option<usize>> {
    let b = s.as_bytes();
    if b.is_empty() {
        return None;
    }
    let (neg, digits) = if b[0] == b'-' {
        (true, &b[1..])
    } else if b[0] == b'+' {
        (false, &b[1..])
    } else {
        (false, b)
    };
    if digits.is_empty() {
        return None;
    }
    let mut acc: u64 = 0;
    for &d in digits {
        if d == b'_' {
            continue;
        }
        if !d.is_ascii_digit() {
            return None;
        }
        acc = acc.checked_mul(10)?.checked_add(u64::from(d - b'0'))?;
    }
    if neg {
        // Negative numbers fail `all_caps_min_len >= 1` while keeping range valid for i64.
        (acc <= (i64::MAX as u64) + 1).then_some(None)
    } else if acc > i64::MAX as u64 {
        None
    } else {
        Some(usize::try_from(acc).ok())
    }
}

fn decode_scalar(text: &str, raw: Raw<'_>, span: Span) -> Result<Val, ErrorBody> {
    let mut out = String::new();
    let mut errors: Vec<ParseError> = Vec::new();
    let kind = raw.decode_scalar(&mut out, &mut errors);
    if let Some(e) = errors.first() {
        let at = e.unexpected().map_or(span.start(), |s| s.start());
        return Err(fail_msg(text, at, e.description()));
    }
    match kind {
        ScalarKind::String => Ok(Val::Str(out)),
        ScalarKind::Boolean(b) => Ok(Val::Bool(b)),
        ScalarKind::Integer(IntegerRadix::Dec) => parse_dec_i64(&out)
            .map(Val::Int)
            .ok_or_else(|| fail_msg(text, span.start(), "integer is out of range")),
        _ => Err(fail_msg(
            text,
            span.start(),
            "value must be a string, boolean, or decimal integer",
        )),
    }
}

#[inline(never)]
fn expect_str(text: &str, val: Val, at: usize, key: &str) -> Result<String, ErrorBody> {
    match val {
        Val::Str(s) => Ok(s),
        _ => Err(err_field(text, at, key, "must be a string")),
    }
}

#[inline(never)]
fn expect_bool(text: &str, val: Val, at: usize, key: &str) -> Result<bool, ErrorBody> {
    match val {
        Val::Bool(b) => Ok(b),
        _ => Err(err_field(text, at, key, "must be a boolean")),
    }
}

#[derive(Clone, Copy)]
enum ListElemKind {
    Plain,
    NonWsTag,
    SingleScalar,
}

#[inline(never)]
fn expect_str_list(
    text: &str,
    items: Vec<(Val, usize)>,
    at: usize,
    field: &str,
    elem_kind: ListElemKind,
) -> Result<Vec<String>, ErrorBody> {
    if items.len() > MAX_LIST_ENTRIES {
        return Err(err_field(text, at, field, "exceeds max list entries"));
    }
    let mut out = Vec::with_capacity(items.len());
    for (v, vat) in items {
        let s = expect_str(text, v, vat, field)?;
        let valid = match elem_kind {
            ListElemKind::Plain => !s.is_empty(),
            ListElemKind::NonWsTag => {
                !s.is_empty() && s == s.trim() && !s.chars().any(char::is_whitespace)
            }
            ListElemKind::SingleScalar => s.chars().count() == 1,
        };
        if !valid {
            return Err(fail_parts(
                text,
                vat,
                &["\"", field, "\" has invalid entry \"", &s, "\""],
            ));
        }
        out.push(s);
    }
    Ok(out)
}

#[inline(never)]
fn expect_rule_list(
    text: &str,
    items: Vec<(Val, usize)>,
    at: usize,
    field: &str,
) -> Result<Vec<EquivalenceRule>, ErrorBody> {
    if items.len() > MAX_EQUIVALENCES {
        return Err(fail_parts(
            text,
            at,
            &["\"", field, "\" exceeds max equivalence rules"],
        ));
    }
    let mut out = Vec::with_capacity(items.len());
    for (v, vat) in items {
        let Val::Inline(InlineKind::Rule(rule)) = v else {
            return Err(fail_parts(
                text,
                vat,
                &["\"", field, "\" entries must be rule tables"],
            ));
        };
        out.push(rule.finish(text, vat)?);
    }
    validate_equivalence_uniqueness(text, Some(at), &out)?;
    Ok(out)
}

/// Ensures equivalence rule `id` and `from` fields are unique within a rule list.
#[inline(never)]
pub(crate) fn validate_equivalence_uniqueness(
    text: &str,
    at: Option<usize>,
    rules: &[EquivalenceRule],
) -> Result<(), ErrorBody> {
    let err = |parts: &[&str]| match at {
        Some(at) => fail_parts(text, at, parts),
        None => {
            let mut full = Vec::with_capacity(parts.len() + 1);
            full.push("text policy: ");
            full.extend_from_slice(parts);
            refuse_parts(&full)
        }
    };
    for (i, r) in rules.iter().enumerate() {
        for prev in &rules[..i] {
            if prev.id == r.id {
                return Err(err(&["duplicate equivalence id \"", &r.id, "\""]));
            }
            if prev.from == r.from {
                return Err(err(&["duplicate equivalence \"from\" \"", &r.from, "\""]));
            }
        }
    }
    Ok(())
}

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
) -> Result<(), ErrorBody> {
    let mask = 1u32 << bit;
    if state.seen_keys & mask != 0 {
        return Err(err_dup_key(text, at, full_key));
    }
    state.seen_keys |= mask;
    Ok(())
}

#[inline(never)]
fn apply_list_delta_val(
    parts: &mut ListParts,
    val: Val,
    val_at: usize,
    text: &str,
    field: &str,
    elem_kind: ListElemKind,
) -> Result<(), ErrorBody> {
    match val {
        Val::Array(items) => {
            let list = expect_str_list(text, items, val_at, field, elem_kind)?;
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
                    let list = expect_str_list(text, items, iat, field, elem_kind)?;
                    parts.set(text, kind, list, iat)?;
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
    mark_key_seen(state, base_bit + bit_off, full_key, key_at, text)?;
    let Val::Array(items) = val else {
        return Err(err_field(text, val_at, full_key, "must be an array"));
    };
    let list = expect_str_list(text, items, val_at, full_key, elem_kind)?;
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
        state.equiv_replace =
            expect_rule_list(text, items, iat, "normalization.equivalences.replace")?;
        state.equiv_seen |= 4;
    }
    if let Some((items, iat)) = add {
        state.equiv_add = expect_rule_list(text, items, iat, "normalization.equivalences.add")?;
        state.equiv_seen |= 1;
    }
    if let Some((items, iat)) = remove {
        state.equiv_remove = expect_str_list(
            text,
            items,
            iat,
            "normalization.equivalences.remove",
            ListElemKind::Plain,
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
            mark_key_seen(state, 4, full_key, key_at, text)?;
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
            mark_key_seen(state, 5, full_key, key_at, text)?;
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
            mark_key_seen(state, 6, full_key, key_at, text)?;
            let s = expect_str(text, val, val_at, "normalization.case_locale")?;
            check_no_ws_tag(text, &s, val_at, "normalization.case_locale")?;
            state.delta.case_locale = Some(s);
        }
        "equivalences" => {
            mark_key_seen(state, 7, full_key, key_at, text)?;
            if state.equiv_mode == 1 || state.equiv_seen != 0 || (state.seen_tables & (1 << 2)) != 0
            {
                return Err(fail_msg(text, key_at, "equivalences defined twice"));
            }
            state.equiv_mode = 2;
            match val {
                Val::Array(items) => {
                    state.equiv_replace =
                        expect_rule_list(text, items, val_at, "normalization.equivalences")?;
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
    let key_at = state.key_at;
    let (target, key, full_key) = resolve_section(state.section, &raw_key, key_at, text)?;
    if matches!(
        target,
        Section::NormEquivArray | Section::NormEquivAddArray | Section::NormEquivReplaceArray
    ) {
        let Some((rule, _, _)) = state.cur_rule.as_mut() else {
            return Err(fail_msg(text, key_at, "no open rule table"));
        };
        return rule.set(text, &key, key_at, val);
    }

    match target {
        Section::Root => match key.as_str() {
            "format" => {
                mark_key_seen(state, 0, &full_key, key_at, text)?;
                state.format = Some((expect_str(text, val, val_at, "format")?, val_at));
            }
            "language" => {
                mark_key_seen(state, 1, &full_key, key_at, text)?;
                let s = expect_str(text, val, val_at, "language")?;
                check_no_ws_tag(text, &s, val_at, "language")?;
                state.delta.language = Some(s);
            }
            _ => return Err(err_unknown_key(text, key_at, &key)),
        },
        Section::Pack => match key.as_str() {
            "url" => {
                mark_key_seen(state, 2, &full_key, key_at, text)?;
                let s = expect_str(text, val, val_at, "pack.url")?;
                if s.trim().is_empty() {
                    return Err(fail_msg(text, val_at, "\"pack.url\" must not be empty"));
                }
                state.delta.pack_url = Some(s);
            }
            "sha256" => {
                mark_key_seen(state, 3, &full_key, key_at, text)?;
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
            _ => return Err(err_unknown_key(text, key_at, &full_key)),
        },
        Section::Norm => apply_norm_kv(state, &key, &full_key, val, key_at, val_at, text)?,
        Section::NormEquivTable => {
            if state.equiv_mode == 1 {
                return Err(fail_msg(
                    text,
                    key_at,
                    "equivalences cannot mix [[normalization.equivalences]] with delta or [table] forms",
                ));
            }
            state.equiv_mode = 2;
            let (kind_bit, field_bit) = match key.as_str() {
                "add" => (1u8, 8u8),
                "remove" => (2u8, 9u8),
                "replace" => (4u8, 10u8),
                _ => return Err(err_unknown_key(text, key_at, &full_key)),
            };
            mark_key_seen(state, field_bit, &full_key, key_at, text)?;
            if state.equiv_seen & kind_bit != 0 {
                return Err(err_dup_key(text, key_at, &full_key));
            }
            let Val::Array(items) = val else {
                return Err(err_field(text, val_at, &key, "must be an array"));
            };
            let (a, r, p) = match kind_bit {
                1 => (Some((items, val_at)), None, None),
                2 => (None, Some((items, val_at)), None),
                _ => (None, None, Some((items, val_at))),
            };
            set_equiv_delta(state, a, r, p, text)?;
        }
        Section::Seg => match key.as_str() {
            "joiners" => {
                mark_key_seen(state, 20, &full_key, key_at, text)?;
                apply_list_delta_val(
                    &mut state.joiners_parts,
                    val,
                    val_at,
                    text,
                    &full_key,
                    ListElemKind::SingleScalar,
                )?;
            }
            "strippable_edge_chars" => {
                mark_key_seen(state, 21, &full_key, key_at, text)?;
                apply_list_delta_val(
                    &mut state.edge_parts,
                    val,
                    val_at,
                    text,
                    &full_key,
                    ListElemKind::SingleScalar,
                )?;
            }
            _ => return Err(err_unknown_key(text, key_at, &full_key)),
        },
        Section::SegJoiners | Section::SegEdgeChars | Section::ContactLangsOrdered => {
            apply_list_delta_key(state, target, &key, &full_key, val, (key_at, val_at), text)?;
        }
        Section::NonWordRules => {
            if key == "all_caps_min_len" {
                mark_key_seen(state, 22, &full_key, key_at, text)?;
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
            let Some((slot, bit)) = nwr_bool_slot(&mut state.delta.non_word_rules, &key) else {
                return Err(err_unknown_key(text, key_at, &full_key));
            };
            if state.nwr_seen & bit != 0 {
                return Err(err_dup_key(text, key_at, &full_key));
            }
            state.nwr_seen |= bit;
            *slot = Some(expect_bool(text, val, val_at, &full_key)?);
        }
        Section::ContactLangs => match key.as_str() {
            "ordered" => {
                mark_key_seen(state, 23, &full_key, key_at, text)?;
                apply_list_delta_val(
                    &mut state.contact_parts,
                    val,
                    val_at,
                    text,
                    &full_key,
                    ListElemKind::NonWsTag,
                )?;
            }
            _ => return Err(err_unknown_key(text, key_at, &full_key)),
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
                return Err(fail_msg(text, val_at, "invalid inline table entry"));
            }
            let k = std::mem::take(key);
            let kat = *key_at;
            *seen_sep = false;
            match kind {
                InlineKind::Rule(r) => r.set(text, &k, kat, val),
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
                        _ => return Err(err_unknown_key(text, kat, &k)),
                    };
                    if *seen & bit != 0 {
                        return Err(err_dup_key(text, kat, &k));
                    }
                    *seen |= bit;
                    let Val::Array(items) = val else {
                        return Err(err_field(text, val_at, &k, "must be an array"));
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
    let finished = rule.finish(text, at)?;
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
        return Err(fail_msg(
            text,
            at,
            "\"normalization.equivalences\" exceeds max equivalence rules",
        ));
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
                    return Err(fail_msg(text, state.key_at, "key has no value"));
                }
            }
            EventKind::StdTableOpen | EventKind::ArrayTableOpen => {
                flush_rule(state, text)?;
                in_header = true;
                header_buf.clear();
            }
            EventKind::StdTableClose => {
                in_header = false;
                let Some((next, bit)) = Section::from_table(&header_buf) else {
                    return Err(fail_parts(
                        text,
                        span.start(),
                        &["unknown table [", &header_buf, "]"],
                    ));
                };
                if state.seen_tables & bit != 0 {
                    return Err(fail_parts(
                        text,
                        span.start(),
                        &["table [", &header_buf, "] is given twice"],
                    ));
                }
                state.seen_tables |= bit;
                if next == Section::NormEquivTable {
                    if state.equiv_mode == 1 || (state.seen_keys & (1u32 << 7)) != 0 {
                        return Err(fail_msg(
                            text,
                            span.start(),
                            "equivalences cannot be both [[array]] and [table]",
                        ));
                    }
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
                            return Err(fail_msg(
                                text,
                                span.start(),
                                "equivalences cannot mix [[normalization.equivalences]] with delta or [table] forms",
                            ));
                        }
                        state.equiv_mode = 1;
                        (Section::NormEquivArray, 0)
                    }
                    "normalization.equivalences.add" => {
                        if state.equiv_mode == 1
                            || (state.seen_keys & ((1u32 << 7) | (1u32 << 8))) != 0
                        {
                            return Err(fail_msg(
                                text,
                                span.start(),
                                "normalization.equivalences.add conflicts with an earlier definition",
                            ));
                        }
                        state.equiv_mode = 2;
                        (Section::NormEquivAddArray, 1)
                    }
                    "normalization.equivalences.replace" => {
                        if state.equiv_mode == 1
                            || (state.seen_keys & ((1u32 << 7) | (1u32 << 10))) != 0
                        {
                            return Err(fail_msg(
                                text,
                                span.start(),
                                "normalization.equivalences.replace conflicts with an earlier definition",
                            ));
                        }
                        state.equiv_mode = 2;
                        (Section::NormEquivReplaceArray, 2)
                    }
                    _ => {
                        return Err(fail_parts(
                            text,
                            span.start(),
                            &["unknown table [[", &header_buf, "]]"],
                        ))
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
                let val = decode_scalar(text, raw(event.encoding()), span)?;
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
    if text.len() > MAX_TEXT_POLICY_BYTES {
        return Err(refuse_parts(&[
            "text policy exceeds the maximum allowed byte limit",
        ]));
    }
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let events = lex_and_parse(WHAT, text)?;

    let mut state = State::default();
    feed_events(text, &events, &mut state)?;

    if !state.key_buf.is_empty() || state.doc_seen_sep {
        return Err(fail_msg(text, state.key_at, "key has no value"));
    }
    flush_rule(&mut state, text)?;

    let Some((format, format_at)) = state.format else {
        return Err(refuse_parts(&[
            "text policy: \"format\" is missing; expected \"",
            TEXT_POLICY_FORMAT,
            "\"",
        ]));
    };
    if format != TEXT_POLICY_FORMAT {
        return Err(fail_parts(
            text,
            format_at,
            &[
                "format \"",
                &format,
                "\" is not the supported \"",
                TEXT_POLICY_FORMAT,
                "\"",
            ],
        ));
    }

    if state.equiv_seen & 4 != 0 && state.equiv_seen & 3 != 0 {
        return Err(refuse_parts(&[
            "text policy: \"normalization.equivalences\" cannot combine \"replace\" with \"add\" or \"remove\"",
        ]));
    }
    if state.equiv_seen != 0 {
        if state.equiv_mode == 1 {
            validate_equivalence_uniqueness(text, None, &state.equiv_list)?;
            state.delta.equivalences = Some(EquivalencesDelta::Replace(state.equiv_list));
        } else if state.equiv_seen & 4 != 0 {
            validate_equivalence_uniqueness(text, None, &state.equiv_replace)?;
            state.delta.equivalences = Some(EquivalencesDelta::Replace(state.equiv_replace));
        } else {
            validate_equivalence_uniqueness(text, None, &state.equiv_add)?;
            state.delta.equivalences = Some(EquivalencesDelta::Modify {
                add: state.equiv_add,
                remove: state.equiv_remove,
            });
        }
    }

    state.delta.joiners = state.joiners_parts.finish(text, "segmentation.joiners")?;
    state.delta.strippable_edge_chars = state
        .edge_parts
        .finish(text, "segmentation.strippable_edge_chars")?;
    state.delta.contact_languages = state
        .contact_parts
        .finish(text, "contact_languages.ordered")?;

    Ok(state.delta)
}
