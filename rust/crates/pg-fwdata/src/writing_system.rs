//! A writing system's direction and default font from its `<tag>.ldml`, as LibPalaso's `LdmlDataMapper` and `WritingSystemDefinition` give them to FieldWorks.

use pg_snapshot::{Direction, WritingSystem};
use quick_xml::{events::BytesStart, events::Event, Reader};

const FONT_PARENT: [&str; 3] = ["ldml", "special", "external-resources"];
const ORDER_PATH: [&str; 4] = ["ldml", "layout", "orientation", "characterOrder"];

/// A malformed document yields what was read before the error; direction is `ltr` unless `characterOrder` says `right-to-left` (LdmlDataMapper.cs:398, 731).
pub(crate) fn from_ldml(tag: &str, ldml: &str) -> WritingSystem {
    let mut direction = Direction::Ltr;
    let mut first_font: Option<String> = None;
    let mut default_font: Option<String> = None;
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

/// `special`, `font`, `orientation` and `characterOrder` are read with `NonAltElement(s)` (LdmlDataMapper.cs:334, 445, 730-731).
fn skips_alt(path: &[String], name: &str) -> bool {
    match name {
        "special" => path_is(path, &["ldml"]),
        "font" => path_is(path, &FONT_PARENT),
        "orientation" => path_is(path, &["ldml", "layout"]),
        "characterOrder" => path_is(path, &["ldml", "layout", "orientation"]),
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
}
