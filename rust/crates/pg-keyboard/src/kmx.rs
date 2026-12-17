//! A reader for the base, Shift and AltGr layers of a compiled Keyman keyboard (`.kmx`), written from the keymanapp/keyman
//! kmx file-format document (`COMP_KEYBOARD`, `COMP_GROUP`, `COMP_KEY`). No third-party code is adapted.
//!
//! The bytes are untrusted. The input is capped ([`MAX_KMX_BYTES`]), every offset and count is checked against the file
//! before it is followed, every loop is bounded by what the file can hold, and nothing is allocated from a length field.
//! A malformed file is a [`KmxError`] naming the problem; the reader does not panic.
//!
//! Only plain one-key rules count: a virtual-key rule with no context whose output is one grapheme. Deadkeys, context rules
//! and multi-key sequences are skipped and counted in the [`KmxReport`] (sequences are #1052 slice 5). A key with no rule
//! types its US character, as Keyman passes it through.

use std::collections::BTreeMap;
use std::fmt;

use crate::layouts::{Layer, Layout};
use crate::table::key_grapheme;

/// The largest compiled keyboard read, in bytes; `kmx` in a request is this much before base64.
pub const MAX_KMX_BYTES: usize = 512 * 1024;
const FILEID_COMPILED: u32 = 0x5354_584B;
/// Keyman 5.0, the first Unicode format; older files are not readable.
const MIN_FILE_VERSION: u32 = 0x0500;
const HEADER_BYTES: usize = 64;
const GROUP_BYTES: usize = 24;
const KEY_BYTES: usize = 20;
/// The longest rule output or context read, in UTF-16 units.
const MAX_STRING_UNITS: usize = 1024;
/// Rules read in all, a bound far above any real keyboard.
const MAX_RULES: usize = 100_000;
const ISVIRTUALKEY: u32 = 0x4000;
const CAPITAL_FLAGS: u32 = 0x0100;
const MODIFIERS: u32 = 0x00FF;
const RALT: u32 = 0x08;
const SHIFT: u32 = 0x10;
const LCTRL_LALT: u32 = 0x01 | 0x04;
const CTRL_ALT: u32 = 0x20 | 0x40;
const LCTRL_RALT: u32 = 0x01 | 0x08;

/// Why a file is not a readable compiled keyboard.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KmxError(pub String);

impl fmt::Display for KmxError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for KmxError {}

fn bad<T>(message: impl Into<String>) -> Result<T, KmxError> {
    Err(KmxError(message.into()))
}

/// What the reader recovered and what it left out.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct KmxReport {
    /// Positions (layer and ISO key) a rule of the file typed; keys that fall back to their US character are not counted.
    pub keys_recovered: usize,
    /// Positions a rule targeted but none of its rules typed plainly (a deadkey, a context, several letters): left out of the layout, with no US letter.
    pub keys_not_recovered: usize,
    /// The layers with at least one recovered key.
    pub layers_recovered: Vec<Layer>,
    /// The layers the reader reads (base, Shift, AltGr, AltGr+Shift) that no rule filled; Base and Shift still type their US characters.
    pub layers_not_recovered: Vec<Layer>,
    /// Rules that type a deadkey or another Keyman code (output holds U+FFFF).
    pub deadkey_rules: usize,
    /// Rules that need earlier keystrokes (a context), so are sequences.
    pub context_rules: usize,
    /// Rules left out for another reason: Caps Lock state, a modifier set the layers do not model, a key with no ISO position, a character-code (mnemonic) rule, an output of several graphemes.
    pub other_skipped_rules: usize,
}

/// A keyboard read from a `.kmx`.
#[derive(Debug, Clone)]
pub struct KmxKeyboard {
    /// The layout, ready for [`crate::build_cost_table`].
    pub layout: Layout,
    /// What was read.
    pub report: KmxReport,
}

/// US virtual key to (ISO position, base, Shift).
fn us_key(vk: u32) -> Option<(String, char, char)> {
    const ROWS: [(u32, &str, char, char); 22] = [
        (192, "E00", '`', '~'),
        (49, "E01", '1', '!'),
        (50, "E02", '2', '@'),
        (51, "E03", '3', '#'),
        (52, "E04", '4', '$'),
        (53, "E05", '5', '%'),
        (54, "E06", '6', '^'),
        (55, "E07", '7', '&'),
        (56, "E08", '8', '*'),
        (57, "E09", '9', '('),
        (48, "E10", '0', ')'),
        (189, "E11", '-', '_'),
        (187, "E12", '=', '+'),
        (219, "D11", '[', '{'),
        (221, "D12", ']', '}'),
        (220, "D13", '\\', '|'),
        (186, "C10", ';', ':'),
        (222, "C11", '\'', '"'),
        (226, "B00", '\\', '|'),
        (188, "B08", ',', '<'),
        (190, "B09", '.', '>'),
        (191, "B10", '/', '?'),
    ];
    if let Some((_, iso, b, s)) = ROWS.iter().find(|r| r.0 == vk) {
        return Some(((*iso).to_string(), *b, *s));
    }
    let letter = u8::try_from(vk).ok().filter(u8::is_ascii_uppercase)? as char;
    let (row, order) = [("D", "QWERTYUIOP"), ("C", "ASDFGHJKL"), ("B", "ZXCVBNM")]
        .into_iter()
        .find(|(_, letters)| letters.contains(letter))?;
    let n = order.find(letter)? + 1;
    Some((format!("{row}{n:02}"), letter.to_ascii_lowercase(), letter))
}

fn layer_of(modifiers: u32) -> Option<Layer> {
    let shift = modifiers & SHIFT != 0;
    match modifiers & !SHIFT {
        0 => Some(if shift { Layer::Shift } else { Layer::Base }),
        RALT | CTRL_ALT | LCTRL_LALT | LCTRL_RALT => Some(if shift {
            Layer::AltGrShift
        } else {
            Layer::AltGr
        }),
        _ => None,
    }
}

fn u32_at(data: &[u8], at: usize) -> Result<u32, KmxError> {
    match data.get(at..).and_then(|rest| rest.first_chunk::<4>()) {
        Some(b) => Ok(u32::from_le_bytes(*b)),
        None => bad(format!("the file ends inside a field at byte {at}")),
    }
}

/// A table of `count` records of `size` bytes at `offset`, which must lie inside the file.
fn table(data: &[u8], offset: u32, count: u32, size: usize, what: &str) -> Result<usize, KmxError> {
    let start = offset as usize;
    let bytes = (count as usize).saturating_mul(size);
    if count > 0 && (start < HEADER_BYTES || start.saturating_add(bytes) > data.len()) {
        return bad(format!(
            "{count} {what} at offset {offset} do not fit in the {}-byte file",
            data.len()
        ));
    }
    Ok(start)
}

/// The UTF-16 string at `offset` (zero means empty), up to its terminating NUL; `None` when it is not valid UTF-16.
fn string_at(data: &[u8], offset: u32, what: &str) -> Result<Option<String>, KmxError> {
    if offset == 0 {
        return Ok(Some(String::new()));
    }
    let mut at = offset as usize;
    let mut units = Vec::new();
    loop {
        let Some(b) = data.get(at..).and_then(|rest| rest.first_chunk::<2>()) else {
            return bad(format!(
                "a {what} string at offset {offset} has no end inside the file"
            ));
        };
        let unit = u16::from_le_bytes(*b);
        if unit == 0 {
            break;
        }
        if units.len() == MAX_STRING_UNITS {
            return bad(format!(
                "a {what} string at offset {offset} is longer than {MAX_STRING_UNITS} characters"
            ));
        }
        units.push(unit);
        at += 2;
    }
    Ok(String::from_utf16(&units).ok())
}

/// Reads the base, Shift and AltGr layers of a compiled keyboard; `id` and `version` name it in the table's `source`.
pub fn read_kmx(data: &[u8], id: &str, version: &str) -> Result<KmxKeyboard, KmxError> {
    if data.len() > MAX_KMX_BYTES {
        return bad(format!(
            "the keyboard is {} bytes; at most {MAX_KMX_BYTES} are read",
            data.len()
        ));
    }
    if data.len() < HEADER_BYTES {
        return bad(format!(
            "the file is {} bytes, shorter than the {HEADER_BYTES}-byte header",
            data.len()
        ));
    }
    if u32_at(data, 0)? != FILEID_COMPILED {
        return bad("not a compiled Keyman keyboard: the header does not start with KXTS");
    }
    let file_version = u32_at(data, 4)?;
    if file_version < MIN_FILE_VERSION {
        return bad(format!(
            "the keyboard was compiled for Keyman version {file_version:#x}; 0x500 (Keyman 5.0) or later is read"
        ));
    }
    let group_count = u32_at(data, 28)?;
    let group_start = table(data, u32_at(data, 36)?, group_count, GROUP_BYTES, "groups")?;

    let mut layers: BTreeMap<Layer, BTreeMap<String, String>> = BTreeMap::new();
    let mut report = KmxReport::default();
    let mut rules_seen = 0usize;
    let mut targeted: std::collections::BTreeSet<(Layer, String)> =
        std::collections::BTreeSet::new();
    for g in 0..group_count as usize {
        let group = group_start + g * GROUP_BYTES;
        let key_count = u32_at(data, group + 16)?;
        if u32_at(data, group + 20)? != 1 {
            continue;
        }
        let key_start = table(
            data,
            u32_at(data, group + 4)?,
            key_count,
            KEY_BYTES,
            "rules",
        )?;
        for k in 0..key_count as usize {
            rules_seen += 1;
            if rules_seen > MAX_RULES {
                return bad(format!("the keyboard has more than {MAX_RULES} rules"));
            }
            let rule = key_start + k * KEY_BYTES;
            let vk = u32::from(u16::from_le_bytes([data[rule], data[rule + 1]]));
            let flags = u32_at(data, rule + 8)?;
            let context = string_at(data, u32_at(data, rule + 16)?, "rule context")?;
            let output = string_at(data, u32_at(data, rule + 12)?, "rule output")?;
            if context.as_deref() != Some("") {
                report.context_rules += 1;
                continue;
            }
            let Some(output) = output else {
                report.other_skipped_rules += 1;
                continue;
            };
            // Only context-free, non-Caps-Lock rules suppress the US fallback key when typed alone.
            if flags & ISVIRTUALKEY != 0 && flags & CAPITAL_FLAGS == 0 {
                if let (Some((iso, _, _)), Some(layer)) = (us_key(vk), layer_of(flags & MODIFIERS))
                {
                    targeted.insert((layer, iso));
                }
            }
            if output.contains('\u{FFFF}') {
                report.deadkey_rules += 1;
                continue;
            }
            if flags & ISVIRTUALKEY == 0 || flags & CAPITAL_FLAGS != 0 {
                report.other_skipped_rules += 1;
                continue;
            }
            let (Some((iso, _, _)), Some(layer), Some(typed)) = (
                us_key(vk),
                layer_of(flags & MODIFIERS),
                key_grapheme(&output),
            ) else {
                report.other_skipped_rules += 1;
                continue;
            };
            if let std::collections::btree_map::Entry::Vacant(v) =
                layers.entry(layer).or_default().entry(iso)
            {
                v.insert(typed);
                report.keys_recovered += 1;
            }
        }
    }
    for layer in [Layer::Base, Layer::Shift, Layer::AltGr, Layer::AltGrShift] {
        if layers.get(&layer).is_some_and(|m| !m.is_empty()) {
            report.layers_recovered.push(layer);
        } else {
            report.layers_not_recovered.push(layer);
        }
    }
    report.keys_not_recovered = targeted
        .iter()
        .filter(|(layer, iso)| !layers.get(layer).is_some_and(|m| m.contains_key(iso)))
        .count();
    for vk in (0..=255u32).filter_map(|v| us_key(v).map(|_| v)) {
        let Some((iso, base, shift)) = us_key(vk) else {
            continue;
        };
        for (layer, typed) in [(Layer::Base, base), (Layer::Shift, shift)] {
            if !targeted.contains(&(layer, iso.clone())) {
                layers
                    .entry(layer)
                    .or_default()
                    .entry(iso.clone())
                    .or_insert_with(|| typed.to_string());
            }
        }
    }
    Ok(KmxKeyboard {
        layout: Layout {
            id: format!("keyman:{id}"),
            name: id.to_string(),
            version: version.to_string(),
            source: format!("keyman:{id}@{version}"),
            layers,
        },
        report,
    })
}

/// Decodes standard base64 (RFC 4648, padded, no whitespace) into at most [`MAX_KMX_BYTES`] bytes.
pub fn decode_base64(text: &str) -> Result<Vec<u8>, KmxError> {
    let bytes = text.as_bytes();
    if bytes.len() > MAX_KMX_BYTES.div_ceil(3) * 4 {
        return bad(format!(
            "the keyboard is larger than {MAX_KMX_BYTES} bytes once decoded"
        ));
    }
    if !bytes.len().is_multiple_of(4) {
        return bad("the base64 text is not padded to a multiple of 4 characters");
    }
    let value = |c: u8| -> Result<u32, KmxError> {
        match c {
            b'A'..=b'Z' => Ok(u32::from(c - b'A')),
            b'a'..=b'z' => Ok(u32::from(c - b'a') + 26),
            b'0'..=b'9' => Ok(u32::from(c - b'0') + 52),
            b'+' => Ok(62),
            b'/' => Ok(63),
            _ => bad(format!(
                "the base64 text holds {:?}, which is not a base64 character",
                c as char
            )),
        }
    };
    let mut out = Vec::with_capacity(bytes.len() / 4 * 3);
    let chunks = bytes.len() / 4;
    for (i, quad) in bytes.as_chunks::<4>().0.iter().enumerate() {
        let pad = if i + 1 == chunks {
            quad.iter().rev().take_while(|&&c| c == b'=').count()
        } else {
            0
        };
        if pad > 2 {
            return bad("the base64 text has too much padding");
        }
        let mut n = 0u32;
        for (j, &c) in quad.iter().enumerate() {
            n <<= 6;
            if j >= 4 - pad {
                continue;
            }
            n |= value(c)?;
        }
        let triple = n.to_be_bytes();
        out.extend_from_slice(&triple[1..4 - pad]);
    }
    if out.len() > MAX_KMX_BYTES {
        return bad(format!(
            "the keyboard is larger than {MAX_KMX_BYTES} bytes once decoded"
        ));
    }
    Ok(out)
}
