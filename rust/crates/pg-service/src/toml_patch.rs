//! Shared lossless, comment-preserving TOML byte-span splicer built on `toml_parser`. Edits operate on non-overlapping byte spans while leaving comments, blank lines, indentation, line endings, leading UTF-8 BOM, and untouched formatting byte-for-byte intact.

use std::collections::BTreeSet;

use toml_parser::decoder::Encoding;
use toml_parser::parser::{Event, EventKind};
use toml_parser::{ParseError, Raw, Span};

use crate::envelope::{ErrorBody, ErrorCode};
use crate::toml_doc::{fail_str, key_text, lex_and_parse};

/// Strips a leading UTF-8 BOM (`\u{feff}`), returning whether one was present.
pub(crate) fn strip_bom(text: &str) -> (bool, &str) {
    match text.strip_prefix('\u{feff}') {
        Some(rest) => (true, rest),
        None => (false, text),
    }
}

/// Restores a leading UTF-8 BOM when `has_bom` is `true`.
pub(crate) fn restore_bom(has_bom: bool, text: String) -> String {
    if has_bom {
        let mut out = String::with_capacity(text.len() + 3);
        out.push('\u{feff}');
        out.push_str(&text);
        out
    } else {
        text
    }
}

/// Detects the dominant line ending in `text`: `"\r\n"` if present, else `"\n"`.
pub(crate) fn detect_eol(text: &str) -> &'static str {
    if text.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    }
}

/// One byte-range replacement on a UTF-8 TOML source string.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SpanEdit {
    pub start: usize,
    pub end: usize,
    pub replacement: String,
}

impl SpanEdit {
    pub(crate) fn replace(start: usize, end: usize, replacement: impl Into<String>) -> Self {
        Self {
            start,
            end,
            replacement: replacement.into(),
        }
    }

    pub(crate) fn insert(at: usize, text: impl Into<String>) -> Self {
        Self::replace(at, at, text)
    }

    pub(crate) fn delete(start: usize, end: usize) -> Self {
        Self::replace(start, end, String::new())
    }
}

/// Applies non-overlapping `SpanEdit`s in one O(N + M log M) pass, preserving order for equal-offset inserts.
pub(crate) fn apply_edits(text: &str, edits: &[SpanEdit]) -> Result<String, ErrorBody> {
    if edits.is_empty() {
        return Ok(text.to_string());
    }
    let mut order: Vec<(usize, &SpanEdit)> = edits.iter().enumerate().collect();
    order.sort_by_key(|(idx, e)| (e.start, e.end, *idx));

    let mut delta: isize = 0;
    let mut cursor = 0usize;
    for (_, edit) in &order {
        if edit.start > edit.end
            || edit.end > text.len()
            || !text.is_char_boundary(edit.start)
            || !text.is_char_boundary(edit.end)
        {
            return Err(ErrorBody::new(
                ErrorCode::Internal,
                format!(
                    "toml patch edit span {}..{} is out of bounds for length {}",
                    edit.start,
                    edit.end,
                    text.len()
                ),
            ));
        }
        if edit.start < cursor {
            return Err(ErrorBody::new(
                ErrorCode::Internal,
                format!(
                    "toml patch edit span {}..{} overlaps previous edit ending at {cursor}",
                    edit.start, edit.end
                ),
            ));
        }
        cursor = edit.end;
        delta += edit.replacement.len() as isize - (edit.end - edit.start) as isize;
    }

    let capacity = (text.len() as isize + delta).max(0) as usize;
    let mut out = String::with_capacity(capacity);
    let mut pos = 0usize;
    for (_, edit) in order {
        out.push_str(&text[pos..edit.start]);
        out.push_str(&edit.replacement);
        pos = edit.end;
    }
    out.push_str(&text[pos..]);
    Ok(out)
}

/// Returns `(line_start, line_end_after_eol)` for the line containing byte `offset`.
pub(crate) fn line_bounds(text: &str, offset: usize) -> (usize, usize) {
    let mut clamped = offset.min(text.len());
    while !text.is_char_boundary(clamped) {
        clamped -= 1;
    }
    let start = text[..clamped].rfind('\n').map_or(0, |idx| idx + 1);
    let end = text[clamped..]
        .find('\n')
        .map_or(text.len(), |rel| clamped + rel + 1);
    (start, end)
}

/// Returns the leading horizontal whitespace (`' '` / `'\t'`) on the line containing `offset`.
pub(crate) fn line_indent(text: &str, offset: usize) -> &str {
    let (start, _) = line_bounds(text, offset);
    let rest = &text[start..];
    let len = rest
        .bytes()
        .take_while(|b| *b == b' ' || *b == b'\t')
        .count();
    &rest[..len]
}

fn is_horizontal_ws(s: &str) -> bool {
    s.bytes().all(|b| b == b' ' || b == b'\t')
}

fn is_line_tail_empty(s: &str) -> bool {
    s.bytes()
        .all(|b| b == b' ' || b == b'\t' || b == b'\r' || b == b'\n')
}

/// Decodes a `toml_parser` scalar event into a `String`, returning `#1586` `line`/`column` on error.
pub(crate) fn decode_scalar_string(
    what: &str,
    text: &str,
    span: Span,
    encoding: Option<Encoding>,
) -> Result<String, ErrorBody> {
    let raw = Raw::new_unchecked(&text[span.start()..span.end()], encoding, span);
    let mut out = String::new();
    let mut errors: Vec<ParseError> = Vec::new();
    let _ = raw.decode_scalar(&mut out, &mut errors);
    match errors.first() {
        None => Ok(out),
        Some(e) => Err(fail_str(
            what,
            text,
            e.unexpected().map_or(span.start(), |s| s.start()),
            e.description(),
        )),
    }
}

/// A parsed `[table]` or `[[array.of.tables]]` header and its body byte range.
#[derive(Debug, Clone)]
#[allow(dead_code)]
pub(crate) struct TableHeader {
    pub path: Vec<String>,
    pub is_array_table: bool,
    pub open: usize,
    pub close: usize,
    pub body_start: usize,
    pub body_end: usize,
}

/// Span information for one TOML value.
#[derive(Debug, Clone)]
#[allow(dead_code)]
pub(crate) enum ValueSpan {
    Scalar {
        span: Span,
        encoding: Option<Encoding>,
    },
    Array {
        open: usize,
        close: usize,
        elements: Vec<ArrayItem>,
    },
    InlineTable {
        open: usize,
        close: usize,
        entries: Vec<KeyValue>,
    },
}

impl ValueSpan {
    pub(crate) fn span(&self) -> Span {
        match self {
            ValueSpan::Scalar { span, .. } => *span,
            ValueSpan::Array { open, close, .. } | ValueSpan::InlineTable { open, close, .. } => {
                Span::new_unchecked(*open, *close + 1)
            }
        }
    }
}

/// One element inside a TOML array and its optional trailing comma span.
#[derive(Debug, Clone)]
pub(crate) struct ArrayItem {
    pub value: ValueSpan,
    pub comma_span: Option<Span>,
}

/// One key-value assignment (top-level, in a `[table]`, or inside an inline table).
#[derive(Debug, Clone)]
#[allow(dead_code)]
pub(crate) struct KeyValue {
    pub table: Vec<String>,
    pub key_path: Vec<String>,
    pub key_span: Span,
    pub eq_span: Span,
    pub value: ValueSpan,
    pub trailing_comma: Option<Span>,
}

#[allow(dead_code)]
impl KeyValue {
    pub(crate) fn is_dotted(&self) -> bool {
        self.key_path.len() > 1
    }

    pub(crate) fn full_path(&self) -> Vec<&str> {
        self.table
            .iter()
            .chain(self.key_path.iter())
            .map(String::as_str)
            .collect()
    }
}

/// Structural view of a TOML document preserving exact byte spans for splicing.
#[derive(Debug, Clone)]
#[allow(dead_code)]
pub(crate) struct ParsedToml {
    pub tables: Vec<TableHeader>,
    pub entries: Vec<KeyValue>,
    pub comments: Vec<Span>,
}

impl ParsedToml {
    pub(crate) fn parse(what: &str, text: &str) -> Result<Self, ErrorBody> {
        let events = lex_and_parse(what, text)?;
        let comments = events
            .iter()
            .filter(|e| e.kind() == EventKind::Comment)
            .map(Event::span)
            .collect();
        let mut cursor = EventCursor {
            what,
            text,
            events: &events,
            idx: 0,
        };
        let mut tables: Vec<TableHeader> = Vec::new();
        let mut entries: Vec<KeyValue> = Vec::new();
        let mut current_table: Vec<String> = Vec::new();

        while let Some(event) = cursor.peek() {
            match event.kind() {
                EventKind::Whitespace | EventKind::Comment | EventKind::Newline => {
                    cursor.idx += 1;
                }
                EventKind::StdTableOpen | EventKind::ArrayTableOpen => {
                    let is_array_table = event.kind() == EventKind::ArrayTableOpen;
                    let open = event.span().start();
                    cursor.idx += 1;
                    let (path, _) = cursor.read_key_path()?;
                    cursor.skip_inline_ws();
                    let close_kind = if is_array_table {
                        EventKind::ArrayTableClose
                    } else {
                        EventKind::StdTableClose
                    };
                    let close_event = cursor.expect(close_kind, "closing table bracket")?;
                    let close = close_event.span().end() - 1;
                    let (_, line_end) = line_bounds(text, close);
                    if let Some(prev) = tables.last_mut() {
                        prev.body_end = line_bounds(text, open).0;
                    }
                    current_table = path.clone();
                    tables.push(TableHeader {
                        path,
                        is_array_table,
                        open,
                        close,
                        body_start: line_end,
                        body_end: text.len(),
                    });
                }
                EventKind::SimpleKey => {
                    let kv = cursor.read_key_value(&current_table)?;
                    entries.push(kv);
                }
                EventKind::Error => {
                    return Err(fail_str(
                        what,
                        text,
                        event.span().start(),
                        "invalid TOML syntax",
                    ));
                }
                _ => {
                    return Err(fail_str(
                        what,
                        text,
                        event.span().start(),
                        "unexpected TOML token",
                    ));
                }
            }
        }

        Ok(Self {
            tables,
            entries,
            comments,
        })
    }
}

struct EventCursor<'a> {
    what: &'a str,
    text: &'a str,
    events: &'a [Event],
    idx: usize,
}

impl<'a> EventCursor<'a> {
    fn peek(&self) -> Option<&'a Event> {
        self.events.get(self.idx)
    }

    fn skip_trivia(&mut self) {
        while let Some(e) = self.peek() {
            match e.kind() {
                EventKind::Whitespace | EventKind::Comment | EventKind::Newline => self.idx += 1,
                _ => break,
            }
        }
    }

    fn skip_inline_ws(&mut self) {
        while let Some(e) = self.peek() {
            if e.kind() == EventKind::Whitespace {
                self.idx += 1;
            } else {
                break;
            }
        }
    }

    fn expect(&mut self, kind: EventKind, label: &str) -> Result<&'a Event, ErrorBody> {
        match self.peek() {
            Some(e) if e.kind() == kind => {
                self.idx += 1;
                Ok(e)
            }
            Some(e) => Err(fail_str(
                self.what,
                self.text,
                e.span().start(),
                &format!("expected {label}"),
            )),
            None => Err(fail_str(
                self.what,
                self.text,
                self.text.len(),
                &format!("expected {label}"),
            )),
        }
    }

    fn read_key_path(&mut self) -> Result<(Vec<String>, Span), ErrorBody> {
        let mut segments = Vec::new();
        let mut start = None;
        let mut end;
        loop {
            self.skip_inline_ws();
            let ev = self.expect(EventKind::SimpleKey, "key")?;
            let span = ev.span();
            if start.is_none() {
                start = Some(span.start());
            }
            end = span.end();
            let raw = Raw::new_unchecked(&self.text[span.start()..span.end()], ev.encoding(), span);
            segments.push(key_text(self.what, self.text, raw, span)?);
            self.skip_inline_ws();
            if matches!(self.peek().map(Event::kind), Some(EventKind::KeySep)) {
                self.idx += 1;
            } else {
                break;
            }
        }
        Ok((segments, Span::new_unchecked(start.unwrap_or(0), end)))
    }

    fn read_key_value(&mut self, table: &[String]) -> Result<KeyValue, ErrorBody> {
        let (key_path, key_span) = self.read_key_path()?;
        self.skip_inline_ws();
        let eq_span = self.expect(EventKind::KeyValSep, "'='")?.span();
        self.skip_inline_ws();
        let value = self.read_value()?;
        Ok(KeyValue {
            table: table.to_vec(),
            key_path,
            key_span,
            eq_span,
            value,
            trailing_comma: None,
        })
    }

    fn read_value(&mut self) -> Result<ValueSpan, ErrorBody> {
        let Some(ev) = self.peek() else {
            return Err(fail_str(
                self.what,
                self.text,
                self.text.len(),
                "expected value",
            ));
        };
        match ev.kind() {
            EventKind::Scalar => {
                self.idx += 1;
                Ok(ValueSpan::Scalar {
                    span: ev.span(),
                    encoding: ev.encoding(),
                })
            }
            EventKind::ArrayOpen => {
                let open = ev.span().start();
                self.idx += 1;
                let mut elements = Vec::new();
                loop {
                    self.skip_trivia();
                    match self.peek().map(Event::kind) {
                        Some(EventKind::ArrayClose) => {
                            let close = self.events[self.idx].span().start();
                            self.idx += 1;
                            return Ok(ValueSpan::Array {
                                open,
                                close,
                                elements,
                            });
                        }
                        Some(_) => {
                            let value = self.read_value()?;
                            self.skip_trivia();
                            let comma_span = if matches!(
                                self.peek().map(Event::kind),
                                Some(EventKind::ValueSep)
                            ) {
                                let s = self.events[self.idx].span();
                                self.idx += 1;
                                Some(s)
                            } else {
                                None
                            };
                            elements.push(ArrayItem { value, comma_span });
                        }
                        None => {
                            return Err(fail_str(
                                self.what,
                                self.text,
                                self.text.len(),
                                "unterminated array",
                            ));
                        }
                    }
                }
            }
            EventKind::InlineTableOpen => {
                let open = ev.span().start();
                self.idx += 1;
                let mut entries = Vec::new();
                loop {
                    self.skip_trivia();
                    match self.peek().map(Event::kind) {
                        Some(EventKind::InlineTableClose) => {
                            let close = self.events[self.idx].span().start();
                            self.idx += 1;
                            return Ok(ValueSpan::InlineTable {
                                open,
                                close,
                                entries,
                            });
                        }
                        Some(EventKind::SimpleKey) => {
                            let mut kv = self.read_key_value(&[])?;
                            self.skip_trivia();
                            if matches!(self.peek().map(Event::kind), Some(EventKind::ValueSep)) {
                                kv.trailing_comma = Some(self.events[self.idx].span());
                                self.idx += 1;
                            }
                            entries.push(kv);
                        }
                        Some(_) => {
                            return Err(fail_str(
                                self.what,
                                self.text,
                                self.events[self.idx].span().start(),
                                "unexpected token in inline table",
                            ));
                        }
                        None => {
                            return Err(fail_str(
                                self.what,
                                self.text,
                                self.text.len(),
                                "unterminated inline table",
                            ));
                        }
                    }
                }
            }
            _ => Err(fail_str(
                self.what,
                self.text,
                ev.span().start(),
                "expected value",
            )),
        }
    }
}

/// Plans non-overlapping `SpanEdit`s to remove `remove_indices` and insert sorted `(key, literal)` pairs into an array, preserving comments, layout, indentation, untouched raw spellings, and EOL style.
#[allow(clippy::too_many_arguments)]
pub(crate) fn plan_string_array_edits(
    text: &str,
    eol: &str,
    open: usize,
    close: usize,
    elements: &[ArrayItem],
    item_keys: &[String],
    remove_indices: &BTreeSet<usize>,
    inserts: &[(String, String)],
    comments: &[Span],
) -> Vec<SpanEdit> {
    if remove_indices.is_empty() && inserts.is_empty() {
        return Vec::new();
    }
    let has_comments = comments
        .iter()
        .any(|c| c.start() > open && c.end() <= close);
    let surviving: Vec<usize> = (0..elements.len())
        .filter(|i| !remove_indices.contains(i))
        .collect();

    if surviving.is_empty() && inserts.is_empty() && !has_comments {
        return vec![SpanEdit::replace(open, close + 1, "[]")];
    }

    let inner = &text[open + 1..close];
    let is_multiline = has_comments || inner.contains('\n');
    let base_indent = line_indent(text, open);
    let default_item_indent = format!("{base_indent}  ");

    if elements.is_empty() {
        if !is_multiline {
            let mut rendered = String::from("[");
            rendered.push_str(eol);
            for (_, literal) in inserts {
                rendered.push_str(&default_item_indent);
                rendered.push_str(literal);
                rendered.push(',');
                rendered.push_str(eol);
            }
            rendered.push_str(base_indent);
            rendered.push(']');
            return vec![SpanEdit::replace(open, close + 1, rendered)];
        }
        let items: String = inserts
            .iter()
            .map(|(_, lit)| format!("{default_item_indent}{lit},{eol}"))
            .collect();
        let (cls, _) = line_bounds(text, close);
        return if is_horizontal_ws(&text[cls..close]) {
            vec![SpanEdit::insert(cls, items)]
        } else {
            vec![SpanEdit::insert(
                close,
                format!("{eol}{items}{base_indent}"),
            )]
        };
    }

    if !is_multiline {
        let first_span = elements[0].value.span();
        let lead_ws = &text[open + 1..first_span.start()];
        let last_elem = elements.last().expect("elements is non-empty");
        let last_end = last_elem
            .comma_span
            .map_or(last_elem.value.span().end(), |c| c.end());
        let trail_ws = &text[last_end..close];
        let has_trailing_comma = last_elem.comma_span.is_some();
        let sep = if elements.len() >= 2 {
            match elements[0].comma_span {
                Some(cs) => {
                    let between = &text[cs.end()..elements[1].value.span().start()];
                    format!(",{between}")
                }
                None => ", ".to_string(),
            }
        } else {
            ", ".to_string()
        };

        let mut parts: Vec<&str> = Vec::with_capacity(surviving.len() + inserts.len());
        let mut ins_pos = 0usize;
        for &idx in &surviving {
            while ins_pos < inserts.len() && inserts[ins_pos].0.as_str() < item_keys[idx].as_str() {
                parts.push(&inserts[ins_pos].1);
                ins_pos += 1;
            }
            let s = elements[idx].value.span();
            parts.push(&text[s.start()..s.end()]);
        }
        while ins_pos < inserts.len() {
            parts.push(&inserts[ins_pos].1);
            ins_pos += 1;
        }

        let mut rendered = String::new();
        rendered.push_str(lead_ws);
        rendered.push_str(&parts.join(&sep));
        if has_trailing_comma && !parts.is_empty() {
            rendered.push(',');
        }
        rendered.push_str(trail_ws);
        return vec![SpanEdit::replace(open + 1, close, rendered)];
    }

    // Multiline or comment-bearing array.
    let item_indent = elements
        .iter()
        .find_map(|el| {
            let s = el.value.span().start();
            let (ls, _) = line_bounds(text, s);
            is_horizontal_ws(&text[ls..s]).then_some(&text[ls..s])
        })
        .unwrap_or(&default_item_indent);

    let mut edits = Vec::new();
    let mut removed_comma_of: BTreeSet<usize> = BTreeSet::new();

    // 1. Removals.
    for &idx in remove_indices {
        let elem = &elements[idx];
        let span = elem.value.span();
        let end_after_comma = elem.comma_span.map_or(span.end(), |c| c.end());
        let (ls, _) = line_bounds(text, span.start());
        let (_, le) = line_bounds(text, end_after_comma);
        let shares_bracket = (ls <= open && open < le) || (ls <= close && close < le);
        let leading_only_ws = is_horizontal_ws(&text[ls..span.start()]);
        let tail_empty = is_line_tail_empty(&text[end_after_comma..le]);
        let has_comment_before_comma = elem.comma_span.is_some_and(|cs| {
            comments
                .iter()
                .any(|c| c.start() >= span.end() && c.end() <= cs.start())
        });

        if has_comment_before_comma {
            edits.push(SpanEdit::delete(span.start(), span.end()));
            if let Some(cs) = elem.comma_span {
                let (cls, cle) = line_bounds(text, cs.start());
                let comma_shares_bracket =
                    (cls <= open && open < cle) || (cls <= close && close < cle);
                if is_horizontal_ws(&text[cls..cs.start()])
                    && is_line_tail_empty(&text[cs.end()..cle])
                    && !comma_shares_bracket
                {
                    edits.push(SpanEdit::delete(cls, cle));
                } else {
                    edits.push(SpanEdit::delete(cs.start(), cs.end()));
                }
            }
        } else if leading_only_ws && tail_empty && !shares_bracket {
            edits.push(SpanEdit::delete(ls, le));
        } else if elem.comma_span.is_none()
            && idx > 0
            && !leading_only_ws
            && !remove_indices.contains(&(idx - 1))
            && line_bounds(text, elements[idx - 1].value.span().end()).0 == ls
        {
            // Last element on the same line as a surviving previous element without trailing comma.
            let prev_end = elements[idx - 1].value.span().end();
            edits.push(SpanEdit::delete(prev_end, span.end()));
            removed_comma_of.insert(idx - 1);
        } else {
            let mut del_end = end_after_comma;
            let limit = le.min(close);
            let rest = &text[del_end..limit];
            let ws_len = rest
                .bytes()
                .take_while(|b| *b == b' ' || *b == b'\t')
                .count();
            // Drop trailing horizontal whitespace only when followed by another token or comment.
            if ws_len > 0 && del_end + ws_len < limit {
                del_end += ws_len;
            }
            edits.push(SpanEdit::delete(span.start(), del_end));
        }
    }

    // 2. Partition insertions before surviving elements or at end.
    let mut before: std::collections::BTreeMap<usize, Vec<&str>> =
        std::collections::BTreeMap::new();
    let mut at_end: Vec<&str> = Vec::new();
    for (key, literal) in inserts {
        if let Some(&target_idx) = surviving
            .iter()
            .find(|&&i| item_keys[i].as_str() > key.as_str())
        {
            before.entry(target_idx).or_default().push(literal.as_str());
        } else {
            at_end.push(literal.as_str());
        }
    }

    for (target_idx, literals) in before {
        let tspan = elements[target_idx].value.span();
        let (tls, _) = line_bounds(text, tspan.start());
        if is_horizontal_ws(&text[tls..tspan.start()]) {
            let block: String = literals
                .iter()
                .map(|lit| format!("{item_indent}{lit},{eol}"))
                .collect();
            edits.push(SpanEdit::insert(tls, block));
        } else {
            let inline: String = literals.iter().map(|lit| format!("{lit}, ")).collect();
            edits.push(SpanEdit::insert(tspan.start(), inline));
        }
    }

    if !at_end.is_empty() {
        let block: String = at_end
            .iter()
            .map(|lit| format!("{item_indent}{lit},{eol}"))
            .collect();
        if let Some(&last_idx) = surviving.last() {
            let last = &elements[last_idx];
            let lspan = last.value.span();
            let last_end = last.comma_span.map_or(lspan.end(), |c| c.end());
            if last.comma_span.is_none() || removed_comma_of.contains(&last_idx) {
                edits.push(SpanEdit::insert(lspan.end(), ","));
            }
            let (_, lle) = line_bounds(text, last_end);
            if close < lle {
                edits.push(SpanEdit::insert(
                    close,
                    format!("{eol}{block}{base_indent}"),
                ));
            } else if lle == text.len() && !text.ends_with('\n') {
                edits.push(SpanEdit::insert(lle, format!("{eol}{block}")));
            } else {
                edits.push(SpanEdit::insert(lle, block));
            }
        } else {
            let (cls, _) = line_bounds(text, close);
            if is_horizontal_ws(&text[cls..close]) {
                edits.push(SpanEdit::insert(cls, block));
            } else {
                edits.push(SpanEdit::insert(
                    close,
                    format!("{eol}{block}{base_indent}"),
                ));
            }
        }
    }

    edits
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apply_edits_handles_bom_crlf_and_non_overlapping_splices() {
        let raw = "\u{feff}a = \"one\"\r\nb = \"two\"\r\n";
        let (has_bom, body) = strip_bom(raw);
        assert!(has_bom);
        assert_eq!(detect_eol(body), "\r\n");
        let parsed = ParsedToml::parse("test", body).unwrap();
        assert_eq!(parsed.entries.len(), 2);
        let edits = vec![
            SpanEdit::replace(4, 9, "\"ONE\""),
            SpanEdit::insert(body.len(), "c = \"three\"\r\n"),
        ];
        let out = restore_bom(has_bom, apply_edits(body, &edits).unwrap());
        assert_eq!(
            out,
            "\u{feff}a = \"ONE\"\r\nb = \"two\"\r\nc = \"three\"\r\n"
        );
    }

    #[test]
    fn apply_edits_rejects_overlaps() {
        let err = apply_edits(
            "abcdef",
            &[SpanEdit::replace(1, 4, "X"), SpanEdit::replace(3, 5, "Y")],
        )
        .unwrap_err();
        assert_eq!(err.code, ErrorCode::Internal);
    }

    #[test]
    fn parsed_toml_handles_tables_dotted_inline_and_quoted_keys() {
        let src = r#"# header
"top.key" = "val"
dotted.sub.key = 1
[section]
inline = { a = true, 'b' = ["x", "y"] } # tail
[[items]]
id = "i1"
"#;
        let parsed = ParsedToml::parse("test", src).unwrap();
        assert_eq!(parsed.comments.len(), 2);
        assert_eq!(parsed.tables.len(), 2);
        assert!(!parsed.tables[0].is_array_table);
        assert_eq!(parsed.tables[0].path, ["section"]);
        assert!(parsed.tables[1].is_array_table);
        assert_eq!(parsed.tables[1].path, ["items"]);

        assert_eq!(parsed.entries[0].key_path, ["top.key"]);
        assert!(!parsed.entries[0].is_dotted());
        assert_eq!(parsed.entries[1].key_path, ["dotted", "sub", "key"]);
        assert!(parsed.entries[1].is_dotted());
        assert_eq!(parsed.entries[2].full_path(), ["section", "inline"]);
        match &parsed.entries[2].value {
            ValueSpan::InlineTable { entries, .. } => {
                assert_eq!(entries.len(), 2);
                assert_eq!(entries[0].key_path, ["a"]);
                assert_eq!(entries[1].key_path, ["b"]);
                assert!(matches!(entries[1].value, ValueSpan::Array { .. }));
            }
            other => panic!("expected inline table, got {other:?}"),
        }
        assert_eq!(parsed.entries[3].full_path(), ["items", "id"]);
    }
}
