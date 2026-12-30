//! Formatting, morpheme boundary alignment, UTF-16 offset slicing, and `silfw://` encoding helpers for `.fw.md` export.

use sha2::{Digest, Sha256};
use unicode_normalization::UnicodeNormalization;

use crate::xml::Record;
use crate::StaleTarget;

pub(crate) struct MorphCell {
    pub(crate) leading_sep: Option<char>,
    pub(crate) trailing_sep: Option<char>,
    pub(crate) mb: String,
    pub(crate) lc: String,
    pub(crate) ge: String,
    pub(crate) ps: String,
    pub(crate) am: String,
    pub(crate) ms: String,
    pub(crate) sn: String,
}

impl MorphCell {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        leading_sep: Option<char>,
        trailing_sep: Option<char>,
        mb: String,
        lc: String,
        ge: String,
        ps: String,
        am: String,
        ms: String,
        sn: String,
    ) -> Self {
        Self {
            leading_sep,
            trailing_sep,
            mb,
            lc,
            ge,
            ps,
            am,
            ms,
            sn,
        }
    }

    pub(crate) fn unknown() -> Self {
        Self::new(
            None,
            None,
            "?".to_string(),
            "?".to_string(),
            "?".to_string(),
            "?".to_string(),
            "*".to_string(),
            "*".to_string(),
            "*".to_string(),
        )
    }
}

pub(crate) struct WordCell {
    pub(crate) tx: String,
    pub(crate) morphs: Vec<MorphCell>,
    pub(crate) wg: String,
    pub(crate) wc: String,
    pub(crate) ap: String,
    pub(crate) wa: String,
}

impl WordCell {
    pub(crate) fn punctuation(surface: String) -> Self {
        Self {
            tx: normalize_token(&surface),
            morphs: vec![MorphCell::new(
                None,
                None,
                "*".to_string(),
                "*".to_string(),
                "*".to_string(),
                "*".to_string(),
                "*".to_string(),
                "*".to_string(),
                "*".to_string(),
            )],
            wg: "*".to_string(),
            wc: "*".to_string(),
            ap: "*".to_string(),
            wa: "*".to_string(),
        }
    }

    pub(crate) fn unanalyzed(surface: String) -> Self {
        Self {
            tx: normalize_token(&surface),
            morphs: vec![MorphCell::unknown()],
            wg: "?".to_string(),
            wc: "?".to_string(),
            ap: "none".to_string(),
            wa: "*".to_string(),
        }
    }
}

/// Splits outer `-` / `=` boundary markers off a raw morph token, sanitizing internal separators so R-L2-4 never splits one morph into two.
pub(crate) fn split_morph_boundaries(raw: &str) -> (Option<char>, Option<char>, String) {
    let mut core = normalize_token(raw);
    let mut leading = None;
    let mut trailing = None;
    while let Some(ch) = core.chars().next().filter(|c| is_boundary(*c)) {
        if leading.is_none() {
            leading = Some(ch);
        }
        core = core[ch.len_utf8()..].to_string();
    }
    while let Some(ch) = core.chars().next_back().filter(|c| is_boundary(*c)) {
        if trailing.is_none() {
            trailing = Some(ch);
        }
        core.truncate(core.len() - ch.len_utf8());
    }
    let clean = sanitize_core(&core);
    let value = if clean.is_empty() {
        "?".to_string()
    } else {
        clean
    };
    (leading, trailing, value)
}

/// Sanitizes internal `-` / `=` characters so a single morpheme gloss or POS cannot split under R-L2-4.
pub(crate) fn sanitize_core(raw: &str) -> String {
    let normalized = normalize_token(raw);
    normalized
        .chars()
        .map(|c| if is_boundary(c) { '.' } else { c })
        .collect()
}

pub(crate) fn is_boundary(c: char) -> bool {
    c == '-' || c == '='
}

/// Ensures intra-word morphemes join and word-edge morphemes never bleed across adjacent words.
pub(crate) fn align_word_morphs(morphs: &mut [MorphCell]) {
    if morphs.is_empty() {
        return;
    }
    morphs[0].leading_sep = None;
    let last = morphs.len() - 1;
    morphs[last].trailing_sep = None;
    for i in 0..last {
        if morphs[i].trailing_sep.is_none() && morphs[i + 1].leading_sep.is_none() {
            morphs[i].trailing_sep = Some('-');
        }
    }
}

fn format_with_boundaries(core: &str, leading: Option<char>, trailing: Option<char>) -> String {
    let mut out = String::with_capacity(core.len() + 2);
    if let Some(ch) = leading {
        out.push(ch);
    }
    out.push_str(core);
    if let Some(ch) = trailing {
        out.push(ch);
    }
    out
}

/// Formats a lexical headword with matching outer boundary markers without duplicating existing ones or altering internal hyphens.
fn format_lemma_with_boundaries(
    raw: &str,
    leading: Option<char>,
    trailing: Option<char>,
) -> String {
    let mut out = normalize_token(raw);
    if let Some(ch) = leading {
        if !out.starts_with(is_boundary) {
            out.insert(0, ch);
        }
    }
    if let Some(ch) = trailing {
        if !out.ends_with(is_boundary) {
            out.push(ch);
        }
    }
    out
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn write_gloss_block(
    out: &mut String,
    seg_guid: &str,
    vern_ws: Option<&str>,
    anal_ws: Option<&str>,
    words: &[WordCell],
    ft: Option<&str>,
    lt: Option<&str>,
    nt: Option<&str>,
) {
    let tx: Vec<&str> = words.iter().map(|w| w.tx.as_str()).collect();
    let mb: Vec<String> = words
        .iter()
        .flat_map(|w| {
            w.morphs
                .iter()
                .map(|m| format_with_boundaries(&m.mb, m.leading_sep, m.trailing_sep))
        })
        .collect();
    let lc: Vec<String> = words
        .iter()
        .flat_map(|w| {
            w.morphs
                .iter()
                .map(|m| format_lemma_with_boundaries(&m.lc, m.leading_sep, m.trailing_sep))
        })
        .collect();
    let ge: Vec<String> = words
        .iter()
        .flat_map(|w| {
            w.morphs
                .iter()
                .map(|m| format_with_boundaries(&m.ge, m.leading_sep, m.trailing_sep))
        })
        .collect();
    let ps: Vec<String> = words
        .iter()
        .flat_map(|w| {
            w.morphs
                .iter()
                .map(|m| format_with_boundaries(&m.ps, m.leading_sep, m.trailing_sep))
        })
        .collect();
    let wg: Vec<&str> = words.iter().map(|w| w.wg.as_str()).collect();
    let wc: Vec<&str> = words.iter().map(|w| w.wc.as_str()).collect();
    let ap: Vec<&str> = words.iter().map(|w| w.ap.as_str()).collect();
    let wa: Vec<&str> = words.iter().map(|w| w.wa.as_str()).collect();
    let am: Vec<&str> = words
        .iter()
        .flat_map(|w| w.morphs.iter().map(|m| m.am.as_str()))
        .collect();
    let ms: Vec<&str> = words
        .iter()
        .flat_map(|w| w.morphs.iter().map(|m| m.ms.as_str()))
        .collect();
    let sn: Vec<&str> = words
        .iter()
        .flat_map(|w| w.morphs.iter().map(|m| m.sn.as_str()))
        .collect();

    // Row order follows Fieldworks-Linguistic-Markdown ADR 0004 (ID rows last).
    out.push_str(&format!("```{{.gloss #seg-{seg_guid}}}\n"));
    push_tier(out, "tx", vern_ws, &tx.join(" "));
    push_tier(out, "mb", vern_ws, &mb.join(" "));
    push_tier(out, "lc", vern_ws, &lc.join(" "));
    push_tier(out, "ge", anal_ws, &ge.join(" "));
    push_tier(out, "ps", anal_ws, &ps.join(" "));
    push_tier(out, "wg", anal_ws, &wg.join(" "));
    push_tier(out, "wc", anal_ws, &wc.join(" "));
    push_tier(out, "ap", None, &ap.join(" "));
    if let Some(ft) = ft {
        push_tier(out, "ft", anal_ws, ft);
    }
    if let Some(lt) = lt {
        push_tier(out, "lt", anal_ws, lt);
    }
    if let Some(nt) = nt {
        push_tier(out, "nt", anal_ws, nt);
    }
    push_tier(out, "wa", None, &wa.join(" "));
    push_tier(out, "am", None, &am.join(" "));
    push_tier(out, "ms", None, &ms.join(" "));
    push_tier(out, "sn", None, &sn.join(" "));
    out.push_str("```\n");
}

fn push_tier(out: &mut String, marker: &str, ws: Option<&str>, value: &str) {
    match ws.filter(|s| !s.is_empty()) {
        Some(tag) => out.push_str(&format!("\\{marker}-{tag}  {value}\n")),
        None => out.push_str(&format!("\\{marker}  {value}\n")),
    }
}

/// Slices `para_text` using FieldWorks UTF-16 code-unit `BeginOffset` and `EndOffset`.
pub(crate) fn segment_slice<'a>(para_text: &'a str, seg: &Record) -> &'a str {
    let (Some(begin), Some(end)) = (
        seg.node.val_int("BeginOffset"),
        seg.node.val_int("EndOffset"),
    ) else {
        return "";
    };
    if begin < 0 || end <= begin {
        return "";
    }
    let begin = begin as usize;
    let end = end as usize;
    let mut utf16_pos = 0usize;
    let mut start_byte = None;
    let mut end_byte = None;
    for (byte_idx, ch) in para_text.char_indices() {
        if utf16_pos == begin {
            start_byte = Some(byte_idx);
        }
        if utf16_pos == end {
            end_byte = Some(byte_idx);
            break;
        }
        utf16_pos += ch.len_utf16();
        // Clamp cleanly if an offset splits a surrogate pair.
        if utf16_pos > begin && start_byte.is_none() {
            start_byte = Some(byte_idx);
        }
        if utf16_pos > end && end_byte.is_none() {
            end_byte = Some(byte_idx + ch.len_utf8());
            break;
        }
    }
    let Some(s) = start_byte else {
        return "";
    };
    let e = end_byte.unwrap_or(para_text.len());
    if s >= e {
        ""
    } else {
        &para_text[s..e]
    }
}

pub(crate) fn is_unicode_punct(c: char) -> bool {
    matches!(
        c,
        '\u{2010}'..='\u{2027}'
            | '\u{2030}'..='\u{205E}'
            | '\u{00A1}'
            | '\u{00AB}'
            | '\u{00BB}'
            | '\u{00BF}'
            | '\u{3001}'..='\u{3003}'
            | '\u{3008}'..='\u{3011}'
    )
}

pub(crate) fn normalize_token(raw: &str) -> String {
    let nfc: String = raw.nfc().collect();
    let parts: Vec<&str> = nfc.split_whitespace().collect();
    if parts.is_empty() {
        String::new()
    } else {
        parts.join(".")
    }
}

pub(crate) fn normalize_prose(raw: &str) -> String {
    let nfc: String = raw.nfc().collect();
    nfc.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(crate) fn split_ws(raw: String) -> Vec<String> {
    raw.split_whitespace().map(str::to_string).collect()
}

pub(crate) fn yaml_quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

pub(crate) fn yaml_safe_bare(s: &str) -> String {
    if s.chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        s.to_string()
    } else {
        yaml_quote(s)
    }
}

/// Builds a `silfw://` deep link matching `fwmd`'s `this$` fallback and lowercase `%20` percent-encoding.
pub(crate) fn silfw_url(project: Option<&str>, tool: &str, guid: &str) -> String {
    let db = project.filter(|p| !p.is_empty()).unwrap_or("this$");
    let query = format!("database={db}&tool={tool}&guid={guid}&tag=");
    format!("silfw://localhost/link?{}", encode_query(&query))
}

fn encode_query(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for byte in raw.bytes() {
        match byte {
            b'A'..=b'Z'
            | b'a'..=b'z'
            | b'0'..=b'9'
            | b'-'
            | b'_'
            | b'.'
            | b'!'
            | b'*'
            | b'('
            | b')' => out.push(byte as char),
            b => out.push_str(&format!("%{b:02x}")),
        }
    }
    out
}

pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

pub(crate) fn sort_and_dedup(targets: &mut Vec<StaleTarget>) {
    targets.sort_by(|a, b| {
        (
            a.guid.as_str(),
            a.kind.as_str(),
            a.reason.as_str(),
            a.text_guid.as_deref(),
            a.context.as_deref(),
        )
            .cmp(&(
                b.guid.as_str(),
                b.kind.as_str(),
                b.reason.as_str(),
                b.text_guid.as_deref(),
                b.context.as_deref(),
            ))
    });
    targets.dedup();
}
