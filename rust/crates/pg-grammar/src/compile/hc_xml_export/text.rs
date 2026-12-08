//! Escaping, boundary and any-segment markup the other writers share.

use super::Exporter;
use pg_snapshot::PhonContext;

pub(super) fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

pub(super) fn xml_id(prefix: &str, guid: &str) -> String {
    let tail: String = guid
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.') {
                c
            } else {
                '_'
            }
        })
        .collect();
    format!("{prefix}_{tail}")
}

pub(super) const NULL_BOUNDARY: &[&str] = &["^0", "*0", "&0", "\u{2205}"];
pub(super) const PLUS: &str = "bdry_plus";
pub(super) const NULL: &str = "bdry_null";
pub(super) const ANY: &str = "nc_any";

pub(super) fn edge_is_boundary(c: &PhonContext, first: bool) -> bool {
    match c {
        PhonContext::WordBoundary => true,
        PhonContext::Sequence { members } => {
            let edge = if first {
                members.first()
            } else {
                members.last()
            };
            matches!(edge, Some(PhonContext::WordBoundary))
        }
        _ => false,
    }
}

impl<'a> Exporter<'a> {
    pub(super) fn representations(reps: &[String]) -> String {
        reps.iter()
            .map(|r| format!("<Representation>{}</Representation>", esc(r)))
            .collect()
    }

    pub(super) fn boundary_pair(first: &str, second: &str) -> String {
        format!(
            "<OptionalSegmentSequence min=\"0\" max=\"-1\"><BoundaryMarker boundary=\"{first}\" /><BoundaryMarker boundary=\"{second}\" /></OptionalSegmentSequence>"
        )
    }

    pub(super) fn prefix_null() -> String {
        Self::boundary_pair(NULL, PLUS)
    }

    pub(super) fn suffix_null() -> String {
        Self::boundary_pair(PLUS, NULL)
    }

    pub(super) fn any_run(min: u32) -> String {
        format!(
            "<OptionalSegmentSequence min=\"{min}\" max=\"-1\"><SimpleContext naturalClass=\"{ANY}\" /></OptionalSegmentSequence>"
        )
    }

    pub(super) fn any_plus() -> String {
        format!(
            "{}{}{}",
            Self::prefix_null(),
            Self::any_run(1),
            Self::suffix_null()
        )
    }

    pub(super) fn any_star() -> String {
        format!(
            "{}{}{}",
            Self::prefix_null(),
            Self::any_run(0),
            Self::suffix_null()
        )
    }
}
