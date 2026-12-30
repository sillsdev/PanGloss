//! `lexiconSearch`: read-only forgiving search over grammar senses and active supplied stems.
//! Wire shape and facet rules: `docs/formats/serve-protocol.md`, "Op `lexiconSearch`".

mod extract;
mod matcher;

use std::collections::{BTreeMap, BTreeSet};

use pg_grammar::catalog::best_ws_value;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use unicode_normalization::UnicodeNormalization;

use self::extract::build_supplied_rows;
pub(crate) use self::extract::extract_grammar_rows;
use self::matcher::{match_row, tokenize_units, Fold};
use crate::bounds::Bounds;
use crate::cost_table::{self, CostTable, CostTableWire};
use crate::envelope::{AnswerBody, ErrorBody, OpRequest};
use crate::ops::ServiceOp;
use crate::session::Session;
use crate::StopReason;

const VERSION: u32 = 1;
/// Default rows returned when `limit` is omitted.
pub const DEFAULT_LIMIT: usize = 50;
/// Maximum rows one `lexiconSearch` request may ask for.
pub const MAX_LIMIT: usize = 500;
/// Longest `query`, in UTF-8 bytes.
pub const MAX_QUERY_BYTES: usize = 4096;

impl ServiceOp for LexiconSearchRequest {
    const NAME: &'static str = "lexiconSearch";
    const PANIC_MESSAGE: &'static str = "lexicon search panicked; see stderr";
    const REQUEST_FIELDS: &'static [&'static str] = &[
        "query",
        "kind",
        "category",
        "slot",
        "glossWs",
        "entryGuids",
        "senseGuids",
        "msaGuids",
        "matchCase",
        "wholeWord",
        "limit",
        "costTable",
        "language",
        "grammarId",
    ];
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
            .map(|answer| (slot, AnswerBody::LexiconSearch(Box::new(answer))))
    }
}

const KINDS: [&str; 7] = [
    "root",
    "prefix",
    "suffix",
    "infix",
    "clitic",
    "circumfix",
    "affix",
];

/// Morpheme kind of a lexicon row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum MorphemeKind {
    Root,
    Prefix,
    Suffix,
    Infix,
    Clitic,
    Circumfix,
    Affix,
}

impl MorphemeKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Root => "root",
            Self::Prefix => "prefix",
            Self::Suffix => "suffix",
            Self::Infix => "infix",
            Self::Clitic => "clitic",
            Self::Circumfix => "circumfix",
            Self::Affix => "affix",
        }
    }
}

/// Whether a hit matched the whole field/token, a prefix, a substring, or by fuzzy edit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum MatchKind {
    Exact,
    Prefix,
    Substring,
    Fuzzy,
}

/// Which field produced the winning match on a row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub enum MatchedField {
    Form,
    Allomorph,
    CitationForm,
    Gloss,
    Feature,
}

/// A `lexiconSearch` request.
#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct LexiconSearchRequest {
    /// Search query matched against form, allomorphs, gloss, citation form and feature abbreviations in NFD. Empty or whitespace-only browses all filtered rows.
    pub query: String,
    /// Optional morpheme kind filter (`"root"`, `"prefix"`, `"suffix"`, `"infix"`, `"clitic"`, `"circumfix"`, `"affix"`).
    #[serde(default)]
    pub kind: Option<MorphemeKind>,
    /// Optional part-of-speech filter (abbreviation, name or GUID).
    #[serde(default)]
    pub category: Option<String>,
    /// Optional template slot filter (slot name or GUID).
    #[serde(default)]
    pub slot: Option<String>,
    /// Optional analysis writing-system tag to select for `gloss` (falls back to default when absent).
    #[serde(default)]
    pub gloss_ws: Option<String>,
    /// Optional case-insensitive filter restricting rows to these entry GUIDs.
    #[serde(default)]
    pub entry_guids: Option<Vec<String>>,
    /// Optional case-insensitive filter restricting rows to these sense GUIDs.
    #[serde(default)]
    pub sense_guids: Option<Vec<String>>,
    /// Optional case-insensitive filter restricting rows to these MSA GUIDs.
    #[serde(default)]
    pub msa_guids: Option<Vec<String>>,
    /// Require case-sensitive matching (default `false`).
    #[serde(default)]
    pub match_case: Option<bool>,
    /// Require whole-word or token-boundary matching; disallows mid-word substring matches (default `false`).
    #[serde(default)]
    pub whole_word: Option<bool>,
    /// Maximum rows to return, 1 to 500; absent is 50.
    #[serde(default)]
    pub limit: Option<usize>,
    /// Optional `pangloss.costTable/1` weighting fuzzy edits; absent prices every edit at 1.0.
    #[serde(default)]
    pub cost_table: Option<Box<CostTableWire>>,
    /// Target grammar by language tag (ASCII case-insensitive). Exclusive with `grammarId`. Required when the session holds more than one grammar.
    #[serde(default)]
    pub language: Option<String>,
    /// Target grammar by `ready.grammars[].grammarId` (exact). Exclusive with `language`. Required when the session holds more than one grammar.
    #[serde(default)]
    pub grammar_id: Option<String>,
}

impl OpRequest for LexiconSearchRequest {
    fn validate(&self) -> Result<(), String> {
        if self.query.len() > MAX_QUERY_BYTES {
            return Err(format!(
                "\"query\" is {} bytes; the most is {MAX_QUERY_BYTES}",
                self.query.len()
            ));
        }
        if let Some(limit) = self.limit {
            if limit == 0 || limit > MAX_LIMIT {
                return Err(format!(
                    "\"limit\" must be an integer from 1 to {MAX_LIMIT}"
                ));
            }
        }
        if self
            .category
            .as_deref()
            .is_some_and(|s| s.trim().is_empty())
        {
            return Err("\"category\" must not be empty".to_string());
        }
        if self.slot.as_deref().is_some_and(|s| s.trim().is_empty()) {
            return Err("\"slot\" must not be empty".to_string());
        }
        if self
            .gloss_ws
            .as_deref()
            .is_some_and(|s| s.trim().is_empty())
        {
            return Err("\"glossWs\" must not be empty".to_string());
        }
        for (field, list) in [
            ("entryGuids", self.entry_guids.as_deref()),
            ("senseGuids", self.sense_guids.as_deref()),
            ("msaGuids", self.msa_guids.as_deref()),
        ] {
            if let Some(items) = list {
                if items.iter().any(|s| s.trim().is_empty()) {
                    return Err(format!("\"{field}\" must not contain empty GUIDs"));
                }
            }
        }
        if let Some(table) = &self.cost_table {
            table.validate()?;
            if !table.confusables.is_empty() {
                return Err(
                    "\"costTable.confusables\" is not supported by lexiconSearch".to_string(),
                );
            }
        }
        Ok(())
    }
}

/// Half-open UTF-8 byte range inside the matched field string (NFC).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MatchedSpan {
    pub start: usize,
    pub end: usize,
}

/// One matched lexicon sense or MSA entry.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct LexiconSearchRow {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entry_guid: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sense_guid: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub msa_guid: Option<String>,
    pub kind: MorphemeKind,
    pub form: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lexeme_form: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub headword: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub citation_form: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub homograph: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allomorphs: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gloss: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gloss_ws: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub glosses: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub category: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slot: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub features: Option<Vec<String>>,
    pub matched_field: MatchedField,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub match_kind: Option<MatchKind>,
    pub matched_spans: Vec<MatchedSpan>,
    /// Match score; lower is better (`0.0` is an exact match, `< 0.5` non-fuzzy, `>= 1.0` fuzzy).
    pub score: f64,
}

/// Cross-filter facet counts computed over matching rows before `limit` truncation.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct FacetCounts {
    pub kind: BTreeMap<String, usize>,
    pub category: BTreeMap<String, usize>,
    pub slot: BTreeMap<String, usize>,
}

/// The answer to `lexiconSearch`.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct LexiconSearchAnswer {
    pub rows: Vec<LexiconSearchRow>,
    pub total_matched: usize,
    pub did_you_mean: Option<String>,
    pub counts: FacetCounts,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop_reason: Option<StopReason>,
}

/// The `interfaces.serveOps.lexiconSearch` capability object.
pub fn describe() -> Value {
    json!({
        "version": VERSION,
        "readOnly": true,
        "serveOnly": true,
        "request": crate::envelope::with_bounds(LexiconSearchRequest::REQUEST_FIELDS),
        "kinds": KINDS,
        "matchedFields": ["form", "allomorph", "citationForm", "gloss", "feature"],
        "matchKinds": ["exact", "prefix", "substring", "fuzzy"],
        "offsets": "utf8ByteOffsetsInMatchedFieldText",
        "answer": ["rows", "totalMatched", "didYouMean", "counts", "stopReason"],
        "errors": LexiconSearchRequest::ERROR_CODES,
        "stopReasons": StopReason::codes(&[StopReason::WorkLimit, StopReason::Deadline, StopReason::Cancelled]),
        "limits": {"defaultLimit": DEFAULT_LIMIT, "maxLimit": MAX_LIMIT, "maxQueryBytes": MAX_QUERY_BYTES},
        "facets": "cross-filtered over all query-matching rows before truncation",
    })
}

/// Pre-extracted immutable grammar sense row, cached once per `Session`.
#[derive(Debug, Clone)]
pub(crate) struct IndexedRow {
    pub(super) entry_guid: Option<String>,
    pub(super) sense_guid: Option<String>,
    pub(super) msa_guid: Option<String>,
    pub(super) sort_key: String,
    pub(super) kind: MorphemeKind,
    pub(super) form: String,
    pub(super) lexeme_form: Option<String>,
    pub(super) citation_form: Option<String>,
    pub(super) homograph: Option<u32>,
    pub(super) allomorphs: Vec<String>,
    pub(super) gloss: Option<String>,
    pub(super) gloss_ws: Option<String>,
    pub(super) glosses: BTreeMap<String, String>,
    pub(super) category: Option<String>,
    pub(super) category_keys: Vec<String>,
    pub(super) slot: Option<String>,
    pub(super) slot_facets: Vec<String>,
    pub(super) slot_keys: Vec<String>,
    pub(super) features: Vec<String>,
}

type MatchedCandidate = (LexiconSearchRow, String, bool, String);

fn key_matches_filter(keys: &[String], needle: &str) -> bool {
    let needle_nfd: String = needle.trim().to_lowercase().nfd().collect();
    keys.iter().any(|k| {
        let k_nfd: String = k.trim().to_lowercase().nfd().collect();
        k_nfd == needle_nfd
    })
}

fn guid_filter_set(list: Option<&[String]>) -> Option<BTreeSet<String>> {
    list.map(|items| {
        items
            .iter()
            .map(|s| s.trim().to_ascii_lowercase())
            .collect()
    })
}

fn guid_matches_set(value: Option<&str>, set: &Option<BTreeSet<String>>) -> bool {
    let Some(allowed) = set else {
        return true;
    };
    value.is_some_and(|v| allowed.contains(&v.trim().to_ascii_lowercase()))
}

fn select_gloss<'a>(
    row: &'a IndexedRow,
    requested_ws: Option<&str>,
) -> (Option<&'a str>, Option<&'a str>) {
    if let Some(req) = requested_ws {
        if let Some((ws, text)) = row
            .glosses
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(req.trim()))
        {
            return (Some(text.as_str()), Some(ws.as_str()));
        }
    }
    if let Some(text) = row.gloss.as_deref() {
        return (Some(text), row.gloss_ws.as_deref());
    }
    if let Some((ws, text)) = best_ws_value(&row.glosses, requested_ws) {
        return (Some(text), Some(ws));
    }
    (None, None)
}

#[allow(clippy::too_many_arguments)]
fn to_output_row(
    row: &IndexedRow,
    gloss: Option<&str>,
    gloss_ws: Option<&str>,
    matched_field: MatchedField,
    match_kind: Option<MatchKind>,
    matched_spans: Vec<MatchedSpan>,
    score: f64,
) -> LexiconSearchRow {
    let show_allomorphs =
        row.allomorphs.len() > 1 || (row.allomorphs.len() == 1 && row.allomorphs[0] != row.form);
    let headword = row
        .citation_form
        .clone()
        .or_else(|| row.lexeme_form.clone());
    LexiconSearchRow {
        entry_guid: row.entry_guid.clone(),
        sense_guid: row.sense_guid.clone(),
        msa_guid: row.msa_guid.clone(),
        kind: row.kind,
        form: row.form.clone(),
        lexeme_form: row.lexeme_form.clone(),
        headword,
        citation_form: row.citation_form.clone(),
        homograph: row.homograph.filter(|&n| n > 0),
        allomorphs: show_allomorphs.then(|| row.allomorphs.clone()),
        gloss: gloss.map(str::to_string),
        gloss_ws: gloss_ws.map(str::to_string),
        glosses: (!row.glosses.is_empty()).then(|| row.glosses.clone()),
        category: row.category.clone(),
        slot: row.slot.clone(),
        features: (!row.features.is_empty()).then(|| row.features.clone()),
        matched_field,
        match_kind,
        matched_spans,
        score,
    }
}

/// Answers one `lexiconSearch` request.
pub(crate) fn run_slot(
    session: &Session,
    slot_idx: usize,
    request: &LexiconSearchRequest,
    bounds: &Bounds,
) -> Result<LexiconSearchAnswer, ErrorBody> {
    let has_cost_table = request.cost_table.is_some();
    let compiled_table = match &request.cost_table {
        Some(wire) => session
            .cost_table_of(slot_idx, wire)
            .map_err(|msg| ErrorBody::new(crate::envelope::ErrorCode::BadRequest, msg))?,
        None => std::sync::Arc::new(CostTable::flat([cost_table::UNIT; 4])),
    };

    let query_trimmed = request.query.trim();
    let browse_mode = query_trimmed.is_empty();
    let match_case = request.match_case.unwrap_or(false);
    let whole_word = request.whole_word.unwrap_or(false);
    let limit = request.limit.unwrap_or(DEFAULT_LIMIT).min(MAX_LIMIT);
    let q_nfd: String = if browse_mode {
        String::new()
    } else {
        query_trimmed.nfd().collect()
    };
    let vernacular = Fold {
        match_case,
        language: session.check_language_of(slot_idx),
    };
    let analysis = Fold {
        match_case,
        language: None,
    };
    let units = |case| {
        if browse_mode {
            Vec::new()
        } else {
            tokenize_units(&q_nfd, case)
        }
    };
    let (vernacular_units, analysis_units) = (units(vernacular), units(analysis));

    let entry_filter = guid_filter_set(request.entry_guids.as_deref());
    let sense_filter = guid_filter_set(request.sense_guids.as_deref());
    let msa_filter = guid_filter_set(request.msa_guids.as_deref());
    let requested_gloss_ws = request.gloss_ws.as_deref().map(str::trim);

    let grammar_rows = session.lexicon_search_rows_of(slot_idx);
    let supplied_rows = build_supplied_rows(session, slot_idx);

    let mut counts = FacetCounts::default();
    let mut matched: Vec<MatchedCandidate> = Vec::new();
    let mut has_non_fuzzy = false;
    let mut scratch: [Vec<(u8, u64)>; 3] = Default::default();
    let mut stop_reason = None;

    for (scanned, row) in grammar_rows.iter().chain(supplied_rows.iter()).enumerate() {
        if scanned % 256 == 0 {
            if let Some(reason) = bounds.stop_now(scanned) {
                stop_reason = Some(reason);
                break;
            }
        }
        if !guid_matches_set(row.entry_guid.as_deref(), &entry_filter)
            || !guid_matches_set(row.sense_guid.as_deref(), &sense_filter)
            || !guid_matches_set(row.msa_guid.as_deref(), &msa_filter)
        {
            continue;
        }

        let (selected_gloss, selected_gloss_ws) = select_gloss(row, requested_gloss_ws);
        let (matched_field, match_kind, matched_spans, score, is_fuzzy, suggestion) = if browse_mode
        {
            (
                MatchedField::Form,
                None,
                Vec::new(),
                0.0,
                false,
                String::new(),
            )
        } else {
            let Some((field, hit)) = match_row(
                row,
                selected_gloss,
                &q_nfd,
                (&vernacular_units, vernacular),
                (&analysis_units, analysis),
                whole_word,
                &compiled_table,
                has_cost_table,
                &mut scratch,
            ) else {
                continue;
            };
            (
                field,
                Some(hit.match_kind),
                hit.spans,
                hit.score,
                hit.is_fuzzy,
                hit.suggestion,
            )
        };

        let kind_ok = request.kind.is_none_or(|k| row.kind == k);
        let cat_ok = request
            .category
            .as_deref()
            .is_none_or(|c| key_matches_filter(&row.category_keys, c));
        let slot_ok = request
            .slot
            .as_deref()
            .is_none_or(|s| key_matches_filter(&row.slot_keys, s));

        if cat_ok && slot_ok {
            *counts
                .kind
                .entry(row.kind.as_str().to_string())
                .or_insert(0) += 1;
        }
        if kind_ok && slot_ok {
            if let Some(cat) = &row.category {
                *counts.category.entry(cat.clone()).or_insert(0) += 1;
            }
        }
        if kind_ok && cat_ok {
            for slot in &row.slot_facets {
                *counts.slot.entry(slot.clone()).or_insert(0) += 1;
            }
        }

        if kind_ok && cat_ok && slot_ok {
            if !is_fuzzy {
                has_non_fuzzy = true;
            }
            matched.push((
                to_output_row(
                    row,
                    selected_gloss,
                    selected_gloss_ws,
                    matched_field,
                    match_kind,
                    matched_spans,
                    score,
                ),
                row.sort_key.clone(),
                is_fuzzy,
                suggestion,
            ));
        }
    }

    matched.sort_by(|(a, a_key, _, _), (b, b_key, _, _)| {
        a.score
            .total_cmp(&b.score)
            .then_with(|| a.form.cmp(&b.form))
            .then_with(|| a.entry_guid.cmp(&b.entry_guid))
            .then_with(|| a.sense_guid.cmp(&b.sense_guid))
            .then_with(|| a.msa_guid.cmp(&b.msa_guid))
            .then_with(|| a_key.cmp(b_key))
    });

    let total_matched = matched.len();
    let did_you_mean = if !browse_mode && !has_non_fuzzy {
        matched
            .first()
            .filter(|(_, _, is_fuzzy, _)| *is_fuzzy)
            .map(|(_, _, _, suggestion)| suggestion.clone())
    } else {
        None
    };

    let rows = matched
        .into_iter()
        .take(limit)
        .map(|(row, _, _, _)| row)
        .collect();

    Ok(LexiconSearchAnswer {
        rows,
        total_matched,
        did_you_mean,
        counts,
        stop_reason,
    })
}
