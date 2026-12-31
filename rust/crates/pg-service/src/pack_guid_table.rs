//! The GUID table that `RUNT` format 2 shares with `META`; layout in `docs/formats/pgpack-payload.md`.

use std::borrow::Cow;
use std::collections::HashMap;

use crate::pack_payload::PackPayloadError;

const TABLE_MAGIC: &[u8; 4] = b"PGGT";
const REFS_MAGIC: &[u8; 4] = b"PGGR";
const VERSION: u32 = 2;
const MARK: u8 = 0x01;
const REF_LEN: usize = 4;
const MAX_GUIDS: usize = 1 << 21;
const GUID_LEN: usize = 16;
const GUID_TEXT_LEN: usize = 36;
const DASHES: [usize; 4] = [8, 13, 18, 23];
const HEX: &[u8; 16] = b"0123456789abcdef";

/// The distinct GUIDs of a decoded `RUNT` section, 16 bytes each.
pub(crate) struct GuidTable<'a>(&'a [u8]);

/// Replaces every lowercase hyphenated GUID in both sections' JSON with a reference into one table.
pub fn intern_pack_guids(
    runtime_json: &[u8],
    meta_json: &[u8],
) -> Result<(Vec<u8>, Vec<u8>), PackPayloadError> {
    let mut index = HashMap::new();
    let mut table = Vec::new();
    let runtime_body =
        intern(runtime_json, &mut index, &mut table).map_err(PackPayloadError::EncodeRuntime)?;
    let meta_body =
        intern(meta_json, &mut index, &mut table).map_err(PackPayloadError::EncodeMetadata)?;

    let count = u32::try_from(index.len()).expect("bounded by MAX_GUIDS");
    let mut runtime = Vec::with_capacity(12 + table.len() + runtime_body.len());
    runtime.extend_from_slice(TABLE_MAGIC);
    runtime.extend_from_slice(&VERSION.to_le_bytes());
    runtime.extend_from_slice(&count.to_le_bytes());
    runtime.extend_from_slice(&table);
    runtime.extend_from_slice(&runtime_body);

    let mut meta = Vec::with_capacity(8 + meta_body.len());
    meta.extend_from_slice(REFS_MAGIC);
    meta.extend_from_slice(&VERSION.to_le_bytes());
    meta.extend_from_slice(&meta_body);
    Ok((runtime, meta))
}

fn intern(
    json: &[u8],
    index: &mut HashMap<[u8; GUID_LEN], usize>,
    table: &mut Vec<u8>,
) -> Result<Vec<u8>, String> {
    let mut out = Vec::with_capacity(json.len());
    let mut at = 0;
    while at < json.len() {
        if let Some(guid) = parse_guid(&json[at..]) {
            let next = index.len();
            let slot = *index.entry(guid).or_insert_with(|| {
                table.extend_from_slice(&guid);
                next
            });
            if slot >= MAX_GUIDS {
                return Err(format!("more than {MAX_GUIDS} distinct GUIDs"));
            }
            let digit = |shift: usize| ((slot >> shift) & 0x7f) as u8;
            out.extend_from_slice(&[MARK, digit(14), digit(7), digit(0)]);
            at += GUID_TEXT_LEN;
        } else if json[at] == MARK {
            return Err("JSON holds a raw 0x01 byte".to_string());
        } else {
            out.push(json[at]);
            at += 1;
        }
    }
    Ok(out)
}

/// The GUID that `text` starts with, if it is written in the one form that expanding reproduces.
fn parse_guid(text: &[u8]) -> Option<[u8; GUID_LEN]> {
    let text = text.get(..GUID_TEXT_LEN)?;
    let mut guid = [0u8; GUID_LEN];
    let mut nibbles = 0;
    for (i, &b) in text.iter().enumerate() {
        if DASHES.contains(&i) {
            if b != b'-' {
                return None;
            }
            continue;
        }
        let value = match b {
            b'0'..=b'9' => b - b'0',
            b'a'..=b'f' => b - b'a' + 10,
            _ => return None,
        };
        guid[nibbles / 2] |= value << (4 * (1 - nibbles % 2));
        nibbles += 1;
    }
    Some(guid)
}

fn push_guid(out: &mut Vec<u8>, guid: &[u8]) {
    let mut text = [b'-'; GUID_TEXT_LEN];
    let mut at = 0;
    for byte in guid {
        if DASHES.contains(&at) {
            at += 1;
        }
        text[at] = HEX[usize::from(byte >> 4)];
        text[at + 1] = HEX[usize::from(byte & 0x0f)];
        at += 2;
    }
    out.extend_from_slice(&text);
}

/// The envelope version after `magic`, and the bytes after it.
fn envelope<'a>(bytes: &'a [u8], magic: &[u8; 4]) -> Option<(Option<u32>, &'a [u8])> {
    let rest = bytes.strip_prefix(magic)?;
    Some(match rest.split_first_chunk::<4>() {
        Some((version, body)) => (Some(u32::from_le_bytes(*version)), body),
        None => (None, rest),
    })
}

/// The plain JSON of a `RUNT` section, and its table when the section is format 2.
pub(crate) fn expand_runtime(
    bytes: &[u8],
    max_bytes: u64,
) -> Result<(Cow<'_, [u8]>, Option<GuidTable<'_>>), PackPayloadError> {
    let Some((version, rest)) = envelope(bytes, TABLE_MAGIC) else {
        return Ok((Cow::Borrowed(bytes), None));
    };
    let truncated = || PackPayloadError::DecodeRuntime("truncated GUID table".to_string());
    match version {
        Some(VERSION) => {}
        Some(found) => return Err(PackPayloadError::UnsupportedRuntimeFormat { found }),
        None => return Err(truncated()),
    }
    let (count, rest) = rest.split_first_chunk::<4>().ok_or_else(truncated)?;
    let count = u32::from_le_bytes(*count);
    if usize::try_from(count).map_or(true, |count| count > MAX_GUIDS) {
        return Err(PackPayloadError::DecodeRuntime(format!(
            "GUID table holds {count} entries, more than {MAX_GUIDS}"
        )));
    }
    let len = usize::try_from(count)
        .ok()
        .and_then(|count| count.checked_mul(GUID_LEN))
        .filter(|&len| len <= rest.len())
        .ok_or_else(truncated)?;
    let (table, body) = rest.split_at(len);
    let table = GuidTable(table);
    let json = expand(body, &table, max_bytes).map_err(PackPayloadError::DecodeRuntime)?;
    Ok((Cow::Owned(json), Some(table)))
}

/// The plain JSON of a `META` section; a format 2 one needs the table of its pack's `RUNT`.
pub(crate) fn expand_metadata<'a>(
    bytes: &'a [u8],
    table: Option<&GuidTable<'_>>,
    max_bytes: u64,
) -> Result<Cow<'a, [u8]>, PackPayloadError> {
    let Some((version, body)) = envelope(bytes, REFS_MAGIC) else {
        return Ok(Cow::Borrowed(bytes));
    };
    match version {
        Some(VERSION) => {}
        Some(found) => return Err(PackPayloadError::UnsupportedMetadataVersion { found }),
        None => {
            return Err(PackPayloadError::DecodeMetadata(
                "truncated GUID reference header".to_string(),
            ))
        }
    }
    let table = table.ok_or_else(|| {
        PackPayloadError::DecodeMetadata("META refers to a GUID table RUNT lacks".to_string())
    })?;
    expand(body, table, max_bytes)
        .map(Cow::Owned)
        .map_err(PackPayloadError::DecodeMetadata)
}

fn expand(body: &[u8], table: &GuidTable<'_>, max_bytes: u64) -> Result<Vec<u8>, String> {
    let max = usize::try_from(max_bytes).unwrap_or(usize::MAX);
    let over = || format!("expanded payload exceeds {max_bytes} bytes");
    let mut refs = 0usize;
    let mut at = 0;
    while at < body.len() {
        if body[at] != MARK {
            at += 1;
        } else if at + REF_LEN <= body.len() {
            refs += 1;
            at += REF_LEN;
        } else {
            return Err("truncated GUID reference".to_string());
        }
    }
    let len = refs
        .checked_mul(GUID_TEXT_LEN - REF_LEN)
        .and_then(|grown| grown.checked_add(body.len()))
        .filter(|&len| len <= max)
        .ok_or_else(over)?;
    let mut out = Vec::with_capacity(len);
    let mut rest = body;
    while let Some(mark) = rest.iter().position(|&b| b == MARK) {
        out.extend_from_slice(&rest[..mark]);
        let Some((&[_, high, mid, low], after)) = rest[mark..].split_first_chunk::<REF_LEN>()
        else {
            return Err("truncated GUID reference".to_string());
        };
        if (high | mid | low) & 0x80 != 0 {
            return Err("malformed GUID reference".to_string());
        }
        let slot = usize::from(high) << 14 | usize::from(mid) << 7 | usize::from(low);
        let guid = table
            .0
            .get(slot * GUID_LEN..(slot + 1) * GUID_LEN)
            .ok_or_else(|| format!("GUID reference {slot} is outside the table"))?;
        push_guid(&mut out, guid);
        rest = after;
    }
    out.extend_from_slice(rest);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "0f1e2d3c-4b5a-6978-8796-a5b4c3d2e1f0";
    const B: &str = "ffffffff-0000-1111-2222-333344445555";

    fn expand_both(runtime: &[u8], meta: &[u8]) -> (Vec<u8>, Vec<u8>) {
        let (runtime_json, table) = expand_runtime(runtime, u64::MAX).unwrap();
        let meta_json = expand_metadata(meta, table.as_ref(), u64::MAX).unwrap();
        (runtime_json.into_owned(), meta_json.into_owned())
    }

    #[test]
    fn both_sections_share_one_table_and_round_trip_byte_for_byte() {
        let upper = A.to_uppercase();
        let runtime = format!(r#"{{"a":"{A}","key":"{A}#{B}","up":"{upper}","ş":"0f1e"}}"#);
        let meta = format!(r#"{{"{B}":"gloss","x":"a{A}b"}}"#);
        let (runtime2, meta2) = intern_pack_guids(runtime.as_bytes(), meta.as_bytes()).unwrap();

        assert_eq!(runtime2[8..12], 2u32.to_le_bytes(), "A and B, once each");
        assert!(!meta2.windows(B.len()).any(|w| w == B.as_bytes()));
        assert_eq!(
            expand_both(&runtime2, &meta2),
            (runtime.into_bytes(), meta.into_bytes())
        );
    }

    #[test]
    fn plain_json_passes_through() {
        let (runtime, meta) = (br#"{"a":1}"#, br#"{"b":2}"#);
        assert_eq!(
            expand_both(runtime, meta),
            (runtime.to_vec(), meta.to_vec())
        );
    }

    #[test]
    fn malformed_sections_are_refused() {
        let json = format!(r#""{A}""#);
        let (runtime, meta) = intern_pack_guids(json.as_bytes(), json.as_bytes()).unwrap();
        let (_, table) = expand_runtime(&runtime, u64::MAX).unwrap();
        let refused = |bytes: &[u8]| expand_runtime(bytes, u64::MAX).is_err();

        assert!(refused(&runtime[..6]), "no version");
        assert!(refused(&runtime[..20]), "table cut short");
        assert!(
            refused(&runtime[..runtime.len() - 3]),
            "reference cut short"
        );
        let mut outside = runtime.clone();
        let low = outside.len() - 2;
        outside[low] = 9;
        assert!(refused(&outside), "reference past the table");
        assert!(expand_runtime(&runtime, 37).is_err(), "over the byte limit");
        assert!(expand_runtime(&runtime, 38).is_ok());
        assert!(expand_metadata(&meta, None, u64::MAX).is_err());
        assert!(expand_metadata(&meta, table.as_ref(), 37).is_err());
        assert!(intern_pack_guids(b"\"\x01\"", b"{}").is_err());

        let mut future = runtime.clone();
        future[4] = 3;
        assert!(matches!(
            expand_runtime(&future, u64::MAX),
            Err(PackPayloadError::UnsupportedRuntimeFormat { found: 3 })
        ));
    }

    #[test]
    fn a_mark_byte_inside_an_index_is_not_counted_as_a_reference() {
        let guid = |n: usize| format!("00000000-0000-0000-0000-{n:012x}");
        for slot in [1, 16513] {
            let distinct: String = (0..=slot).map(guid).collect();
            let meta = format!(r#""{}""#, guid(slot));
            let (runtime2, meta2) =
                intern_pack_guids(distinct.as_bytes(), meta.as_bytes()).unwrap();
            let (_, table) = expand_runtime(&runtime2, u64::MAX).unwrap();

            let exact = meta.len() as u64;
            let expanded = expand_metadata(&meta2, table.as_ref(), exact).unwrap();
            assert_eq!(expanded, meta.as_bytes(), "slot {slot}");
            assert!(expand_metadata(&meta2, table.as_ref(), exact - 1).is_err());
        }
    }

    #[test]
    fn a_table_larger_than_a_reference_can_index_is_refused() {
        let count = MAX_GUIDS + 1;
        let mut runtime = TABLE_MAGIC.to_vec();
        runtime.extend_from_slice(&VERSION.to_le_bytes());
        runtime.extend_from_slice(&u32::try_from(count).unwrap().to_le_bytes());
        runtime.resize(runtime.len() + count * GUID_LEN, 0);
        let Err(PackPayloadError::DecodeRuntime(detail)) = expand_runtime(&runtime, u64::MAX)
        else {
            panic!("an oversized GUID table must be refused");
        };
        assert!(detail.contains("GUID table holds"), "{detail}");
    }
}
