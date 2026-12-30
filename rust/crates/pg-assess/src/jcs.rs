//! RFC 8785 JSON Canonicalization Scheme.
//!
//! Every digest in this crate hashes JCS bytes, so two artifacts that differ only in key order or
//! whitespace hash alike.
//!
//! ## No floating point
//!
//! RFC 8785 §3.2.2.3 defines number serialization by ECMAScript `Number::toString`, whose exponent
//! and rounding rules are genuinely fiddly to reproduce. Rather than ship a subtly wrong
//! implementation under a digest that is supposed to be authoritative, canonical
//! artifacts contain **no floating-point values at all** — durations are integer microseconds, and
//! every other quantity is a count. `canonicalize` returns `JcsError::FloatNotPermitted` rather
//! than guessing. If a future artifact genuinely needs a real number, that decision comes with the
//! obligation to implement ECMAScript number formatting and prove it against the RFC's test
//! vectors.

use std::fmt;

use serde::de::{self, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer};
use serde_json::{Map, Number, Value};

#[derive(Debug, PartialEq, Eq)]
pub enum JcsError {
    /// A float or non-integer number reached canonicalization. See the module doc.
    FloatNotPermitted(String),
}

impl fmt::Display for JcsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            JcsError::FloatNotPermitted(at) => write!(
                f,
                "canonical artifacts contain no floating-point values (found {at}); \
                 durations are integer microseconds"
            ),
        }
    }
}

/// Parse JSON while rejecting duplicate object keys before a `Value` can discard them.
pub fn parse_strict_json(document: &str) -> Result<Value, serde_json::Error> {
    let mut deserializer = serde_json::Deserializer::from_str(document);
    let value = StrictValue::deserialize(&mut deserializer)?.0;
    deserializer.end()?;
    Ok(value)
}

struct StrictValue(Value);

impl<'de> Deserialize<'de> for StrictValue {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct StrictValueVisitor;

        impl<'de> Visitor<'de> for StrictValueVisitor {
            type Value = StrictValue;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a JSON value with unique object keys")
            }

            fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(StrictValue(Value::Null))
            }

            fn visit_none<E: de::Error>(self) -> Result<Self::Value, E> {
                self.visit_unit()
            }

            fn visit_bool<E: de::Error>(self, value: bool) -> Result<Self::Value, E> {
                Ok(StrictValue(Value::Bool(value)))
            }

            fn visit_i64<E: de::Error>(self, value: i64) -> Result<Self::Value, E> {
                Ok(StrictValue(Value::Number(Number::from(value))))
            }

            fn visit_u64<E: de::Error>(self, value: u64) -> Result<Self::Value, E> {
                Ok(StrictValue(Value::Number(Number::from(value))))
            }

            fn visit_f64<E: de::Error>(self, value: f64) -> Result<Self::Value, E> {
                Number::from_f64(value)
                    .map(Value::Number)
                    .map(StrictValue)
                    .ok_or_else(|| E::custom("non-finite JSON number"))
            }

            fn visit_str<E: de::Error>(self, value: &str) -> Result<Self::Value, E> {
                Ok(StrictValue(Value::String(value.to_owned())))
            }

            fn visit_string<E: de::Error>(self, value: String) -> Result<Self::Value, E> {
                Ok(StrictValue(Value::String(value)))
            }

            fn visit_seq<A: SeqAccess<'de>>(
                self,
                mut sequence: A,
            ) -> Result<Self::Value, A::Error> {
                let mut values = Vec::new();
                while let Some(value) = sequence.next_element::<StrictValue>()? {
                    values.push(value.0);
                }
                Ok(StrictValue(Value::Array(values)))
            }

            fn visit_map<A: MapAccess<'de>>(self, mut object: A) -> Result<Self::Value, A::Error> {
                let mut values = Map::new();
                while let Some(key) = object.next_key::<String>()? {
                    if values.contains_key(&key) {
                        return Err(de::Error::custom(format!(
                            "duplicate JSON object key {key:?}"
                        )));
                    }
                    let value = object.next_value::<StrictValue>()?;
                    values.insert(key, value.0);
                }
                Ok(StrictValue(Value::Object(values)))
            }
        }

        deserializer.deserialize_any(StrictValueVisitor)
    }
}

/// Canonicalize `value` to RFC 8785 bytes.
pub fn canonicalize(value: &Value) -> Result<String, JcsError> {
    let mut out = String::new();
    write_value(value, &mut out)?;
    Ok(out)
}

/// Write `s` as a JSON string literal using RFC 8785 escaping rules.
pub fn write_canonical_string(s: &str, out: &mut String) {
    write_string(s, out);
}

/// Write `value` as canonical decimal digits using RFC 8785 integer formatting.
pub fn write_canonical_u64(value: u64, out: &mut String) {
    write_u64(value, out);
}

pub(crate) trait CanonicalSink {
    fn push_str(&mut self, text: &str);

    fn push(&mut self, ch: char) {
        self.push_str(ch.encode_utf8(&mut [0; 4]));
    }
}

impl CanonicalSink for String {
    fn push_str(&mut self, text: &str) {
        String::push_str(self, text);
    }

    fn push(&mut self, ch: char) {
        String::push(self, ch);
    }
}

pub(crate) fn write_value(value: &Value, out: &mut impl CanonicalSink) -> Result<(), JcsError> {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(true) => out.push_str("true"),
        Value::Bool(false) => out.push_str("false"),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                write_i64(i, out);
            } else if let Some(u) = n.as_u64() {
                write_u64(u, out);
            } else {
                return Err(JcsError::FloatNotPermitted(n.to_string()));
            }
        }
        Value::String(s) => write_string(s, out),
        Value::Array(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_value(item, out)?;
            }
            out.push(']');
        }
        Value::Object(map) => write_object(map, out)?,
    }
    Ok(())
}

fn write_object(map: &Map<String, Value>, out: &mut impl CanonicalSink) -> Result<(), JcsError> {
    out.push('{');
    if keys_already_utf16_sorted(map) {
        for (i, (key, value)) in map.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            write_string(key, out);
            out.push(':');
            write_value(value, out)?;
        }
    } else {
        // RFC 8785 §3.2.3 sorts keys by UTF-16 code units, not Rust's byte-wise UTF-8 order.
        let mut keys: Vec<&String> = map.keys().collect();
        keys.sort_by(|a, b| utf16_cmp(a, b));
        for (i, key) in keys.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            write_string(key, out);
            out.push(':');
            write_value(&map[*key], out)?;
        }
    }
    out.push('}');
    Ok(())
}

fn keys_already_utf16_sorted(map: &Map<String, Value>) -> bool {
    let mut prev: Option<&str> = None;
    for key in map.keys() {
        if let Some(prev_key) = prev {
            if utf16_cmp(prev_key, key).is_gt() {
                return false;
            }
        }
        prev = Some(key.as_str());
    }
    true
}

fn utf16_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    if a.is_ascii() && b.is_ascii() {
        return a.cmp(b);
    }
    a.encode_utf16().cmp(b.encode_utf16())
}

fn write_u64(mut value: u64, out: &mut impl CanonicalSink) {
    let mut buf = [0u8; 20];
    let mut index = buf.len();
    loop {
        index -= 1;
        buf[index] = b'0' + (value % 10) as u8;
        value /= 10;
        if value == 0 {
            break;
        }
    }
    out.push_str(std::str::from_utf8(&buf[index..]).expect("ASCII digits are UTF-8"));
}

fn write_i64(value: i64, out: &mut impl CanonicalSink) {
    if value < 0 {
        out.push('-');
        write_u64(value.unsigned_abs(), out);
    } else {
        write_u64(value as u64, out);
    }
}

pub(crate) fn write_string(s: &str, out: &mut impl CanonicalSink) {
    out.push('"');
    write_string_contents(s, out);
    out.push('"');
}

fn write_string_contents(s: &str, out: &mut impl CanonicalSink) {
    let mut start = 0;
    for (i, b) in s.bytes().enumerate() {
        let escape = match b {
            b'"' => "\\\"",
            b'\\' => "\\\\",
            0x08 => "\\b",
            0x0c => "\\f",
            b'\n' => "\\n",
            b'\r' => "\\r",
            b'\t' => "\\t",
            0..0x20 => {
                const HEX: &[u8; 16] = b"0123456789abcdef";
                let escaped = [
                    b'\\',
                    b'u',
                    b'0',
                    b'0',
                    HEX[(b >> 4) as usize],
                    HEX[(b & 0x0f) as usize],
                ];
                out.push_str(&s[start..i]);
                out.push_str(std::str::from_utf8(&escaped).expect("ASCII escape is UTF-8"));
                start = i + 1;
                continue;
            }
            _ => continue,
        };
        out.push_str(&s[start..i]);
        out.push_str(escape);
        start = i + 1;
    }
    out.push_str(&s[start..]);
}

pub(crate) struct StringContents<'a, W>(pub(crate) &'a mut W);

impl<W: CanonicalSink> CanonicalSink for StringContents<'_, W> {
    fn push_str(&mut self, text: &str) {
        write_string_contents(text, self.0);
    }
}

#[cfg(test)]
mod tests;
