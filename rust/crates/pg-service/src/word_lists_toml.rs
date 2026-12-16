//! The TOML layer of a word-lists document: the four top-level keys of `docs/formats/word-lists.md`, read from `toml_parser` events. Nothing else of TOML is a document: a table, an inline table, a dotted key or a non-string value is refused where it stands.

use toml_parser::decoder::{Encoding, ScalarKind};
use toml_parser::parser::{Event, EventKind};
use toml_parser::{ParseError, Raw, Source, Span};

use crate::envelope::{ErrorBody, ErrorCode};

/// The keys of a document as written; each is `None` when absent.
#[derive(Default)]
pub(crate) struct RawKeys {
    pub format: Option<String>,
    pub language: Option<String>,
    pub accepted: Option<Vec<String>>,
    pub ignored: Option<Vec<String>>,
}

enum Value {
    NotText,
    Text(String),
    List(Vec<String>),
}

/// A refusal naming `line:column` of the offending text.
fn fail(text: &str, at: usize, message: impl std::fmt::Display) -> ErrorBody {
    let before = &text[..at.min(text.len())];
    let line = before.matches('\n').count() + 1;
    let column = before.rsplit('\n').next().map_or(0, |l| l.chars().count()) + 1;
    ErrorBody::new(
        ErrorCode::BadRequest,
        format!("word lists: {message} at line {line}, column {column}"),
    )
}

/// The string a scalar holds, or `None` for a number, boolean or date.
fn decode(text: &str, raw: Raw<'_>, span: Span) -> Result<Option<String>, ErrorBody> {
    let mut out = String::new();
    let mut errors: Vec<ParseError> = Vec::new();
    match raw.decode_scalar(&mut out, &mut errors) {
        ScalarKind::String => {}
        _ => return Ok(None),
    }
    match errors.first() {
        None => Ok(Some(out)),
        Some(e) => Err(fail(
            text,
            e.unexpected().map_or(span.start(), |s| s.start()),
            e.description(),
        )),
    }
}

fn decode_key(text: &str, raw: Raw<'_>, span: Span) -> Result<String, ErrorBody> {
    let mut out = String::new();
    let mut errors: Vec<ParseError> = Vec::new();
    raw.decode_key(&mut out, &mut errors);
    match errors.first() {
        None => Ok(out),
        Some(e) => Err(fail(
            text,
            e.unexpected().map_or(span.start(), |s| s.start()),
            e.description(),
        )),
    }
}

/// Reads the text into its keys. Syntax errors, tables, dotted keys, repeated keys, unknown keys and values of the wrong type are refused with the key and position named.
pub(crate) fn read(text: &str) -> Result<RawKeys, ErrorBody> {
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
        return Err(fail(text, at, e.description()));
    }
    let mut keys = RawKeys::default();
    let mut key: Option<(String, usize)> = None;
    let mut list: Option<Vec<String>> = None;
    let mut value: Option<Value> = None;
    let mut seen_sep = false;
    for event in events {
        let span = event.span();
        let raw = |span: Span, enc: Option<Encoding>| {
            Raw::new_unchecked(&text[span.start()..span.end()], enc, span)
        };
        match event.kind() {
            EventKind::Whitespace | EventKind::Comment | EventKind::Error => {}
            EventKind::Newline if list.is_some() => {}
            EventKind::Newline => {
                if let Some((name, at)) = key.take() {
                    let Some(v) = value.take() else {
                        return Err(fail(text, at, format!("key {name:?} has no value")));
                    };
                    store(text, &mut keys, name, at, v)?;
                    seen_sep = false;
                }
            }
            EventKind::SimpleKey => {
                if key.is_some() {
                    return Err(fail(text, span.start(), "a second key on one line"));
                }
                key = Some((
                    decode_key(text, raw(span, event.encoding()), span)?,
                    span.start(),
                ));
            }
            EventKind::KeyValSep => seen_sep = true,
            EventKind::Scalar => {
                let Some(s) = decode(text, raw(span, event.encoding()), span)? else {
                    if list.is_some() {
                        return Err(fail(
                            text,
                            span.start(),
                            "an array entry that is not a string",
                        ));
                    }
                    value = Some(Value::NotText);
                    continue;
                };
                match list.as_mut() {
                    Some(items) => items.push(s),
                    None if seen_sep => value = Some(Value::Text(s)),
                    None => return Err(fail(text, span.start(), "a value with no key")),
                }
            }
            EventKind::ArrayOpen => {
                if list.is_some() {
                    return Err(fail(text, span.start(), "a nested array"));
                }
                list = Some(Vec::new());
            }
            EventKind::ArrayClose => value = list.take().map(Value::List),
            EventKind::ValueSep => {}
            EventKind::KeySep => {
                return Err(fail(
                    text,
                    span.start(),
                    "a dotted key (keys are top-level)",
                ))
            }
            EventKind::StdTableOpen
            | EventKind::StdTableClose
            | EventKind::ArrayTableOpen
            | EventKind::ArrayTableClose => {
                return Err(fail(
                    text,
                    span.start(),
                    "a table (the document has only top-level keys)",
                ))
            }
            EventKind::InlineTableOpen | EventKind::InlineTableClose => {
                return Err(fail(
                    text,
                    span.start(),
                    "an inline table (values are strings or arrays of strings)",
                ))
            }
        }
    }
    if let Some((name, at)) = key.take() {
        let Some(v) = value.take() else {
            return Err(fail(text, at, format!("key {name:?} has no value")));
        };
        store(text, &mut keys, name, at, v)?;
    }
    Ok(keys)
}

fn store(
    text: &str,
    keys: &mut RawKeys,
    name: String,
    at: usize,
    value: Value,
) -> Result<(), ErrorBody> {
    let repeated = || fail(text, at, format!("key {name:?} is given twice"));
    let wrong = |want: &str| fail(text, at, format!("key {name:?} must be {want}"));
    match (name.as_str(), value) {
        ("format", Value::Text(s)) if keys.format.is_none() => keys.format = Some(s),
        ("language", Value::Text(s)) if keys.language.is_none() => keys.language = Some(s),
        ("accepted", Value::List(l)) if keys.accepted.is_none() => keys.accepted = Some(l),
        ("ignored", Value::List(l)) if keys.ignored.is_none() => keys.ignored = Some(l),
        ("format" | "language", Value::List(_) | Value::NotText) => return Err(wrong("a string")),
        ("accepted" | "ignored", Value::Text(_) | Value::NotText) => {
            return Err(wrong("an array of strings"))
        }
        ("format" | "language" | "accepted" | "ignored", _) => return Err(repeated()),
        _ => {
            return Err(fail(
                text,
                at,
                format!("unknown key {name:?}; the keys are \"format\", \"language\", \"accepted\", \"ignored\""),
            ))
        }
    }
    Ok(())
}
