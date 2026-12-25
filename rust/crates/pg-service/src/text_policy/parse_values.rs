//! Value decoders, parser state, and validation error helpers for `pangloss-text-policy/v1`.

use toml_parser::decoder::{IntegerRadix, ScalarKind};
use toml_parser::{ParseError, Raw, Span};

use crate::envelope::{ErrorBody, ErrorCode};
use crate::toml_doc::fail_str;

use super::{
    EquivalenceRule, ListDelta, TextPolicyDelta, TextPolicyValidationError, MAX_EQUIVALENCES,
    MAX_LIST_ENTRIES,
};

/// Result of parsing a text-policy document in multi-error validation mode.
pub(crate) struct ValidationParse {
    pub delta: TextPolicyDelta,
    pub errors: Vec<TextPolicyValidationError>,
    pub language_pos: Option<(usize, usize)>,
}

/// Computes 1-based `(line, column)` where `column` counts Unicode scalar values.
pub(crate) fn line_col(text: &str, at: usize) -> (usize, usize) {
    let mut end = at.min(text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let before = &text[..end];
    let line = before.matches('\n').count() + 1;
    let column = before.rsplit('\n').next().map_or(0, |l| l.chars().count()) + 1;
    (line, column)
}

/// Converts an `ErrorBody` (with optional `line`/`column` fields) into a [`TextPolicyValidationError`].
pub(crate) fn error_body_to_validation(
    err: ErrorBody,
    key: Option<String>,
) -> TextPolicyValidationError {
    let line = err
        .fields
        .get("line")
        .and_then(|v| v.as_u64())
        .and_then(|v| usize::try_from(v).ok());
    let column = err
        .fields
        .get("column")
        .and_then(|v| v.as_u64())
        .and_then(|v| usize::try_from(v).ok());
    TextPolicyValidationError {
        message: err.message,
        line,
        column,
        key,
    }
}

pub(super) const WHAT: &str = "text policy";

#[inline(never)]
pub(super) fn concat_parts(parts: &[&str]) -> String {
    let cap: usize = parts.iter().map(|s| s.len()).sum();
    let mut out = String::with_capacity(cap);
    for p in parts {
        out.push_str(p);
    }
    out
}

#[inline(never)]
pub(super) fn fail_msg(text: &str, at: usize, msg: &str) -> ErrorBody {
    fail_str(WHAT, text, at, msg)
}

#[inline(never)]
pub(super) fn fail_parts(text: &str, at: usize, parts: &[&str]) -> ErrorBody {
    fail_str(WHAT, text, at, &concat_parts(parts))
}

#[inline(never)]
pub(super) fn err_unknown_key(text: &str, at: usize, key: &str) -> ErrorBody {
    fail_parts(text, at, &["unknown key \"", key, "\""])
}

#[inline(never)]
pub(super) fn err_dup_key(text: &str, at: usize, key: &str) -> ErrorBody {
    fail_parts(text, at, &["key \"", key, "\" is given twice"])
}

#[inline(never)]
pub(super) fn err_field(text: &str, at: usize, field: &str, suffix: &str) -> ErrorBody {
    fail_parts(text, at, &["\"", field, "\" ", suffix])
}

#[inline(never)]
pub(super) fn refuse_parts(parts: &[&str]) -> ErrorBody {
    ErrorBody::new(ErrorCode::BadRequest, concat_parts(parts))
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum Section {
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
    pub(super) fn name(self) -> &'static str {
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

    pub(super) fn from_table(name: &str) -> Option<(Self, u16)> {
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
pub(super) struct PartialRule {
    id: Option<String>,
    from: Option<String>,
    to: Option<String>,
    note: Option<String>,
    seen: u8,
}

impl PartialRule {
    pub(super) fn set(
        &mut self,
        text: &str,
        key: &str,
        at: usize,
        val: Val,
    ) -> Result<(), ErrorBody> {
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

    pub(super) fn finish(self, text: &str, at: usize) -> Result<EquivalenceRule, ErrorBody> {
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

pub(super) enum Val {
    Str(String),
    Bool(bool),
    Int(Option<usize>),
    Array(Vec<(Val, usize)>),
    Inline(InlineKind),
}

pub(super) enum InlineKind {
    Rule(PartialRule),
    Delta {
        add: Option<(Vec<(Val, usize)>, usize)>,
        remove: Option<(Vec<(Val, usize)>, usize)>,
        replace: Option<(Vec<(Val, usize)>, usize)>,
        seen: u8,
    },
}

pub(super) enum Frame {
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
pub(super) struct State {
    pub(super) collect: bool,
    pub(super) skip_section: bool,
    pub(super) lang_at: Option<usize>,
    pub(super) errors: Vec<TextPolicyValidationError>,
    pub(super) section: Section,
    pub(super) key_buf: String,
    pub(super) key_at: usize,
    pub(super) doc_seen_sep: bool,
    pub(super) delta: TextPolicyDelta,
    pub(super) seen_keys: u32,
    pub(super) seen_tables: u16,
    pub(super) format: Option<(String, usize)>,
    pub(super) nwr_seen: u16,
    pub(super) equiv_mode: u8,
    pub(super) equiv_list: Vec<EquivalenceRule>,
    pub(super) equiv_add: Vec<EquivalenceRule>,
    pub(super) equiv_remove: Vec<String>,
    pub(super) equiv_replace: Vec<EquivalenceRule>,
    pub(super) equiv_seen: u8,
    pub(super) cur_rule: Option<(PartialRule, usize, u8)>,
    pub(super) joiners_parts: ListParts,
    pub(super) edge_parts: ListParts,
    pub(super) contact_parts: ListParts,
}

impl State {
    pub(super) fn record(&mut self, err: ErrorBody, key: Option<String>) -> Result<(), ErrorBody> {
        if self.collect {
            self.errors.push(error_body_to_validation(err, key));
            Ok(())
        } else {
            Err(err)
        }
    }

    pub(super) fn current_key_for_error(&self) -> Option<String> {
        if self.key_buf.is_empty() {
            return None;
        }
        let prefix = self.section.name();
        Some(if prefix.is_empty() {
            self.key_buf.clone()
        } else {
            concat_parts(&[prefix, ".", &self.key_buf])
        })
    }
}

#[derive(Default)]
pub(super) struct ListParts {
    pub(super) add: Option<Vec<String>>,
    pub(super) remove: Option<Vec<String>>,
    pub(super) replace: Option<Vec<String>>,
    pub(super) at: usize,
}

impl ListParts {
    pub(super) fn set(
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

    pub(super) fn finish(self, text: &str, field: &str) -> Result<Option<ListDelta>, ErrorBody> {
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

pub(super) fn decode_scalar(text: &str, raw: Raw<'_>, span: Span) -> Result<Val, ErrorBody> {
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
pub(super) fn expect_str(text: &str, val: Val, at: usize, key: &str) -> Result<String, ErrorBody> {
    match val {
        Val::Str(s) => Ok(s),
        _ => Err(err_field(text, at, key, "must be a string")),
    }
}

#[inline(never)]
pub(super) fn expect_bool(text: &str, val: Val, at: usize, key: &str) -> Result<bool, ErrorBody> {
    match val {
        Val::Bool(b) => Ok(b),
        _ => Err(err_field(text, at, key, "must be a boolean")),
    }
}

#[derive(Clone, Copy)]
pub(super) enum ListElemKind {
    Plain,
    NonWsTag,
    SingleScalar,
}

#[inline(never)]
pub(super) fn expect_str_list(
    text: &str,
    items: Vec<(Val, usize)>,
    at: usize,
    field: &str,
    elem_kind: ListElemKind,
    errors: &mut Option<&mut Vec<TextPolicyValidationError>>,
) -> Result<Vec<String>, ErrorBody> {
    if items.len() > MAX_LIST_ENTRIES {
        let err = err_field(text, at, field, "exceeds max list entries");
        if let Some(errs) = errors.as_deref_mut() {
            errs.push(error_body_to_validation(err, Some(field.to_string())));
            return Ok(Vec::new());
        }
        return Err(err);
    }
    let mut out = Vec::with_capacity(items.len());
    for (v, vat) in items {
        let s = match expect_str(text, v, vat, field) {
            Ok(s) => s,
            Err(err) => {
                if let Some(errs) = errors.as_deref_mut() {
                    errs.push(error_body_to_validation(err, Some(field.to_string())));
                    continue;
                }
                return Err(err);
            }
        };
        let valid = match elem_kind {
            ListElemKind::Plain => !s.is_empty(),
            ListElemKind::NonWsTag => {
                !s.is_empty() && s == s.trim() && !s.chars().any(char::is_whitespace)
            }
            ListElemKind::SingleScalar => s.chars().count() == 1,
        };
        if !valid {
            let err = fail_parts(
                text,
                vat,
                &["\"", field, "\" has invalid entry \"", &s, "\""],
            );
            if let Some(errs) = errors.as_deref_mut() {
                errs.push(error_body_to_validation(err, Some(field.to_string())));
                continue;
            }
            return Err(err);
        }
        out.push(s);
    }
    Ok(out)
}

#[inline(never)]
pub(super) fn expect_rule_list(
    text: &str,
    items: Vec<(Val, usize)>,
    at: usize,
    field: &str,
    errors: &mut Option<&mut Vec<TextPolicyValidationError>>,
) -> Result<Vec<EquivalenceRule>, ErrorBody> {
    if items.len() > MAX_EQUIVALENCES {
        let err = fail_parts(text, at, &["\"", field, "\" exceeds max equivalence rules"]);
        if let Some(errs) = errors.as_deref_mut() {
            errs.push(error_body_to_validation(err, Some(field.to_string())));
            return Ok(Vec::new());
        }
        return Err(err);
    }
    let mut out = Vec::with_capacity(items.len());
    for (v, vat) in items {
        let Val::Inline(InlineKind::Rule(rule)) = v else {
            let err = fail_parts(text, vat, &["\"", field, "\" entries must be rule tables"]);
            if let Some(errs) = errors.as_deref_mut() {
                errs.push(error_body_to_validation(err, Some(field.to_string())));
                continue;
            }
            return Err(err);
        };
        match rule.finish(text, vat) {
            Ok(done) => out.push(done),
            Err(err) => {
                if let Some(errs) = errors.as_deref_mut() {
                    errs.push(error_body_to_validation(err, Some(field.to_string())));
                    continue;
                }
                return Err(err);
            }
        }
    }
    if let Some(errs) = errors.as_deref_mut() {
        check_equivalence_uniqueness(text, Some(at), &out, Some(field), Some(errs))?;
    } else {
        validate_equivalence_uniqueness(text, Some(at), &out)?;
    }
    Ok(out)
}

/// Ensures equivalence rule `id` and `from` fields are unique within a rule list.
#[inline(never)]
pub(crate) fn validate_equivalence_uniqueness(
    text: &str,
    at: Option<usize>,
    rules: &[EquivalenceRule],
) -> Result<(), ErrorBody> {
    check_equivalence_uniqueness(text, at, rules, None, None)
}

#[inline(never)]
pub(super) fn check_equivalence_uniqueness(
    text: &str,
    at: Option<usize>,
    rules: &[EquivalenceRule],
    key: Option<&str>,
    mut errors: Option<&mut Vec<TextPolicyValidationError>>,
) -> Result<(), ErrorBody> {
    let make_err = |parts: &[&str]| match at {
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
                let err = make_err(&["duplicate equivalence id \"", &r.id, "\""]);
                if let Some(errs) = errors.as_deref_mut() {
                    errs.push(error_body_to_validation(err, key.map(str::to_string)));
                    break;
                }
                return Err(err);
            }
            if prev.from == r.from {
                let err = make_err(&["duplicate equivalence \"from\" \"", &r.from, "\""]);
                if let Some(errs) = errors.as_deref_mut() {
                    errs.push(error_body_to_validation(err, key.map(str::to_string)));
                    break;
                }
                return Err(err);
            }
        }
    }
    Ok(())
}
