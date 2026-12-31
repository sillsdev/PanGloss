//! The values a LexiconDocument is made of, and the sources of new ids and dates.
use crate::SignatureId;
#[cfg(not(target_arch = "wasm32"))]
use chrono::Utc;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StructuredError {
    pub code: String,
    pub message: String,
    pub details: serde_json::Value,
}
fn err(code: &str, message: &str) -> StructuredError {
    StructuredError {
        code: code.into(),
        message: message.into(),
        details: serde_json::Value::Null,
    }
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(transparent)]
pub struct EntryId(String);
impl EntryId {
    pub fn from_bytes(bytes: [u8; 16]) -> Self {
        Self(format!("pgl_{}", b64(&bytes)))
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
    pub fn parse(value: &str) -> Result<Self, StructuredError> {
        decode_id(value).map(|_| Self(value.into()))
    }
    pub fn to_dotnet_guid_bytes(&self) -> Result<[u8; 16], StructuredError> {
        let mut b = decode_id(&self.0)?;
        b[0..4].reverse();
        b[4..6].reverse();
        b[6..8].reverse();
        Ok(b)
    }
    pub fn to_dotnet_guid_string(&self) -> Result<String, StructuredError> {
        let b = decode_id(&self.0)?;
        Ok(format!("{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",b[0],b[1],b[2],b[3],b[4],b[5],b[6],b[7],b[8],b[9],b[10],b[11],b[12],b[13],b[14],b[15]))
    }
    pub fn from_dotnet_guid_string(s: &str) -> Result<Self, StructuredError> {
        let bytes = s.as_bytes();
        if bytes.len() != 36
            || [8, 13, 18, 23].iter().any(|&i| bytes[i] != b'-')
            || bytes
                .iter()
                .enumerate()
                .any(|(i, b)| ![8, 13, 18, 23].contains(&i) && !b.is_ascii_hexdigit())
        {
            return Err(err("invalid_guid", "expected D-format GUID"));
        }
        let compact = s.replace('-', "");
        let mut b = [0; 16];
        for i in 0..16 {
            b[i] = u8::from_str_radix(&compact[i * 2..i * 2 + 2], 16)
                .map_err(|_| err("invalid_guid", "GUID contains non-hex characters"))?;
        }
        Ok(Self::from_bytes(b))
    }
}
impl<'de> Deserialize<'de> for EntryId {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        Self::parse(&s).map_err(|e| serde::de::Error::custom(e.message))
    }
}
fn b64(bytes: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut o = String::new();
    let mut n = 0u32;
    let mut bits = 0;
    for &b in bytes {
        n = (n << 8) | b as u32;
        bits += 8;
        while bits >= 6 {
            bits -= 6;
            o.push(A[((n >> bits) & 63) as usize] as char);
        }
    }
    if bits > 0 {
        o.push(A[((n << (6 - bits)) & 63) as usize] as char)
    }
    o
}
fn decode_id(s: &str) -> Result<[u8; 16], StructuredError> {
    let x = s
        .strip_prefix("pgl_")
        .ok_or_else(|| err("invalid_entry_id", "missing pgl_ prefix"))?;
    if x.len() != 22 {
        return Err(err(
            "invalid_entry_id",
            "entry id must contain 22 base64url characters",
        ));
    }
    let mut out = [0u8; 16];
    let mut oi = 0;
    let mut n = 0u32;
    let mut bits = 0;
    for c in x.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'-' => 62,
            b'_' => 63,
            _ => return Err(err("invalid_entry_id", "invalid base64url")),
        };
        n = (n << 6) | v as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            if oi < 16 {
                out[oi] = ((n >> bits) & 255) as u8;
                oi += 1
            }
        }
    }
    if oi != 16 {
        Err(err("invalid_entry_id", "wrong decoded length"))
    } else if b64(&out) != x {
        Err(err("invalid_entry_id", "noncanonical base64url encoding"))
    } else {
        Ok(out)
    }
}

fn parse_ascii_digits(bytes: &[u8]) -> Option<u32> {
    let mut value = 0u32;
    for &b in bytes {
        if !b.is_ascii_digit() {
            return None;
        }
        value = value * 10 + u32::from(b - b'0');
    }
    Some(value)
}

fn is_valid_lexical_date(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() != 23 {
        return false;
    }
    if b[4] != b'-'
        || b[7] != b'-'
        || b[10] != b' '
        || b[13] != b':'
        || b[16] != b':'
        || b[19] != b'.'
    {
        return false;
    }
    let (Some(year), Some(month), Some(day), Some(hour), Some(minute), Some(second), Some(_millis)) = (
        parse_ascii_digits(&b[0..4]),
        parse_ascii_digits(&b[5..7]),
        parse_ascii_digits(&b[8..10]),
        parse_ascii_digits(&b[11..13]),
        parse_ascii_digits(&b[14..16]),
        parse_ascii_digits(&b[17..19]),
        parse_ascii_digits(&b[20..23]),
    ) else {
        return false;
    };
    let leap = year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400));
    let max_day = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return false,
    };
    (1..=max_day).contains(&day) && hour < 24 && minute < 60 && second < 60
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct LexicalDate(String);
impl LexicalDate {
    pub fn parse(s: &str) -> Result<Self, StructuredError> {
        if !is_valid_lexical_date(s) {
            return Err(err("invalid_date", "expected UTC yyyy-MM-dd HH:mm:ss.fff"));
        }
        Ok(Self(s.into()))
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
}
impl<'de> Deserialize<'de> for LexicalDate {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        Self::parse(&s).map_err(|e| serde::de::Error::custom(e.message))
    }
}
pub trait IdSource {
    fn next_128(&mut self) -> Result<[u8; 16], StructuredError>;
}
pub trait Clock {
    fn now(&mut self) -> LexicalDate;
}
impl<T: IdSource + ?Sized> IdSource for Box<T> {
    fn next_128(&mut self) -> Result<[u8; 16], StructuredError> {
        (**self).next_128()
    }
}
impl<T: Clock + ?Sized> Clock for Box<T> {
    fn now(&mut self) -> LexicalDate {
        (**self).now()
    }
}
pub struct OsIdSource;
impl IdSource for OsIdSource {
    fn next_128(&mut self) -> Result<[u8; 16], StructuredError> {
        let mut b = [0; 16];
        getrandom::fill(&mut b).map_err(|e| StructuredError {
            code: "entropy_failure".into(),
            message: e.to_string(),
            details: serde_json::Value::Null,
        })?;
        Ok(b)
    }
}
pub struct UtcClock;
impl Clock for UtcClock {
    fn now(&mut self) -> LexicalDate {
        #[cfg(not(target_arch = "wasm32"))]
        {
            LexicalDate(Utc::now().format("%Y-%m-%d %H:%M:%S%.3f").to_string())
        }
        #[cfg(target_arch = "wasm32")]
        {
            let date = js_sys::Date::new_0();
            LexicalDate(format!(
                "{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:03}",
                date.get_utc_full_year(),
                date.get_utc_month() + 1,
                date.get_utc_date(),
                date.get_utc_hours(),
                date.get_utc_minutes(),
                date.get_utc_seconds(),
                date.get_utc_milliseconds(),
            ))
        }
    }
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Revision(String);
impl Revision {
    /// The revision of a lexicon nobody has added to.
    pub fn initial() -> Self {
        Self::new(0)
    }
    pub(crate) fn new(number: u64) -> Self {
        Self(format!("rev_{number}"))
    }
    /// Monotonic numeric revision counter parsed from `rev_<n>`.
    pub fn number(&self) -> u64 {
        self.0
            .strip_prefix("rev_")
            .and_then(|value| value.parse().ok())
            .unwrap_or(0)
    }
}
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    deny_unknown_fields,
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum EntryAuthority {
    Supplied,
    SuppliedOverride {
        official_entry_id: String,
        note: Option<String>,
    },
}
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    deny_unknown_fields,
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ValidationState {
    Active,
    Inactive { diagnostics: Vec<String> },
    Superseded { official_entry_id: String },
}
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct SuppliedEntry {
    pub id: EntryId,
    pub stem: String,
    pub gloss: String,
    pub signatures: Vec<SignatureId>,
    pub date_created: LexicalDate,
    pub date_modified: LexicalDate,
    pub authority: EntryAuthority,
    pub state: ValidationState,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AddRequest {
    pub stem: String,
    pub gloss: String,
    pub signatures: Vec<SignatureId>,
    pub expected_revision: Option<Revision>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MutationResult<T> {
    pub value: T,
    pub revision: Revision,
    pub changed: bool,
}
