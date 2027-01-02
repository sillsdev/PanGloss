//! Structured dot-qualified gloss parsing (`head.qualifier1.qualifierN`) and semantic-group index (#1664).

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use unicode_normalization::UnicodeNormalization;

/// A single gloss parsed into its semantic `head` and ordered dot-separated `qualifiers`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct StructuredGloss {
    /// Trimmed original gloss text.
    pub raw: String,
    /// NFC-normalized head (or the whole trimmed gloss when unstructured).
    pub head: String,
    /// Ordered NFC-normalized qualifier segments following `head`.
    pub qualifiers: Vec<String>,
}

impl StructuredGloss {
    /// True when the gloss carried one or more dot-separated qualifiers.
    pub fn is_structured(&self) -> bool {
        !self.qualifiers.is_empty()
    }
}

/// Parses one gloss string into `head.qualifier1.qualifierN`.
///
/// Rules:
/// - Surrounding whitespace is trimmed; empty or whitespace-only input returns `None`.
/// - A gloss is split on `.` only when it contains no whitespace, has at least two non-empty
///   segments (rejecting leading/trailing `.`, `..`, and `...`), and at least one segment contains
///   an alphabetic character (keeping numeric strings such as `"3.5"` unstructured).
/// - All other glosses (including prose, `"etc."`, `"go to e.g. town"`, and `"3.5"`) stay
///   unstructured with `head` set to the NFC-normalized trimmed string and empty `qualifiers`.
pub fn parse_structured_gloss(raw: &str) -> Option<StructuredGloss> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if is_dot_qualified(trimmed) {
        let mut parts = trimmed.split('.').map(normalize_nfc);
        let head = parts.next()?;
        let qualifiers: Vec<String> = parts.collect();
        return Some(StructuredGloss {
            raw: trimmed.to_string(),
            head,
            qualifiers,
        });
    }
    Some(StructuredGloss {
        raw: trimmed.to_string(),
        head: normalize_nfc(trimmed),
        qualifiers: Vec::new(),
    })
}

/// Parses a writing-system keyed gloss map in deterministic `BTreeMap` order, dropping empty glosses.
pub fn parse_sense_glosses(glosses: &BTreeMap<String, String>) -> Vec<(String, StructuredGloss)> {
    glosses
        .iter()
        .filter_map(|(ws, raw)| parse_structured_gloss(raw).map(|g| (ws.clone(), g)))
        .collect()
}

/// One entry in a semantic group indexed by normalized gloss head.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct SenseGroupMember {
    pub sense_id: String,
    pub ws: String,
    pub gloss: StructuredGloss,
}

/// One-level semantic groups mapping normalized gloss head to the senses sharing that head.
///
/// A sense with multiple glosses belongs to the group of each gloss's head.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SemanticGroupIndex {
    groups: BTreeMap<String, Vec<SenseGroupMember>>,
    by_sense: BTreeMap<String, BTreeSet<String>>,
}

impl SemanticGroupIndex {
    /// Builds an index from `(sense_id, ws, raw_gloss)` tuples, sorting and deduplicating deterministically.
    pub fn from_entries<'a>(
        entries: impl IntoIterator<Item = (&'a str, &'a str, &'a str)>,
    ) -> Self {
        let mut index = Self::default();
        for (sense_id, ws, raw) in entries {
            let Some(gloss) = parse_structured_gloss(raw) else {
                continue;
            };
            let key = normalize_head(&gloss.head);
            index
                .by_sense
                .entry(sense_id.to_string())
                .or_default()
                .insert(key.clone());
            index.groups.entry(key).or_default().push(SenseGroupMember {
                sense_id: sense_id.to_string(),
                ws: ws.to_string(),
                gloss,
            });
        }
        for members in index.groups.values_mut() {
            members.sort();
            members.dedup();
        }
        index
    }

    /// Builds an index restricted to entries whose writing-system tag equals `ws_filter`.
    pub fn from_entries_for_ws<'a>(
        ws_filter: &str,
        entries: impl IntoIterator<Item = (&'a str, &'a str, &'a str)>,
    ) -> Self {
        Self::from_entries(entries.into_iter().filter(|(_, ws, _)| *ws == ws_filter))
    }

    /// Members whose gloss shares the normalized `head`.
    pub fn group_for_head(&self, head: &str) -> &[SenseGroupMember] {
        let key = normalize_head(head.trim());
        self.groups.get(&key).map_or(&[], Vec::as_slice)
    }

    /// Sorted, deduplicated sense IDs sharing any group head with `sense_id`, excluding `sense_id`.
    pub fn related_senses(&self, sense_id: &str) -> Vec<&str> {
        let Some(keys) = self.by_sense.get(sense_id) else {
            return Vec::new();
        };
        let mut out = BTreeSet::new();
        for key in keys {
            if let Some(members) = self.groups.get(key) {
                for m in members {
                    if m.sense_id != sense_id {
                        out.insert(m.sense_id.as_str());
                    }
                }
            }
        }
        out.into_iter().collect()
    }

    /// Number of distinct normalized head groups.
    pub fn group_count(&self) -> usize {
        self.groups.len()
    }

    /// Normalized head keys in sorted order.
    pub fn heads(&self) -> impl Iterator<Item = &str> {
        self.groups.keys().map(String::as_str)
    }
}

fn is_dot_qualified(trimmed: &str) -> bool {
    if !trimmed.contains('.') || trimmed.chars().any(char::is_whitespace) {
        return false;
    }
    let mut count = 0usize;
    let mut has_alpha = false;
    for seg in trimmed.split('.') {
        if seg.is_empty() {
            return false;
        }
        if seg.chars().any(char::is_alphabetic) {
            has_alpha = true;
        }
        count += 1;
    }
    count >= 2 && has_alpha
}

fn normalize_nfc(s: &str) -> String {
    s.nfc().collect()
}

fn normalize_head(head: &str) -> String {
    head.nfc().flat_map(char::to_lowercase).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_plain_single_and_multi_level_glosses() {
        assert_eq!(parse_structured_gloss(""), None);
        assert_eq!(parse_structured_gloss("   \t\n "), None);

        let plain = parse_structured_gloss("  sit  ").unwrap();
        assert_eq!(plain.raw, "sit");
        assert_eq!(plain.head, "sit");
        assert!(plain.qualifiers.is_empty());
        assert!(!plain.is_structured());

        let one = parse_structured_gloss("sit.dwell").unwrap();
        assert_eq!(one.raw, "sit.dwell");
        assert_eq!(one.head, "sit");
        assert_eq!(one.qualifiers, vec!["dwell"]);
        assert!(one.is_structured());

        let multi = parse_structured_gloss("go.away.fast").unwrap();
        assert_eq!(multi.head, "go");
        assert_eq!(multi.qualifiers, vec!["away", "fast"]);

        let affix = parse_structured_gloss("OM.3s.obj").unwrap();
        assert_eq!(affix.head, "OM");
        assert_eq!(affix.qualifiers, vec!["3s", "obj"]);
    }

    #[test]
    fn keeps_abbreviations_ellipses_decimals_and_prose_unstructured() {
        for raw in [
            "etc.",
            "e.g.",
            "...",
            "..",
            ".leading",
            "trailing.",
            "a..b",
            "3.5",
            "1.2.3",
            "sit down",
            "go to e.g. town",
            "to sit.dwell",
        ] {
            let parsed = parse_structured_gloss(raw).unwrap();
            assert!(!parsed.is_structured(), "should stay unstructured: {raw:?}");
            assert_eq!(parsed.head, normalize_nfc(raw.trim()));
        }
    }

    #[test]
    fn normalizes_unicode_nfc_and_handles_non_latin_glosses() {
        let nfd = "cafe\u{0301}.fuerte";
        let nfc = "caf\u{00e9}.fuerte";
        let parsed_nfd = parse_structured_gloss(nfd).unwrap();
        let parsed_nfc = parse_structured_gloss(nfc).unwrap();
        assert_eq!(parsed_nfd.head, parsed_nfc.head);
        assert_eq!(parsed_nfd.qualifiers, parsed_nfc.qualifiers);
        assert_eq!(parsed_nfd.head, "caf\u{00e9}");

        let sw = parse_structured_gloss("kaa.chini").unwrap();
        assert_eq!(sw.head, "kaa");
        assert_eq!(sw.qualifiers, vec!["chini"]);

        let fr = parse_structured_gloss("aller.vite").unwrap();
        assert_eq!(fr.head, "aller");
        assert_eq!(fr.qualifiers, vec!["vite"]);
    }

    #[test]
    fn parses_sense_gloss_btreemap_deterministically() {
        let mut glosses = BTreeMap::new();
        glosses.insert("sw".to_string(), "kaa.chini".to_string());
        glosses.insert("en".to_string(), "sit.dwell".to_string());
        glosses.insert("fr".to_string(), "   ".to_string());
        let parsed = parse_sense_glosses(&glosses);
        let tags: Vec<&str> = parsed.iter().map(|(ws, _)| ws.as_str()).collect();
        assert_eq!(tags, vec!["en", "sw"]);
        assert_eq!(parsed[0].1.head, "sit");
        assert_eq!(parsed[0].1.qualifiers, vec!["dwell"]);
        assert_eq!(parsed[1].1.head, "kaa");
        assert_eq!(parsed[1].1.qualifiers, vec!["chini"]);
    }

    #[test]
    fn semantic_group_index_groups_by_head_and_dedups_related_senses() {
        let entries = [
            ("s1", "en", "sit.dwell"),
            ("s2", "en", "Sit.down"),
            ("s3", "en", "stand"),
            ("s1", "en", "stand.up"),
            ("s2", "en", "sit.dwell"),
            ("s4", "es", "sentar.bajo"),
        ];
        let en = SemanticGroupIndex::from_entries_for_ws("en", entries);
        assert_eq!(en.group_count(), 2);
        let heads: Vec<&str> = en.heads().collect();
        assert_eq!(heads, vec!["sit", "stand"]);

        assert_eq!(en.group_for_head("SIT").len(), 3);
        assert_eq!(en.group_for_head("missing").len(), 0);
        assert_eq!(en.related_senses("s1"), vec!["s2", "s3"]);
        assert_eq!(en.related_senses("s2"), vec!["s1"]);
        assert_eq!(en.related_senses("s3"), vec!["s1"]);
        assert!(en.related_senses("s4").is_empty());

        let all = SemanticGroupIndex::from_entries(entries);
        assert_eq!(all.group_count(), 3);
        assert_eq!(all.group_for_head("sentar").len(), 1);
    }
}
