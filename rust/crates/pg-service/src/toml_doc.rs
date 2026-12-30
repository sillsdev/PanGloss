//! The TOML layer of a host document (word lists, suggest weights): top-level keys and one level of `[table]`s, with string, number, boolean and array-of-string values, read from `toml_parser` events. Dotted keys, inline tables, nested arrays, arrays of tables and dates are refused where they stand, with `line:column`. The caller names the keys it wants; whatever it leaves is refused as unknown.

use std::collections::BTreeMap;

use toml_parser::decoder::{Encoding, IntegerRadix, ScalarKind};
use toml_parser::parser::{Event, EventKind};
use toml_parser::{ParseError, Raw, Source, Span};

use crate::envelope::{ErrorBody, ErrorCode};

pub(crate) enum Value {
    Text(String),
    Number(f64),
    Flag,
    List(Vec<String>),
}

/// Every `table.key` (or `key`) of the file, with the offset it was written at.
pub(crate) struct Doc {
    what: &'static str,
    text: String,
    tables: Vec<(String, usize)>,
    entries: BTreeMap<String, (Value, usize)>,
}

/// What the scalar under the cursor is.
enum Scalar {
    Value(Value),
    Other,
}

impl Doc {
    /// A refusal naming `line:column` of the offending text, in this document's words.
    pub(crate) fn fail(&self, at: usize, message: impl std::fmt::Display) -> ErrorBody {
        fail(self.what, &self.text, at, message)
    }

    fn refuse(&self, message: impl std::fmt::Display) -> ErrorBody {
        ErrorBody::new(ErrorCode::BadRequest, format!("{}: {message}", self.what))
    }
}

#[inline(never)]
pub(crate) fn fail_str(what: &str, text: &str, at: usize, message: &str) -> ErrorBody {
    let mut end = at.min(text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let before = &text[..end];
    let line = before.matches('\n').count() + 1;
    let column = before.rsplit('\n').next().map_or(0, |l| l.chars().count()) + 1;
    ErrorBody::new(
        ErrorCode::BadRequest,
        format!("{what}: {message} at line {line}, column {column}"),
    )
    .with_field("line", line)
    .with_field("column", column)
}

pub(crate) fn fail(
    what: &str,
    text: &str,
    at: usize,
    message: impl std::fmt::Display,
) -> ErrorBody {
    fail_str(what, text, at, &message.to_string())
}

fn scalar(what: &str, text: &str, raw: Raw<'_>, span: Span) -> Result<Scalar, ErrorBody> {
    let mut out = String::new();
    let mut errors: Vec<ParseError> = Vec::new();
    let kind = raw.decode_scalar(&mut out, &mut errors);
    if let Some(e) = errors.first() {
        let at = e.unexpected().map_or(span.start(), |s| s.start());
        return Err(fail(what, text, at, e.description()));
    }
    Ok(match kind {
        ScalarKind::String => Scalar::Value(Value::Text(out)),
        ScalarKind::Boolean(_) => Scalar::Value(Value::Flag),
        // serde_json's number parser: already in the wasm build, unlike core's.
        ScalarKind::Float | ScalarKind::Integer(IntegerRadix::Dec) => {
            match serde_json::from_str::<f64>(out.strip_prefix('+').unwrap_or(&out)) {
                Ok(n) => Scalar::Value(Value::Number(n)),
                Err(_) => {
                    return Err(fail(
                        what,
                        text,
                        span.start(),
                        "a number that is not decimal",
                    ))
                }
            }
        }
        _ => Scalar::Other,
    })
}

pub(crate) fn key_text(
    what: &str,
    text: &str,
    raw: Raw<'_>,
    span: Span,
) -> Result<String, ErrorBody> {
    let mut out = String::new();
    let mut errors: Vec<ParseError> = Vec::new();
    raw.decode_key(&mut out, &mut errors);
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

pub(crate) fn lex_and_parse(what: &str, text: &str) -> Result<Vec<Event>, ErrorBody> {
    let source = Source::new(text);
    let tokens = source.lex().into_vec();
    let mut events: Vec<Event> = Vec::new();
    let mut errors: Vec<ParseError> = Vec::new();
    toml_parser::parser::parse_document(&tokens, &mut |e: Event| events.push(e), &mut errors);
    if let Some(e) = errors.first() {
        let at = e
            .unexpected()
            .or(e.context())
            .map_or(text.len(), |s| s.start());
        return Err(fail_str(what, text, at, e.description()));
    }
    Ok(events)
}

impl Doc {
    pub(crate) fn read(what: &'static str, text: &str) -> Result<Self, ErrorBody> {
        let events = lex_and_parse(what, text)?;
        let mut doc = Doc {
            what,
            text: text.to_string(),
            tables: Vec::new(),
            entries: BTreeMap::new(),
        };
        let mut table = String::new();
        let mut in_header = false;
        let mut key: Option<(String, usize)> = None;
        let mut list: Option<Vec<String>> = None;
        let mut value: Option<Value> = None;
        let mut seen_sep = false;
        for event in events {
            let span = event.span();
            let raw = |enc: Option<Encoding>| {
                Raw::new_unchecked(&text[span.start()..span.end()], enc, span)
            };
            let here = |message: &str| fail(what, text, span.start(), message);
            match event.kind() {
                EventKind::Whitespace | EventKind::Comment | EventKind::Error => {}
                EventKind::Newline if list.is_some() => {}
                EventKind::Newline => {
                    doc.finish_line(&table, &mut key, &mut value)?;
                    seen_sep = false;
                }
                EventKind::StdTableOpen => in_header = true,
                EventKind::StdTableClose => in_header = false,
                EventKind::SimpleKey if in_header => {
                    table = key_text(what, text, raw(event.encoding()), span)?;
                    if doc.tables.iter().any(|(t, _)| *t == table) {
                        return Err(here(&format!("table [{table}] is given twice")));
                    }
                    doc.tables.push((table.clone(), span.start()));
                }
                EventKind::SimpleKey => {
                    if key.is_some() {
                        return Err(here("a second key on one line"));
                    }
                    key = Some((
                        key_text(what, text, raw(event.encoding()), span)?,
                        span.start(),
                    ));
                }
                EventKind::KeyValSep => seen_sep = true,
                EventKind::ValueSep => {}
                EventKind::Scalar => {
                    if key.is_none() || !seen_sep {
                        return Err(here("a value with no key"));
                    }
                    match (
                        scalar(what, text, raw(event.encoding()), span)?,
                        list.as_mut(),
                    ) {
                        (Scalar::Value(Value::Text(s)), Some(items)) => items.push(s),
                        (_, Some(_)) => return Err(here("an array entry that is not a string")),
                        (Scalar::Value(v), None) => value = Some(v),
                        (Scalar::Other, None) => {
                            let name = key.as_ref().map_or("", |(k, _)| k.as_str());
                            return Err(here(&format!(
                                "the value of {name:?} is not a string, number or boolean"
                            )));
                        }
                    }
                }
                EventKind::ArrayOpen => {
                    if list.is_some() {
                        return Err(here("a nested array"));
                    }
                    list = Some(Vec::new());
                }
                EventKind::ArrayClose => value = list.take().map(Value::List),
                EventKind::KeySep => return Err(here("a dotted key; use a [table]")),
                EventKind::ArrayTableOpen | EventKind::ArrayTableClose => {
                    return Err(here("an array of tables"))
                }
                EventKind::InlineTableOpen | EventKind::InlineTableClose => {
                    return Err(here("an inline table"))
                }
            }
        }
        doc.finish_line(&table, &mut key, &mut value)?;
        Ok(doc)
    }

    fn finish_line(
        &mut self,
        table: &str,
        key: &mut Option<(String, usize)>,
        value: &mut Option<Value>,
    ) -> Result<(), ErrorBody> {
        let Some((name, at)) = key.take() else {
            return Ok(());
        };
        let path = if table.is_empty() {
            name.clone()
        } else {
            format!("{table}.{name}")
        };
        let Some(v) = value.take() else {
            return Err(self.fail(at, format!("key {path:?} has no value")));
        };
        if self.entries.insert(path.clone(), (v, at)).is_some() {
            return Err(self.fail(at, format!("key {path:?} is given twice")));
        }
        Ok(())
    }

    /// Refuses a table the file does not hold.
    pub(crate) fn need_table(&self, name: &str) -> Result<(), ErrorBody> {
        if self.tables.iter().any(|(t, _)| t == name) {
            Ok(())
        } else {
            Err(self.refuse(format!("missing table [{name}]")))
        }
    }

    /// A table not among `known` is refused, naming it.
    pub(crate) fn only_tables(&self, known: &[&str]) -> Result<(), ErrorBody> {
        match self
            .tables
            .iter()
            .find(|(t, _)| !known.contains(&t.as_str()))
        {
            Some((t, at)) => Err(self.fail(*at, format!("unknown table [{t}]"))),
            None => Ok(()),
        }
    }

    fn take(&mut self, path: &str) -> Result<(Value, usize), ErrorBody> {
        self.entries
            .remove(path)
            .ok_or_else(|| self.refuse(format!("missing key \"{path}\"")))
    }

    fn wrong(&self, path: &str, at: usize, want: &str) -> ErrorBody {
        self.fail(at, format!("\"{path}\" must be {want}"))
    }

    pub(crate) fn has(&self, path: &str) -> bool {
        self.entries.contains_key(path)
    }

    pub(crate) fn text(&mut self, path: &str) -> Result<String, ErrorBody> {
        match self.take(path)? {
            (Value::Text(s), _) => Ok(s),
            (_, at) => Err(self.wrong(path, at, "a string")),
        }
    }

    pub(crate) fn list(&mut self, path: &str) -> Result<Vec<String>, ErrorBody> {
        match self.take(path)? {
            (Value::List(l), _) => Ok(l),
            (_, at) => Err(self.wrong(path, at, "an array of strings")),
        }
    }

    /// The number and where it was written, for a range refusal that names the position.
    pub(crate) fn number(&mut self, path: &str) -> Result<(f64, usize), ErrorBody> {
        match self.take(path)? {
            (Value::Number(n), at) => Ok((n, at)),
            (_, at) => Err(self.wrong(path, at, "a number")),
        }
    }

    /// Removes every string entry inside `[table]`, returning `(key, value, offset)` tuples.
    pub(crate) fn table_strings(
        &mut self,
        table: &str,
    ) -> Result<Vec<(String, String, usize)>, ErrorBody> {
        let prefix = format!("{table}.");
        let keys: Vec<String> = self
            .entries
            .keys()
            .filter(|k| k.starts_with(&prefix))
            .cloned()
            .collect();
        let mut out = Vec::with_capacity(keys.len());
        for path in keys {
            match self.entries.remove(&path) {
                Some((Value::Text(s), at)) => {
                    out.push((path[prefix.len()..].to_string(), s, at));
                }
                Some((_, at)) => return Err(self.wrong(&path, at, "a string")),
                None => {}
            }
        }
        Ok(out)
    }

    /// Refuses a key nothing took, naming the first.
    pub(crate) fn finish(self) -> Result<(), ErrorBody> {
        match self.entries.iter().next() {
            Some((path, (_, at))) => Err(self.fail(*at, format!("unknown key {path:?}"))),
            None => Ok(()),
        }
    }
}
