//! A writing system's direction, default font and name from its `<tag>.ldml`, as LibPalaso's `LdmlDataMapper` reads them for FieldWorks (`DistFiles/Templates/ar.ldml`).

use pg_snapshot::{Direction, WritingSystem};
use quick_xml::{events::Event, Reader};

/// A malformed document yields what was read before the error: `characterOrder` is `RightToLeftScript`; the first `sil:font` whose `types` include `default` is `DefaultFont`. A value the LDML does not state stays absent.
pub(crate) fn from_ldml(tag: &str, ldml: &str) -> WritingSystem {
    let wanted_language = tag.replace('-', "_");
    let primary = tag.split(['-', '_']).next().unwrap_or(tag).to_string();
    let mut ws = WritingSystem {
        tag: tag.to_string(),
        ..WritingSystem::default()
    };
    let mut exact_name: Option<String> = None;
    let mut primary_name: Option<String> = None;
    let mut reader = Reader::from_str(ldml);
    let mut path: Vec<String> = Vec::new();
    let mut text = String::new();
    let mut language_type: Option<String> = None;
    while let Ok(event) = reader.read_event() {
        match event {
            Event::Start(e) => {
                let name = local(e.local_name().as_ref());
                if name == "font"
                    && ws.default_font.is_none()
                    && path_ends(&path, &["special", "external-resources"])
                {
                    ws.default_font = default_font(&e);
                }
                if name == "language" && path_ends(&path, &["localeDisplayNames", "languages"]) {
                    let mut kind = None;
                    let mut alternate = false;
                    for attr in e.attributes().flatten() {
                        match attr.key.as_ref() {
                            b"type" => kind = attr.unescape_value().ok().map(|v| v.into_owned()),
                            b"alt" | b"draft" => alternate = true,
                            _ => {}
                        }
                    }
                    language_type = if alternate { None } else { kind };
                }
                text.clear();
                path.push(name);
            }
            Event::Empty(e) => {
                if ws.default_font.is_none()
                    && local(e.local_name().as_ref()) == "font"
                    && path_ends(&path, &["special", "external-resources"])
                {
                    ws.default_font = default_font(&e);
                }
            }
            Event::Text(t) => {
                if let Ok(t) = t.unescape() {
                    text.push_str(&t);
                }
            }
            Event::End(_) => {
                let closed = path.pop();
                match closed.as_deref() {
                    Some("characterOrder") if path_ends(&path, &["layout", "orientation"]) => {
                        ws.direction = match text.trim() {
                            "right-to-left" => Some(Direction::Rtl),
                            "left-to-right" => Some(Direction::Ltr),
                            _ => ws.direction,
                        };
                    }
                    Some("language") if path_ends(&path, &["localeDisplayNames", "languages"]) => {
                        let value = text.trim();
                        if let (Some(kind), false) = (language_type.take(), value.is_empty()) {
                            if kind == wanted_language {
                                exact_name.get_or_insert_with(|| value.to_string());
                            } else if kind == primary {
                                primary_name.get_or_insert_with(|| value.to_string());
                            }
                        }
                    }
                    _ => {}
                }
                text.clear();
            }
            Event::Eof => break,
            _ => {}
        }
    }
    ws.name = exact_name.or(primary_name);
    ws
}

/// The font's name when its `types` include `default`.
fn default_font(e: &quick_xml::events::BytesStart<'_>) -> Option<String> {
    let mut font = None;
    let mut is_default = false;
    for attr in e.attributes().flatten() {
        let Ok(value) = attr.unescape_value() else {
            continue;
        };
        match attr.key.local_name().as_ref() {
            b"name" => font = Some(value.into_owned()),
            b"types" => {
                is_default = value
                    .split(|c: char| c == ',' || c.is_whitespace())
                    .any(|t| t == "default")
            }
            _ => {}
        }
    }
    font.filter(|_| is_default)
}

fn local(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn path_ends(path: &[String], tail: &[&str]) -> bool {
    path.len() >= tail.len()
        && path[path.len() - tail.len()..]
            .iter()
            .zip(tail)
            .all(|(a, b)| a == b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_direction_default_font_and_own_name() {
        let ws = from_ldml(
            "ar",
            r#"<ldml xmlns:sil="urn://www.sil.org/ldml/0.1"><identity><language type="ar"/></identity>
<localeDisplayNames><languages><language type="en">الإنجليزية</language><language type="ar">العربية</language></languages></localeDisplayNames>
<layout><orientation><characterOrder>right-to-left</characterOrder></orientation></layout>
<special xmlns:sil="urn://www.sil.org/ldml/0.1"><sil:external-resources>
<sil:font name="Noto Sans Arabic"><sil:url>x</sil:url></sil:font>
<sil:font name="Scheherazade New" types="default"><sil:url>y</sil:url></sil:font>
</sil:external-resources></special></ldml>"#,
        );
        assert_eq!(ws.direction, Some(Direction::Rtl));
        assert_eq!(ws.default_font.as_deref(), Some("Scheherazade New"));
        assert_eq!(ws.name.as_deref(), Some("العربية"));
    }

    #[test]
    fn states_nothing_it_is_not_told() {
        let ws = from_ldml("qaa-x-foo", "<ldml><identity/></ldml>");
        assert_eq!(
            ws,
            WritingSystem {
                tag: "qaa-x-foo".into(),
                ..WritingSystem::default()
            }
        );
    }
}
