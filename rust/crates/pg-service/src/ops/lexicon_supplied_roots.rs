//! `lexiconSuppliedRoots`: complete, unranked ID lookup for active supplied roots by POS class or whole gloss.
//! Wire shape and matching rules: `docs/formats/serve-protocol.md`, "Op `lexiconSuppliedRoots`".

use std::collections::{BTreeMap, BTreeSet, HashMap};

use pg_grammar::catalog::{best_ws_value, CatalogPos};
use pg_grammar::model::{Grammar, SynFeatureKind};
use pg_lexicon::ValidationState;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use unicode_normalization::UnicodeNormalization;

use crate::bounds::Bounds;
use crate::envelope::{AnswerBody, ErrorBody, OpRequest};
use crate::ops::ServiceOp;
use crate::session::Session;
use crate::StopReason;

const VERSION: u32 = 1;

impl ServiceOp for LexiconSuppliedRootsRequest {
    const NAME: &'static str = "lexiconSuppliedRoots";
    const PANIC_MESSAGE: &'static str = "supplied roots lookup panicked; see stderr";
    const REQUEST_FIELDS: &'static [&'static str] = &["class", "gloss", "language", "grammarId"];
    const ERROR_CODES: &'static [&'static str] = &["bad_request", "internal"];

    fn describe() -> Option<Value> {
        Some(describe())
    }

    fn dispatch(
        self,
        session: &Session,
        bounds: &Bounds,
    ) -> Result<(usize, AnswerBody), ErrorBody> {
        let slot = session.resolve_grammar(self.language.as_deref(), self.grammar_id.as_deref())?;
        run_slot(session, slot, &self, bounds)
            .map(|answer| (slot, AnswerBody::LexiconSuppliedRoots(answer)))
    }
}

/// A `lexiconSuppliedRoots` request.
#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct LexiconSuppliedRootsRequest {
    /// Optional part-of-speech class matched by name, abbreviation, label, or POS GUID/id (NFC, Unicode case-insensitive), expanded to all descendant classes.
    #[serde(default)]
    pub class: Option<String>,
    /// Optional whole-gloss filter matched against each active supplied root's single untagged gloss (NFC, Unicode case-insensitive; exact, not substring).
    #[serde(default)]
    pub gloss: Option<String>,
    /// Target grammar by language tag (ASCII case-insensitive). Exclusive with `grammarId`. Required when the session holds more than one grammar.
    #[serde(default)]
    pub language: Option<String>,
    /// Target grammar by `ready.grammars[].grammarId` (exact). Exclusive with `language`. Required when the session holds more than one grammar.
    #[serde(default)]
    pub grammar_id: Option<String>,
}

impl OpRequest for LexiconSuppliedRootsRequest {
    fn validate(&self) -> Result<(), String> {
        if self.class.as_deref().is_some_and(|s| s.trim().is_empty()) {
            return Err("\"class\" must not be empty".to_string());
        }
        if self.gloss.as_deref().is_some_and(|s| s.trim().is_empty()) {
            return Err("\"gloss\" must not be empty".to_string());
        }
        Ok(())
    }
}

/// The answer to `lexiconSuppliedRoots`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct LexiconSuppliedRootsAnswer {
    /// Sorted, deduplicated entry IDs of every matching active supplied root (empty when stopped early).
    pub ids: Vec<String>,
    /// `true` when every active supplied root was inspected; `false` when interrupted by bounds or cancellation.
    pub complete: bool,
    /// Why inspection stopped early (`"work_limit"`, `"deadline"`, or `"cancelled"`). Omitted when `complete` is `true`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop_reason: Option<StopReason>,
}

/// The `interfaces.serveOps.lexiconSuppliedRoots` capability object.
pub fn describe() -> Value {
    json!({
        "version": VERSION,
        "readOnly": true,
        "serveOnly": true,
        "request": crate::envelope::with_bounds(LexiconSuppliedRootsRequest::REQUEST_FIELDS),
        "answer": ["ids", "complete", "stopReason"],
        "errors": LexiconSuppliedRootsRequest::ERROR_CODES,
        "stopReasons": StopReason::codes(&[StopReason::WorkLimit, StopReason::Deadline, StopReason::Cancelled]),
    })
}

fn fold_key(text: &str) -> String {
    let lower: String = text.trim().nfc().flat_map(char::to_lowercase).collect();
    lower.nfc().collect()
}

fn push_key(set: &mut BTreeSet<String>, value: &str) {
    let folded = fold_key(value);
    if !folded.is_empty() {
        set.insert(folded);
    }
}

fn first_nonempty_ws_value<'a>(
    map: &'a BTreeMap<String, String>,
    preferred: Option<&str>,
) -> Option<&'a str> {
    if let Some((_, v)) = best_ws_value(map, preferred) {
        let trimmed = v.trim();
        if !trimmed.is_empty() {
            return Some(trimmed);
        }
    }
    map.values().map(|v| v.trim()).find(|v| !v.is_empty())
}

struct PosNode {
    bit: u32,
    parent_bit: Option<u32>,
    parent_guid: Option<String>,
    canonical_ids: BTreeSet<String>,
    match_keys: BTreeSet<String>,
}

fn build_pos_nodes(grammar: &Grammar) -> Vec<PosNode> {
    let symbols = grammar
        .syn_features
        .features
        .get(grammar.syn_features.pos.0 as usize)
        .and_then(|f| match &f.kind {
            SynFeatureKind::Symbolic { symbols, .. } => Some(symbols.as_slice()),
            _ => None,
        })
        .unwrap_or(&[]);

    let pref_ws = grammar
        .lexicon_catalog
        .as_ref()
        .and_then(|c| c.default_analysis_ws.as_deref());
    let catalog_ci: HashMap<String, &CatalogPos> = grammar
        .lexicon_catalog
        .as_ref()
        .map(|c| {
            c.parts_of_speech
                .iter()
                .map(|(k, v)| (k.to_ascii_lowercase(), v))
                .collect()
        })
        .unwrap_or_default();

    let add_catalog_pos = |id: &str, keys: &mut BTreeSet<String>| {
        if let Some(cat_pos) = catalog_ci.get(&id.to_ascii_lowercase()) {
            if let Some(name) = first_nonempty_ws_value(&cat_pos.name, pref_ws) {
                push_key(keys, name);
            }
            if let Some(abbr) = first_nonempty_ws_value(&cat_pos.abbr, pref_ws) {
                push_key(keys, abbr);
            }
        }
    };

    let info = grammar.syn_features.pos_info();
    if !info.is_empty() {
        return info
            .iter()
            .map(|p| {
                let mut canonical_ids = BTreeSet::new();
                let mut match_keys = BTreeSet::new();
                push_key(&mut canonical_ids, &p.id);
                push_key(&mut match_keys, &p.id);
                add_catalog_pos(&p.id, &mut match_keys);
                if let Some(guid) = p.guid.as_deref() {
                    push_key(&mut canonical_ids, guid);
                    push_key(&mut match_keys, guid);
                    if !guid.eq_ignore_ascii_case(&p.id) {
                        add_catalog_pos(guid, &mut match_keys);
                    }
                }
                if let Some(name) = p.name.as_deref() {
                    push_key(&mut match_keys, name);
                }
                push_key(&mut match_keys, &p.abbreviation);
                if let Some((sym_id, sym_label)) = symbols.get(p.bit as usize) {
                    push_key(&mut canonical_ids, sym_id);
                    push_key(&mut match_keys, sym_id);
                    push_key(&mut match_keys, sym_label);
                }
                PosNode {
                    bit: p.bit,
                    parent_bit: p.parent_bit,
                    parent_guid: p.parent_guid.as_deref().map(fold_key),
                    canonical_ids,
                    match_keys,
                }
            })
            .collect();
    }

    symbols
        .iter()
        .enumerate()
        .map(|(idx, (sym_id, sym_label))| {
            let mut canonical_ids = BTreeSet::new();
            let mut match_keys = BTreeSet::new();
            push_key(&mut canonical_ids, sym_id);
            push_key(&mut match_keys, sym_id);
            push_key(&mut match_keys, sym_label);
            add_catalog_pos(sym_id, &mut match_keys);
            PosNode {
                bit: idx as u32,
                parent_bit: None,
                parent_guid: None,
                canonical_ids,
                match_keys,
            }
        })
        .collect()
}

/// Resolves `query` against the grammar's POS hierarchy (NFC, Unicode case-insensitive) and returns the
/// folded canonical IDs of every matched class and all of its transitive descendants.
pub(crate) fn expand_pos_class_ids(grammar: &Grammar, query: &str) -> BTreeSet<String> {
    let needle = fold_key(query);
    if needle.is_empty() {
        return BTreeSet::new();
    }
    let nodes = build_pos_nodes(grammar);
    if nodes.is_empty() {
        return BTreeSet::new();
    }

    let mut by_bit: HashMap<u32, Vec<usize>> = HashMap::new();
    let mut by_id: HashMap<String, Vec<usize>> = HashMap::new();
    for (idx, node) in nodes.iter().enumerate() {
        by_bit.entry(node.bit).or_default().push(idx);
        for id in &node.canonical_ids {
            by_id.entry(id.clone()).or_default().push(idx);
        }
    }

    let mut children: Vec<Vec<usize>> = vec![Vec::new(); nodes.len()];
    for (idx, node) in nodes.iter().enumerate() {
        if let Some(pbit) = node.parent_bit {
            if let Some(parents) = by_bit.get(&pbit) {
                for &pidx in parents {
                    children[pidx].push(idx);
                }
            }
        }
        if let Some(pguid) = node.parent_guid.as_deref() {
            if let Some(parents) = by_id.get(pguid) {
                for &pidx in parents {
                    children[pidx].push(idx);
                }
            }
        }
    }

    let mut included = vec![false; nodes.len()];
    let mut stack = Vec::new();
    for (idx, node) in nodes.iter().enumerate() {
        if node.match_keys.contains(&needle) {
            included[idx] = true;
            stack.push(idx);
        }
    }
    while let Some(curr) = stack.pop() {
        for &child in &children[curr] {
            if !included[child] {
                included[child] = true;
                stack.push(child);
            }
        }
    }

    let mut out = BTreeSet::new();
    for (idx, node) in nodes.iter().enumerate() {
        if included[idx] {
            out.extend(node.canonical_ids.iter().cloned());
        }
    }
    out
}

/// Answers one `lexiconSuppliedRoots` request for grammar slot `slot_idx`.
pub(crate) fn run_slot(
    session: &Session,
    slot_idx: usize,
    request: &LexiconSuppliedRootsRequest,
    bounds: &Bounds,
) -> Result<LexiconSuppliedRootsAnswer, ErrorBody> {
    let class_ids = request
        .class
        .as_deref()
        .map(|c| expand_pos_class_ids(session.grammar_of(slot_idx), c));
    let gloss_needle = request.gloss.as_deref().map(fold_key);

    if let Some(reason) = bounds.stop_now(0) {
        return Ok(LexiconSuppliedRootsAnswer {
            ids: Vec::new(),
            complete: false,
            stop_reason: Some(reason),
        });
    }

    let Ok(lexicon) = session.lexicon_of(slot_idx) else {
        return Ok(LexiconSuppliedRootsAnswer {
            ids: Vec::new(),
            complete: true,
            stop_reason: None,
        });
    };

    if matches!(&class_ids, Some(ids) if ids.is_empty()) {
        return Ok(LexiconSuppliedRootsAnswer {
            ids: Vec::new(),
            complete: true,
            stop_reason: None,
        });
    }

    let snapshot = lexicon.snapshot();
    let catalog = lexicon.catalog();
    let mut ids = BTreeSet::new();

    for (scanned, entry) in snapshot.entries().iter().enumerate() {
        if scanned % 256 == 0 {
            if let Some(reason) = bounds.stop_now(scanned) {
                return Ok(LexiconSuppliedRootsAnswer {
                    ids: Vec::new(),
                    complete: false,
                    stop_reason: Some(reason),
                });
            }
        }
        if !matches!(entry.state, ValidationState::Active) {
            continue;
        }
        if let Some(expected_gloss) = gloss_needle.as_deref() {
            let entry_gloss = fold_key(&entry.gloss);
            if entry_gloss.is_empty() || entry_gloss != expected_gloss {
                continue;
            }
        }
        if let Some(allowed_pos) = class_ids.as_ref() {
            let pos_match = entry.signatures.iter().any(|sig_id| {
                catalog
                    .resolved(sig_id)
                    .and_then(|resolved| resolved.signature.pos.as_ref())
                    .is_some_and(|pos| allowed_pos.contains(&fold_key(&pos.id)))
            });
            if !pos_match {
                continue;
            }
        }
        ids.insert(entry.id.as_str().to_string());
    }

    Ok(LexiconSuppliedRootsAnswer {
        ids: ids.into_iter().collect(),
        complete: true,
        stop_reason: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use pg_featstruct::FeatId;
    use pg_grammar::model::{PosInfo, SynFeature, SynFeatureSystem};

    fn grammar_with_pos(symbols: Vec<(&str, &str)>, pos_info: Vec<PosInfo>) -> Grammar {
        let mut syn_features = SynFeatureSystem::new(
            vec![SynFeature {
                xml_id: "__pos__".into(),
                name: "partsOfSpeech".into(),
                kind: SynFeatureKind::Symbolic {
                    symbols: symbols
                        .into_iter()
                        .map(|(id, label)| (id.into(), label.into()))
                        .collect(),
                    default_symbol: None,
                },
            }],
            FeatId(0),
            None,
            None,
        );
        syn_features.set_pos_info(pos_info);
        Grammar {
            name: None,
            phon_features: Default::default(),
            char_tables: Vec::new(),
            syn_features,
            fs_interner: Default::default(),
            mpr_names: Vec::new(),
            mpr_features: Vec::new(),
            mpr_groups: Vec::new(),
            stem_names: Vec::new(),
            families: Vec::new(),
            natural_classes: Vec::new(),
            morphemes: Vec::new(),
            allomorph_owners: Vec::new(),
            allomorph_sources: Vec::new(),
            prules: Vec::new(),
            skipped_prules: Vec::new(),
            skipped_class_members: Vec::new(),
            skipped_pattern_nodes: Vec::new(),
            skipped_allomorph_parts: Vec::new(),
            mrules: Vec::new(),
            templates: Vec::new(),
            entries: Vec::new(),
            strata: Vec::new(),
            deletion_reapplications: 0,
            max_stem_count: 2,
            always_enforce_final_templates: false,
            merge_equivalent_analyses: true,
            representative_msas: BTreeMap::new(),
            sense_msas: BTreeMap::new(),
            sense_glosses: BTreeMap::new(),
            entry_citation_forms: BTreeMap::new(),
            lexicon_catalog: None,
            guess_roots: false,
            rejected_kinds: BTreeSet::new(),
            unplaced_environments: BTreeSet::new(),
            class_names_collide: false,
        }
    }

    #[test]
    fn expand_pos_class_ids_terminates_on_cycles_and_self_loops() {
        let info = vec![
            PosInfo {
                bit: 0,
                guid: Some("g-a".into()),
                id: "g-a".into(),
                name: Some("Alpha".into()),
                abbreviation: "a".into(),
                parent_bit: Some(1),
                parent_guid: Some("g-b".into()),
            },
            PosInfo {
                bit: 1,
                guid: Some("g-b".into()),
                id: "g-b".into(),
                name: Some("Beta".into()),
                abbreviation: "b".into(),
                parent_bit: Some(0),
                parent_guid: Some("g-a".into()),
            },
            PosInfo {
                bit: 2,
                guid: Some("g-c".into()),
                id: "g-c".into(),
                name: Some("Gamma".into()),
                abbreviation: "c".into(),
                parent_bit: Some(2),
                parent_guid: Some("g-c".into()),
            },
        ];
        let grammar = grammar_with_pos(vec![("g-a", "a"), ("g-b", "b"), ("g-c", "c")], info);
        assert_eq!(
            expand_pos_class_ids(&grammar, "alpha"),
            BTreeSet::from(["g-a".into(), "g-b".into()])
        );
        assert_eq!(
            expand_pos_class_ids(&grammar, "c"),
            BTreeSet::from(["g-c".into()])
        );
    }

    #[test]
    fn expand_pos_class_ids_uses_catalog_first_analysis_ws_and_nfc_case_folding() {
        let info = vec![PosInfo {
            bit: 0,
            guid: Some("g-noun".into()),
            id: "g-noun".into(),
            name: None,
            abbreviation: "n".into(),
            parent_bit: None,
            parent_guid: None,
        }];
        let mut grammar = grammar_with_pos(vec![("g-noun", "n")], info);
        let mut name = BTreeMap::new();
        name.insert("en".into(), "Cate\u{0301}gorie".into());
        name.insert("fr".into(), "Nom".into());
        let mut abbr = BTreeMap::new();
        abbr.insert("en".into(), "".into());
        abbr.insert("fr".into(), "nm".into());
        let mut parts_of_speech = BTreeMap::new();
        parts_of_speech.insert(
            "g-noun".into(),
            CatalogPos {
                abbr,
                name,
                catalog_source_id: None,
            },
        );
        grammar.lexicon_catalog = Some(pg_grammar::catalog::CatalogLexicon {
            default_analysis_ws: Some("en".into()),
            default_vernacular_ws: None,
            parts_of_speech,
            entries: BTreeMap::new(),
            links_kept: false,
            word_forms: None,
            translation_revision: None,
            ir_schema_version: None,
            sem_compile_warnings: vec![],
            wfi_glosses: BTreeMap::new(),
            inflection_classes: BTreeMap::new(),
            feature_defs: BTreeMap::new(),
            feature_values: BTreeMap::new(),
            feature_sets: vec![],
        });
        assert_eq!(
            expand_pos_class_ids(&grammar, "cat\u{00e9}gorie"),
            BTreeSet::from(["g-noun".into()])
        );
        // Empty preferred WS falls back to the first non-empty analysis WS.
        assert_eq!(
            expand_pos_class_ids(&grammar, "NM"),
            BTreeSet::from(["g-noun".into()])
        );
        // Non-preferred WS name is not mixed in when the preferred WS already has one.
        assert!(expand_pos_class_ids(&grammar, "Nom").is_empty());
    }
}
