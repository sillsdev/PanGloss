//! Structured dot-qualified gloss parsing (`head.qualifier1.qualifierN`) and semantic-group index.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use unicode_normalization::char::is_combining_mark;
use unicode_normalization::UnicodeNormalization;

/// A single gloss parsed into its semantic `head` and ordered dot-separated `qualifiers`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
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
/// - A gloss is split on `.` only when it contains no whitespace, has at least two segments,
///   every segment is non-empty, contains only Unicode letters, combining marks, digits, or
///   internal `-`/`_` (never leading/trailing `-`/`_`), no segment is all-numeric, and the head
///   segment contains at least one Unicode letter (so Leipzig tokens such as `"3SG.NOM"`,
///   `"eat.CAUS.PST"`, and `"make-ready.TR"` split cleanly while `"3.5"`, `"3.5m"`, `"v1.2"`,
///   `"etc."`, `"(sit.dwell)"`, `"sit.dwell,"`, `"hit,strike.fast"`, and `"..."` do not).
/// - All other glosses stay unstructured with `head` set to the NFC-normalized trimmed string and
///   empty `qualifiers`.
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

/// One entry in a semantic group indexed by `(ws_key, head_key)`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SenseGroupMember {
    pub sense_id: String,
    pub ws: String,
    pub gloss: StructuredGloss,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SemanticGroupIndexWire {
    groups: BTreeMap<String, BTreeMap<String, Vec<SenseGroupMember>>>,
}

/// One-level per-writing-system semantic groups mapping `(ws_key, head_key)` to senses sharing that head.
///
/// Glosses from different writing systems never merge. A sense with multiple glosses belongs to
/// the group of each indexable gloss's head within that gloss's writing system. Non-lexical
/// unstructured glosses (such as `"..."`, `"etc."`, `"3.5"`, or multi-word prose) are not indexed.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", from = "SemanticGroupIndexWire")]
pub struct SemanticGroupIndex {
    /// Partitioned by normalized writing-system key, then normalized head key.
    groups: BTreeMap<String, BTreeMap<String, Vec<SenseGroupMember>>>,
    /// Rebuilt on construction and deserialization so it cannot drift from `groups`.
    #[serde(skip)]
    by_sense: BTreeMap<String, BTreeMap<String, BTreeSet<String>>>,
}

impl From<SemanticGroupIndexWire> for SemanticGroupIndex {
    fn from(wire: SemanticGroupIndexWire) -> Self {
        let mut index = Self::default();
        for (ws_key, by_head) in wire.groups {
            let bucket = normalize_ws_key(&ws_key);
            for members in by_head.into_values() {
                for member in members {
                    index.insert_member(&bucket, member);
                }
            }
        }
        index.finalize();
        index
    }
}

impl SemanticGroupIndex {
    /// Builds an index from `(sense_id, ws, raw_gloss)` tuples, partitioned by normalized writing system.
    pub fn from_entries<'a>(
        entries: impl IntoIterator<Item = (&'a str, &'a str, &'a str)>,
    ) -> Self {
        let mut index = Self::default();
        for (sense_id, ws, raw) in entries {
            let Some(gloss) = parse_structured_gloss(raw) else {
                continue;
            };
            if !is_indexable_gloss(&gloss) {
                continue;
            }
            let ws_key = normalize_ws_key(ws);
            let member = SenseGroupMember {
                sense_id: sense_id.to_string(),
                ws: ws.to_string(),
                gloss,
            };
            index.insert_member(&ws_key, member);
        }
        index.finalize();
        index
    }

    /// Builds an index restricted to entries matching `ws_filter` under BCP-47 prefix matching.
    ///
    /// Matching is ASCII case-insensitive on the full tag or a primary subtag prefix separated by
    /// `'-'` (for example, `"en"` matches `"en"`, `"EN"`, and `"en-US"`, but not `"eng"` or `"ent"`).
    /// All matched entries are grouped under the normalized `ws_filter` key.
    pub fn from_entries_for_ws<'a>(
        ws_filter: &str,
        entries: impl IntoIterator<Item = (&'a str, &'a str, &'a str)>,
    ) -> Self {
        let bucket = normalize_ws_key(ws_filter);
        let mut index = Self::default();
        for (sense_id, ws, raw) in entries {
            if !ws_matches_filter(ws, ws_filter) {
                continue;
            }
            let Some(gloss) = parse_structured_gloss(raw) else {
                continue;
            };
            if !is_indexable_gloss(&gloss) {
                continue;
            }
            let member = SenseGroupMember {
                sense_id: sense_id.to_string(),
                ws: ws.to_string(),
                gloss,
            };
            index.insert_member(&bucket, member);
        }
        index.finalize();
        index
    }

    /// Members within `ws` whose gloss shares the normalized `head`.
    pub fn group_for_head(&self, ws: &str, head: &str) -> &[SenseGroupMember] {
        let ws_key = normalize_ws_key(ws);
        let head_key = normalize_head(head.trim());
        self.groups
            .get(&ws_key)
            .and_then(|by_head| by_head.get(&head_key))
            .map_or(&[], Vec::as_slice)
    }

    /// Sorted, deduplicated sense IDs sharing any group head with `sense_id` within `ws`, excluding `sense_id`.
    pub fn related_senses(&self, ws: &str, sense_id: &str) -> Vec<&str> {
        let ws_key = normalize_ws_key(ws);
        let Some(by_head) = self.groups.get(&ws_key) else {
            return Vec::new();
        };
        let Some(keys) = self.by_sense.get(&ws_key).and_then(|m| m.get(sense_id)) else {
            return Vec::new();
        };
        let mut out = BTreeSet::new();
        for key in keys {
            if let Some(members) = by_head.get(key) {
                for m in members {
                    if m.sense_id != sense_id {
                        out.insert(m.sense_id.as_str());
                    }
                }
            }
        }
        out.into_iter().collect()
    }

    /// Total number of distinct `(ws_key, head_key)` groups across all writing systems.
    pub fn group_count(&self) -> usize {
        self.groups.values().map(BTreeMap::len).sum()
    }

    /// Normalized writing-system keys in sorted order.
    pub fn writing_systems(&self) -> impl Iterator<Item = &str> {
        self.groups.keys().map(String::as_str)
    }

    /// Normalized head keys for `ws` in sorted order.
    pub fn heads_for_ws(&self, ws: &str) -> impl Iterator<Item = &str> {
        let ws_key = normalize_ws_key(ws);
        self.groups
            .get(&ws_key)
            .into_iter()
            .flat_map(|by_head| by_head.keys().map(String::as_str))
    }

    fn insert_member(&mut self, ws_key: &str, member: SenseGroupMember) {
        let head_key = normalize_head(&member.gloss.head);
        self.by_sense
            .entry(ws_key.to_string())
            .or_default()
            .entry(member.sense_id.clone())
            .or_default()
            .insert(head_key.clone());
        self.groups
            .entry(ws_key.to_string())
            .or_default()
            .entry(head_key)
            .or_default()
            .push(member);
    }

    fn finalize(&mut self) {
        for by_head in self.groups.values_mut() {
            for members in by_head.values_mut() {
                members.sort_by(|a, b| {
                    (
                        a.sense_id.as_str(),
                        normalize_ws_key(&a.ws),
                        a.gloss.head.as_str(),
                        &a.gloss.qualifiers,
                        a.gloss.raw.as_str(),
                    )
                        .cmp(&(
                            b.sense_id.as_str(),
                            normalize_ws_key(&b.ws),
                            b.gloss.head.as_str(),
                            &b.gloss.qualifiers,
                            b.gloss.raw.as_str(),
                        ))
                });
                members.dedup_by(|a, b| {
                    a.sense_id == b.sense_id
                        && normalize_ws_key(&a.ws) == normalize_ws_key(&b.ws)
                        && a.gloss.head == b.gloss.head
                        && a.gloss.qualifiers == b.gloss.qualifiers
                });
            }
        }
    }
}

fn is_valid_segment(seg: &str) -> bool {
    if seg.is_empty()
        || seg.starts_with(['-', '_'])
        || seg.ends_with(['-', '_'])
        || seg.chars().all(char::is_numeric)
    {
        return false;
    }
    seg.chars()
        .all(|c| c.is_alphanumeric() || is_combining_mark(c) || c == '-' || c == '_')
}

fn is_dot_qualified(trimmed: &str) -> bool {
    if !trimmed.contains('.') || trimmed.chars().any(char::is_whitespace) {
        return false;
    }
    let mut parts = trimmed.split('.');
    let Some(first) = parts.next() else {
        return false;
    };
    if !is_valid_segment(first) || !first.chars().any(char::is_alphabetic) {
        return false;
    }
    let mut rest_count = 0usize;
    for seg in parts {
        if !is_valid_segment(seg) {
            return false;
        }
        rest_count += 1;
    }
    rest_count >= 1
}

fn is_indexable_gloss(gloss: &StructuredGloss) -> bool {
    gloss.is_structured()
        || (is_valid_segment(&gloss.head) && gloss.head.chars().any(char::is_alphabetic))
}

fn normalize_nfc(s: &str) -> String {
    s.nfc().collect()
}

fn normalize_head(head: &str) -> String {
    head.nfc().flat_map(char::to_lowercase).nfc().collect()
}

fn normalize_ws_key(ws: &str) -> String {
    ws.trim().to_ascii_lowercase()
}

fn ws_matches_filter(ws: &str, filter: &str) -> bool {
    let ws = ws.trim();
    let filter = filter.trim();
    if filter.is_empty() {
        return false;
    }
    if ws.eq_ignore_ascii_case(filter) {
        return true;
    }
    ws.len() > filter.len()
        && ws.is_char_boundary(filter.len())
        && ws[..filter.len()].eq_ignore_ascii_case(filter)
        && ws.as_bytes()[filter.len()] == b'-'
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_plain_single_multi_and_leipzig_glosses() {
        assert_eq!(parse_structured_gloss(""), None);
        assert_eq!(parse_structured_gloss("   \t\n "), None);

        let plain = parse_structured_gloss("  sit  ").unwrap();
        assert_eq!(plain.raw, "sit");
        assert_eq!(plain.head, "sit");
        assert!(plain.qualifiers.is_empty());
        assert!(!plain.is_structured());

        let one = parse_structured_gloss("sit.dwell").unwrap();
        assert_eq!(one.head, "sit");
        assert_eq!(one.qualifiers, vec!["dwell"]);
        assert!(one.is_structured());

        let multi = parse_structured_gloss("go.away.fast").unwrap();
        assert_eq!(multi.head, "go");
        assert_eq!(multi.qualifiers, vec!["away", "fast"]);

        for (raw, head, quals) in [
            ("3SG.NOM", "3SG", vec!["NOM"]),
            ("eat.CAUS.PST", "eat", vec!["CAUS", "PST"]),
            ("make-ready.TR", "make-ready", vec!["TR"]),
            ("OM.3s.obj", "OM", vec!["3s", "obj"]),
        ] {
            let parsed = parse_structured_gloss(raw).unwrap();
            assert!(parsed.is_structured(), "expected structured: {raw:?}");
            assert_eq!(parsed.head, head);
            assert_eq!(parsed.qualifiers, quals);
        }
    }

    #[test]
    fn keeps_abbreviations_ellipses_versions_punctuation_and_prose_unstructured() {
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
            "3.5m",
            "v1.2",
            "(sit.dwell)",
            "sit.dwell,",
            "hit,strike.fast",
            "-sit.dwell",
            "sit.dwell-",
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
    fn normalizes_unicode_nfc_trailing_lowercase_and_non_latin_scripts() {
        let nfd = "cafe\u{0301}.fuerte";
        let nfc = "caf\u{00e9}.fuerte";
        let parsed_nfd = parse_structured_gloss(nfd).unwrap();
        let parsed_nfc = parse_structured_gloss(nfc).unwrap();
        assert_eq!(parsed_nfd.head, parsed_nfc.head);
        assert_eq!(parsed_nfd.qualifiers, parsed_nfc.qualifiers);
        assert_eq!(parsed_nfd.head, "caf\u{00e9}");

        // Trailing NFC after lowercasing aligns canonical combining class ordering.
        assert_eq!(
            normalize_head("\u{0130}\u{0323}"),
            normalize_head("i\u{0323}\u{0307}")
        );

        for (raw, head, qual) in [
            ("தமிழ்.பெயர்", "தமிழ்", "பெயர்"),
            ("стоять.тихо", "стоять", "тихо"),
            ("جلس.بهدوء", "جلس", "بهدوء"),
            ("坐.下", "坐", "下"),
        ] {
            let parsed = parse_structured_gloss(raw).unwrap();
            assert!(parsed.is_structured(), "expected structured: {raw:?}");
            assert_eq!(parsed.head, head);
            assert_eq!(parsed.qualifiers, vec![qual]);
        }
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
    fn semantic_group_index_partitions_by_ws_and_ignores_non_lexical_glosses() {
        let entries = [
            ("s1", "en", "chat.talk"),
            ("s2", "en", "chat.gossip"),
            ("s3", "fr", "chat.cat"),
            ("s4", "en", "..."),
            ("s5", "en", "etc."),
            ("s6", "en", "3.5"),
            ("s7", "en", "sit down"),
            ("s8", "en", "chat"),
        ];
        let idx = SemanticGroupIndex::from_entries(entries);
        assert_eq!(idx.group_count(), 2);
        assert_eq!(idx.writing_systems().collect::<Vec<_>>(), vec!["en", "fr"]);
        assert_eq!(idx.heads_for_ws("en").collect::<Vec<_>>(), vec!["chat"]);
        assert_eq!(idx.heads_for_ws("fr").collect::<Vec<_>>(), vec!["chat"]);

        // English "chat" and French "chat" never collide.
        assert_eq!(idx.related_senses("en", "s1"), vec!["s2", "s8"]);
        assert_eq!(idx.related_senses("fr", "s3"), Vec::<&str>::new());
        assert_eq!(idx.related_senses("en", "s3"), Vec::<&str>::new());
        assert_eq!(idx.group_for_head("en", "CHAT").len(), 3);
        assert_eq!(idx.group_for_head("fr", "chat").len(), 1);
        assert!(idx.group_for_head("en", "etc.").is_empty());
        assert!(idx.group_for_head("en", "...").is_empty());
        assert!(idx.group_for_head("en", "3.5").is_empty());
    }

    #[test]
    fn deduplicates_nfd_nfc_matches_bcp47_and_is_order_independent() {
        let entries = [
            ("s1", "en", "cafe\u{0301}.fuerte"),
            ("s1", "EN", "caf\u{00e9}.fuerte"),
            ("s2", "en-US", "caf\u{00e9}.fuerte"),
            ("s3", "eng", "caf\u{00e9}.fuerte"),
            ("s4", "ent", "caf\u{00e9}.fuerte"),
        ];
        let fwd = SemanticGroupIndex::from_entries_for_ws("en", entries);
        let rev_entries: Vec<_> = entries.iter().copied().rev().collect();
        let rev = SemanticGroupIndex::from_entries_for_ws("en", rev_entries);
        assert_eq!(fwd, rev);
        assert_eq!(fwd.group_for_head("en", "caf\u{00e9}").len(), 2);
        assert_eq!(fwd.related_senses("en", "s1"), vec!["s2"]);
        assert_eq!(fwd.related_senses("en", "s2"), vec!["s1"]);
        assert!(fwd.related_senses("en", "s3").is_empty());
    }

    #[test]
    fn wire_conversion_rebuilds_by_sense_and_enforces_serde_bounds() {
        fn assert_serde<T: Serialize + for<'de> Deserialize<'de>>() {}
        assert_serde::<StructuredGloss>();
        assert_serde::<SenseGroupMember>();
        assert_serde::<SemanticGroupIndex>();

        // Deserializing through SemanticGroupIndexWire rebuilds `by_sense` and normalizes keys.
        let mut by_head = BTreeMap::new();
        by_head.insert(
            "WRONG-KEY".to_string(),
            vec![
                SenseGroupMember {
                    sense_id: "s1".to_string(),
                    ws: "EN".to_string(),
                    gloss: parse_structured_gloss("cafe\u{0301}.fuerte").unwrap(),
                },
                SenseGroupMember {
                    sense_id: "s1".to_string(),
                    ws: "en".to_string(),
                    gloss: parse_structured_gloss("caf\u{00e9}.fuerte").unwrap(),
                },
                SenseGroupMember {
                    sense_id: "s2".to_string(),
                    ws: "en".to_string(),
                    gloss: parse_structured_gloss("Caf\u{00e9}.suave").unwrap(),
                },
            ],
        );
        let mut groups = BTreeMap::new();
        groups.insert("EN".to_string(), by_head);
        let rebuilt = SemanticGroupIndex::from(SemanticGroupIndexWire { groups });
        assert_eq!(rebuilt.group_count(), 1);
        assert_eq!(rebuilt.group_for_head("en", "caf\u{00e9}").len(), 2);
        assert_eq!(rebuilt.related_senses("en", "s1"), vec!["s2"]);
        assert!(rebuilt.related_senses("fr", "s1").is_empty());
    }
}
