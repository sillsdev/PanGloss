//! A writing system's direction, default font and exemplar character sets from its `<tag>.ldml`, as LibPalaso's `LdmlDataMapper` and `WritingSystemDefinition` give them to FieldWorks.

use pg_snapshot::{Direction, WritingSystem};
use quick_xml::{events::BytesStart, events::Event, Reader};

const FONT_PARENT: [&str; 3] = ["ldml", "special", "external-resources"];
const ORDER_PATH: [&str; 4] = ["ldml", "layout", "orientation", "characterOrder"];
const EXEMPLAR_PATH: [&str; 3] = ["ldml", "characters", "exemplarCharacters"];
/// Caps per-range and total expanded exemplar entries so malformed LDML cannot OOM or bloat `ready`.
const MAX_EXEMPLAR_RANGE: u32 = 2_048;
const MAX_EXEMPLAR_ITEMS: usize = 4_096;

#[derive(Clone, Copy)]
enum ExemplarKind {
    Main,
    Auxiliary,
    Punctuation,
}

/// A malformed document yields what was read before the error; direction is `ltr` unless `characterOrder` says `right-to-left` (LdmlDataMapper.cs:398, 731).
pub(crate) fn from_ldml(tag: &str, ldml: &str) -> WritingSystem {
    let mut direction = Direction::Ltr;
    let mut first_font: Option<String> = None;
    let mut default_font: Option<String> = None;
    let mut exemplar: Option<Vec<String>> = None;
    let mut auxiliary: Option<Vec<String>> = None;
    let mut punctuation: Option<Vec<String>> = None;
    let mut exemplar_kind: Option<ExemplarKind> = None;
    let mut reader = Reader::from_str(ldml);
    let mut path: Vec<String> = Vec::new();
    let mut alt_depth: Option<usize> = None;
    let mut text = String::new();
    while let Ok(event) = reader.read_event() {
        match event {
            Event::Start(e) => {
                let name = local(&e);
                if alt_depth.is_none() && skips_alt(&path, &name) && has_alt(&e) {
                    alt_depth = Some(path.len());
                }
                if alt_depth.is_none() && name == "font" && path_is(&path, &FONT_PARENT) {
                    read_font(&e, &mut first_font, &mut default_font);
                }
                if alt_depth.is_none()
                    && name == "exemplarCharacters"
                    && path_is(&path, &["ldml", "characters"])
                {
                    exemplar_kind = read_exemplar_kind(&e);
                }
                text.clear();
                path.push(name);
            }
            Event::Empty(e) => {
                let name = local(&e);
                let alt = skips_alt(&path, &name) && has_alt(&e);
                if alt_depth.is_none() && !alt && name == "font" && path_is(&path, &FONT_PARENT) {
                    read_font(&e, &mut first_font, &mut default_font);
                }
            }
            Event::Text(t) => {
                if let Ok(t) = t.unescape() {
                    text.push_str(&t);
                }
            }
            Event::End(_) => {
                if alt_depth.is_none() && path_is(&path, &ORDER_PATH) {
                    direction = if text.trim() == "right-to-left" {
                        Direction::Rtl
                    } else {
                        Direction::Ltr
                    };
                } else if alt_depth.is_none() && path_is(&path, &EXEMPLAR_PATH) {
                    if let Some(kind) = exemplar_kind.take() {
                        let chars = expand_exemplar(&text);
                        match kind {
                            ExemplarKind::Main => {
                                exemplar.get_or_insert(chars);
                            }
                            ExemplarKind::Auxiliary => {
                                auxiliary.get_or_insert(chars);
                            }
                            ExemplarKind::Punctuation => {
                                punctuation.get_or_insert(chars);
                            }
                        }
                    }
                }
                path.pop();
                if alt_depth == Some(path.len()) {
                    alt_depth = None;
                }
                text.clear();
            }
            Event::Eof => break,
            _ => {}
        }
    }
    WritingSystem {
        tag: tag.to_string(),
        direction: Some(direction),
        default_font: default_font.or(first_font),
        exemplar,
        auxiliary,
        punctuation,
    }
}

fn read_exemplar_kind(e: &BytesStart<'_>) -> Option<ExemplarKind> {
    let mut kind = Some(ExemplarKind::Main);
    for attr in e.attributes().flatten() {
        if attr.key.local_name().as_ref() == b"type" {
            let Ok(value) = attr.unescape_value() else {
                return None;
            };
            kind = match value.trim() {
                "main" => Some(ExemplarKind::Main),
                "auxiliary" => Some(ExemplarKind::Auxiliary),
                "punctuation" => Some(ExemplarKind::Punctuation),
                _ => None,
            };
        }
    }
    kind
}

/// Expands a UnicodeSet-lite exemplar string (ranges, `{multi}`, `\uXXXX`/`\UXXXXXXXX`/`\x{HEX}`, escapes) in declaration order.
pub(crate) fn expand_exemplar(set: &str) -> Vec<String> {
    let mut s = set.trim();
    if let Some(rest) = s.strip_prefix('[') {
        s = rest;
    }
    if let Some(rest) = s.strip_suffix(']') {
        s = rest;
    }
    let chars: Vec<char> = s.chars().collect();
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut i = 0;
    let mut prev: Option<char> = None;
    let mut range = false;

    let push_unique = |item: String,
                       out: &mut Vec<String>,
                       seen: &mut std::collections::HashSet<String>|
     -> bool {
        if out.len() >= MAX_EXEMPLAR_ITEMS {
            return false;
        }
        if seen.insert(item.clone()) {
            out.push(item);
        }
        true
    };

    let push_char = |ch: char,
                     out: &mut Vec<String>,
                     seen: &mut std::collections::HashSet<String>,
                     prev: &mut Option<char>,
                     range: &mut bool|
     -> bool {
        if *range {
            if let Some(lo) = *prev {
                if ch < lo {
                    if !push_unique("-".to_string(), out, seen)
                        || !push_unique(ch.to_string(), out, seen)
                    {
                        return false;
                    }
                } else {
                    let start = (lo as u32).saturating_add(1);
                    let end = (ch as u32).min((lo as u32).saturating_add(MAX_EXEMPLAR_RANGE));
                    for cp in start..=end {
                        if let Some(c) = char::from_u32(cp) {
                            if !push_unique(c.to_string(), out, seen) {
                                return false;
                            }
                        }
                    }
                }
            } else if !push_unique(ch.to_string(), out, seen) {
                return false;
            }
            *range = false;
            *prev = None;
            true
        } else {
            let ok = push_unique(ch.to_string(), out, seen);
            *prev = Some(ch);
            ok
        }
    };

    while i < chars.len() && out.len() < MAX_EXEMPLAR_ITEMS {
        let c = chars[i];
        if c == '\\' {
            let (maybe_ch, next) = read_escaped(&chars, i);
            if let Some(ch) = maybe_ch {
                if !push_char(ch, &mut out, &mut seen, &mut prev, &mut range) {
                    break;
                }
            } else if range {
                if !push_unique("-".to_string(), &mut out, &mut seen) {
                    break;
                }
                range = false;
                prev = None;
            }
            i = next;
        } else if c == '{' {
            if range {
                if !push_unique("-".to_string(), &mut out, &mut seen) {
                    break;
                }
                range = false;
            }
            let mut j = i + 1;
            let mut cluster = String::new();
            let mut closed = false;
            while j < chars.len() {
                if chars[j] == '}' {
                    closed = true;
                    j += 1;
                    break;
                }
                if chars[j] == '\\' {
                    let (maybe_ch, next) = read_escaped(&chars, j);
                    if let Some(ch) = maybe_ch {
                        cluster.push(ch);
                    }
                    j = next;
                    continue;
                }
                cluster.push(chars[j]);
                j += 1;
            }
            if !closed {
                break;
            }
            if !cluster.is_empty() && !push_unique(cluster, &mut out, &mut seen) {
                break;
            }
            prev = None;
            i = j;
        } else if c == '-'
            && prev.is_some()
            && !range
            && chars[i + 1..]
                .iter()
                .find(|ch| !ch.is_whitespace())
                .is_some_and(|ch| *ch != '{')
        {
            range = true;
            i += 1;
        } else if c.is_whitespace() {
            i += 1;
        } else {
            if !push_char(c, &mut out, &mut seen, &mut prev, &mut range) {
                break;
            }
            i += 1;
        }
    }
    if range {
        let _ = push_unique("-".to_string(), &mut out, &mut seen);
    }
    out
}

/// Reads a backslash escape starting at `chars[i] == '\\'`, returning `(decoded_char, next_index)`.
fn read_escaped(chars: &[char], i: usize) -> (Option<char>, usize) {
    let Some(&next) = chars.get(i + 1) else {
        return (None, i + 1);
    };
    match next {
        'u' | 'U' => {
            let digits = if next == 'u' { 4 } else { 8 };
            let end = i + 2 + digits;
            let Some(slice) = chars.get(i + 2..end) else {
                return (None, chars.len());
            };
            let hex: String = slice.iter().collect();
            let ch = u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32);
            (ch, end)
        }
        'x' => {
            if chars.get(i + 2) != Some(&'{') {
                return (None, i + 2);
            }
            let mut j = i + 3;
            let mut hex = String::new();
            while let Some(&ch) = chars.get(j) {
                if ch == '}' {
                    let cp = if !hex.is_empty() && hex.len() <= 6 {
                        u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32)
                    } else {
                        None
                    };
                    return (cp, j + 1);
                }
                if ch.is_ascii_hexdigit() && hex.len() < 6 {
                    hex.push(ch);
                    j += 1;
                } else {
                    while let Some(&skip) = chars.get(j) {
                        j += 1;
                        if skip == '}' {
                            break;
                        }
                    }
                    return (None, j);
                }
            }
            (None, chars.len())
        }
        other => (Some(other), i + 2),
    }
}

/// Whether `ldml` is a whole XML document: it parses, has a root element and closes every element it opens, so a truncated file is not one.
pub(crate) fn is_whole(ldml: &str) -> bool {
    let mut reader = Reader::from_str(ldml);
    let mut depth = 0usize;
    let mut rooted = false;
    loop {
        match reader.read_event() {
            Ok(Event::Start(_)) => {
                depth += 1;
                rooted = true;
            }
            Ok(Event::End(_)) => match depth.checked_sub(1) {
                Some(outer) => depth = outer,
                None => return false,
            },
            Ok(Event::Empty(_)) => rooted = true,
            Ok(Event::Eof) => return rooted && depth == 0,
            Ok(_) => {}
            Err(_) => return false,
        }
    }
}

/// `special`, `font`, `orientation`, `characterOrder`, `characters` and `exemplarCharacters` skip `alt` variants (LdmlDataMapper.cs:334, 445, 730-731).
fn skips_alt(path: &[String], name: &str) -> bool {
    match name {
        "special" | "characters" => path_is(path, &["ldml"]),
        "font" => path_is(path, &FONT_PARENT),
        "orientation" => path_is(path, &["ldml", "layout"]),
        "characterOrder" => path_is(path, &["ldml", "layout", "orientation"]),
        "exemplarCharacters" => path_is(path, &["ldml", "characters"]),
        _ => false,
    }
}

fn has_alt(e: &BytesStart<'_>) -> bool {
    e.attributes()
        .flatten()
        .any(|a| a.key.local_name().as_ref() == b"alt")
}

/// A font with a name is kept; its `types` give it the Default role when a space-separated token is `default` or unknown (LdmlDataMapper.cs:455-462).
fn read_font(e: &BytesStart<'_>, first: &mut Option<String>, default: &mut Option<String>) {
    let mut name = None;
    let mut is_default = false;
    for attr in e.attributes().flatten() {
        let Ok(value) = attr.unescape_value() else {
            continue;
        };
        match attr.key.local_name().as_ref() {
            b"name" => name = Some(value.into_owned()),
            b"types" => {
                is_default = value
                    .split(' ')
                    .filter(|t| !t.is_empty())
                    .any(|t| !matches!(t, "heading" | "emphasis" | "ui"))
            }
            _ => {}
        }
    }
    let Some(name) = name.filter(|n| !n.is_empty()) else {
        return;
    };
    if is_default && default.is_none() {
        *default = Some(name.clone());
    }
    first.get_or_insert(name);
}

fn local(e: &BytesStart<'_>) -> String {
    String::from_utf8_lossy(e.local_name().as_ref()).into_owned()
}

fn path_is(path: &[String], expected: &[&str]) -> bool {
    path.len() == expected.len() && path.iter().zip(expected).all(|(a, b)| a == b)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn font_of(xml: &str) -> Option<String> {
        from_ldml("x", xml).default_font
    }

    #[test]
    fn reads_direction_and_default_font() {
        let ws = from_ldml(
            "ar",
            r#"<ldml xmlns:sil="urn://www.sil.org/ldml/0.1"><layout><orientation><characterOrder>right-to-left</characterOrder></orientation></layout>
<special><sil:external-resources>
<sil:font name="Noto Sans Arabic"><sil:url>x</sil:url></sil:font>
<sil:font name="Scheherazade New" types="default"><sil:url>y</sil:url></sil:font>
</sil:external-resources></special></ldml>"#,
        );
        assert_eq!(ws.direction, Some(Direction::Rtl));
        assert_eq!(ws.default_font.as_deref(), Some("Scheherazade New"));
    }

    #[test]
    fn missing_character_order_is_ltr() {
        assert_eq!(from_ldml("x", "<ldml/>").direction, Some(Direction::Ltr));
        let top = "<ldml><layout><orientation><characterOrder>top-to-bottom</characterOrder></orientation></layout></ldml>";
        assert_eq!(from_ldml("x", top).direction, Some(Direction::Ltr));
    }

    #[test]
    fn font_without_types_is_the_fallback_and_unknown_types_are_default() {
        let wrap = |fonts: &str| {
            format!("<ldml xmlns:sil=\"s\"><special><sil:external-resources>{fonts}</sil:external-resources></special></ldml>")
        };
        assert_eq!(
            font_of(&wrap(r#"<sil:font name="Only"/>"#)).as_deref(),
            Some("Only")
        );
        assert_eq!(
            font_of(&wrap(
                r#"<sil:font name="A" types="ui"/><sil:font name="B" types="weird"/>"#
            ))
            .as_deref(),
            Some("B")
        );
        assert_eq!(
            font_of(&wrap(
                r#"<sil:font name="A" types="ui"/><sil:font name="B" types="heading"/>"#
            ))
            .as_deref(),
            Some("A")
        );
        assert_eq!(font_of(&wrap("")), None);
    }

    #[test]
    fn alt_variants_are_ignored() {
        let ldml = r#"<ldml xmlns:sil="s"><layout><orientation><characterOrder alt="x">right-to-left</characterOrder></orientation></layout>
<special><sil:external-resources><sil:font name="Alt" alt="v" types="default"/><sil:font name="Real" types="default"/></sil:external-resources></special></ldml>"#;
        let ws = from_ldml("x", ldml);
        assert_eq!(ws.direction, Some(Direction::Ltr));
        assert_eq!(ws.default_font.as_deref(), Some("Real"));
    }

    #[test]
    fn malformed_xml_keeps_what_was_read() {
        let ws = from_ldml(
            "x",
            r#"<ldml><layout><orientation><characterOrder>right-to-left</characterOrder></orientation></layout><oops"#,
        );
        assert_eq!(ws.direction, Some(Direction::Rtl));
    }

    #[test]
    fn reads_main_auxiliary_and_punctuation_exemplars_and_ignores_other_types_and_alts() {
        let ldml = r#"<ldml><characters>
<exemplarCharacters alt="proposed">[x]</exemplarCharacters>
<exemplarCharacters>[a-c {ch} \u00e1]</exemplarCharacters>
<exemplarCharacters type="auxiliary">[q \U00010400 {a\u0303}]</exemplarCharacters>
<exemplarCharacters type="punctuation">[\- , . ; \[\] &amp;]</exemplarCharacters>
<exemplarCharacters type="index">[A-Z]</exemplarCharacters>
</characters></ldml>"#;
        let ws = from_ldml("xx", ldml);
        assert_eq!(
            ws.exemplar,
            Some(
                vec!["a", "b", "c", "ch", "\u{00e1}"]
                    .into_iter()
                    .map(String::from)
                    .collect()
            )
        );
        assert_eq!(
            ws.auxiliary,
            Some(
                vec!["q", "\u{10400}", "a\u{0303}"]
                    .into_iter()
                    .map(String::from)
                    .collect()
            )
        );
        assert_eq!(
            ws.punctuation,
            Some(
                vec!["-", ",", ".", ";", "[", "]", "&"]
                    .into_iter()
                    .map(String::from)
                    .collect()
            )
        );
    }

    #[test]
    fn absent_exemplar_elements_stay_none() {
        let ws = from_ldml("xx", "<ldml/>");
        assert_eq!(ws.exemplar, None);
        assert_eq!(ws.auxiliary, None);
        assert_eq!(ws.punctuation, None);
    }

    #[test]
    fn expand_exemplar_handles_ranges_braces_escapes_and_literal_hyphens() {
        assert_eq!(expand_exemplar("[a-d]"), vec!["a", "b", "c", "d"]);
        assert_eq!(expand_exemplar("[a - c]"), vec!["a", "b", "c"]);
        assert_eq!(expand_exemplar("[-a]"), vec!["-", "a"]);
        assert_eq!(expand_exemplar("[a-]"), vec!["a", "-"]);
        assert_eq!(expand_exemplar(r"[a\-c]"), vec!["a", "-", "c"]);
        assert_eq!(expand_exemplar("[a-{ch}]"), vec!["a", "-", "ch"]);
        assert_eq!(
            expand_exemplar(r"[\u00e9 \U0001f600]"),
            vec!["\u{00e9}", "\u{1f600}"]
        );
        assert_eq!(expand_exemplar(r"[\\ \[ \]]"), vec!["\\", "[", "]"]);
        assert_eq!(expand_exemplar("[]"), Vec::<String>::new());
    }

    #[test]
    fn expand_exemplar_keeps_first_of_each_kind_and_handles_empty_set() {
        let ldml = r#"<ldml><characters>
<exemplarCharacters>[]</exemplarCharacters>
<exemplarCharacters>[z]</exemplarCharacters>
<exemplarCharacters type="auxiliary">[w]</exemplarCharacters>
</characters></ldml>"#;
        let ws = from_ldml("xx", ldml);
        assert_eq!(ws.exemplar, Some(Vec::new()));
        assert_eq!(ws.auxiliary, Some(vec!["w".to_string()]));
        assert_eq!(ws.punctuation, None);
    }

    #[test]
    fn expand_exemplar_caps_huge_ranges_and_total_output_with_dedup() {
        let huge = expand_exemplar(r"[\u0000-\U0010FFFF]");
        assert_eq!(huge.len(), MAX_EXEMPLAR_RANGE as usize + 1);
        assert_eq!(huge[0], "\0");
        assert_eq!(
            huge.last().unwrap(),
            &char::from_u32(MAX_EXEMPLAR_RANGE).unwrap().to_string()
        );

        let repeated = format!(
            "[{}]",
            [
                r"\u0000-\u0800",
                r"\u0801-\u1000",
                r"\u1001-\u1800",
                r"\u1801-\u2000",
            ]
            .join(" ")
        );
        let capped = expand_exemplar(&repeated);
        assert_eq!(capped.len(), MAX_EXEMPLAR_ITEMS);

        assert_eq!(expand_exemplar("[a b a b-d c]"), vec!["a", "b", "c", "d"]);
    }

    #[test]
    fn expand_exemplar_supports_braced_hex_escapes_reversed_ranges_and_skips_empty_clusters() {
        assert_eq!(expand_exemplar(r"[\x{002d}]"), vec!["-"]);
        assert_eq!(expand_exemplar(r"[\x{61}-\x{63}]"), vec!["a", "b", "c"]);
        assert_eq!(
            expand_exemplar(r"[\x{1f600} {a\x{0303}}]"),
            vec!["\u{1f600}", "a\u{0303}"]
        );
        assert_eq!(
            expand_exemplar(r"[\x{} \x{D800} \x{1234567} \x{zz}]"),
            Vec::<String>::new()
        );

        assert_eq!(expand_exemplar("[z-a]"), vec!["z", "-", "a"]);
        assert_eq!(expand_exemplar("[a--b]"), vec!["a", "-", "b"]);
        assert_eq!(expand_exemplar("[{} a {}]"), vec!["a"]);
    }

    #[test]
    fn accepts_explicit_type_main_on_exemplar_characters() {
        let ws = from_ldml(
            "xx",
            r#"<ldml><characters><exemplarCharacters type="main">[a-c]</exemplarCharacters></characters></ldml>"#,
        );
        assert_eq!(
            ws.exemplar,
            Some(vec!["a", "b", "c"].into_iter().map(String::from).collect())
        );
    }
}
