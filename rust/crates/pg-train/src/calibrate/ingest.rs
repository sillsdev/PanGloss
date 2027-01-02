//! Unified JSONL query ingestion for direct `CalibrationQuery` rows and `pangloss.speller_bench.features/v1`.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{default_category, CalibrationCandidate, CalibrationError, CalibrationQuery};

/// Schema identifier emitted by `pangloss speller-bench --dump-features`.
pub const FEATURES_V1_SCHEMA: &str = "pangloss.speller_bench.features/v1";

/// Coverage summary across ingested calibration queries and raw candidate signal columns.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct IngestSummary {
    pub direct_rows: usize,
    pub features_v1_rows: usize,
    pub skipped_no_gold_rows: usize,
    pub total_candidates: usize,
    pub nonzero_trng_shape_nll: usize,
    pub nonzero_trng_attested_bonus: usize,
    pub nonzero_lm_nll: usize,
    pub nonzero_lm_entropy: usize,
    pub nonzero_doc_word_bonus: usize,
    pub nonzero_doc_recency: usize,
    pub vouched_candidates: usize,
}

impl IngestSummary {
    /// Merge counts from another ingest summary into `self`.
    pub fn merge(&mut self, other: &Self) {
        self.direct_rows += other.direct_rows;
        self.features_v1_rows += other.features_v1_rows;
        self.skipped_no_gold_rows += other.skipped_no_gold_rows;
        self.total_candidates += other.total_candidates;
        self.nonzero_trng_shape_nll += other.nonzero_trng_shape_nll;
        self.nonzero_trng_attested_bonus += other.nonzero_trng_attested_bonus;
        self.nonzero_lm_nll += other.nonzero_lm_nll;
        self.nonzero_lm_entropy += other.nonzero_lm_entropy;
        self.nonzero_doc_word_bonus += other.nonzero_doc_word_bonus;
        self.nonzero_doc_recency += other.nonzero_doc_recency;
        self.vouched_candidates += other.vouched_candidates;
    }

    fn record_query(&mut self, is_features_v1: bool, query: &CalibrationQuery) {
        if is_features_v1 {
            self.features_v1_rows += 1;
        } else {
            self.direct_rows += 1;
        }
        self.total_candidates += query.candidates.len();
        for c in &query.candidates {
            if c.trng_shape_nll != 0.0 {
                self.nonzero_trng_shape_nll += 1;
            }
            if c.trng_attested_bonus != 0.0 {
                self.nonzero_trng_attested_bonus += 1;
            }
            if c.lm_nll != 0.0 {
                self.nonzero_lm_nll += 1;
            }
            if c.lm_entropy != 0.0 {
                self.nonzero_lm_entropy += 1;
            }
            if c.doc_word_bonus != 0.0 {
                self.nonzero_doc_word_bonus += 1;
            }
            if c.doc_recency != 0.0 {
                self.nonzero_doc_recency += 1;
            }
            if c.is_vouched {
                self.vouched_candidates += 1;
            }
        }
    }
}

#[derive(Debug, Deserialize)]
struct FeaturesV1Weights {
    #[serde(default)]
    language: Option<String>,
}

/// Candidate subset from `pangloss.speller_bench.features/v1`; ignores total ranked `cost`.
#[derive(Debug, Deserialize)]
struct FeaturesV1Candidate {
    is_gold: bool,
    #[serde(default)]
    is_vouched: Option<bool>,
    #[serde(default)]
    origin: Option<String>,
    #[serde(default)]
    tier_offset: Option<f64>,
    #[serde(default)]
    edit_cost: Option<f64>,
    #[serde(default)]
    edits: Option<u32>,
    #[serde(default)]
    trng_shape_nll: Option<f64>,
    #[serde(default)]
    trng_attested_bonus: Option<f64>,
    #[serde(default)]
    lm_nll: Option<f64>,
    #[serde(default)]
    lm_entropy: Option<f64>,
    #[serde(default)]
    doc_word_bonus: Option<f64>,
    #[serde(default)]
    doc_recency: Option<f64>,
}

#[derive(Debug, Deserialize)]
struct FeaturesV1Row {
    schema: String,
    #[serde(default)]
    group: Option<String>,
    #[serde(default)]
    lang: Option<String>,
    #[serde(default)]
    category: Option<String>,
    #[serde(default)]
    weights: Option<FeaturesV1Weights>,
    candidates: Vec<FeaturesV1Candidate>,
}

fn non_empty_trimmed(raw: Option<&str>) -> Option<&str> {
    raw.map(str::trim).filter(|s| !s.is_empty())
}

fn resolve_group(row: &FeaturesV1Row, group_override: Option<&str>) -> String {
    if let Some(g) = non_empty_trimmed(group_override) {
        return g.to_owned();
    }
    if let Some(g) = non_empty_trimmed(row.group.as_deref()) {
        return g.to_owned();
    }
    if let Some(l) = non_empty_trimmed(row.lang.as_deref()) {
        return l.to_owned();
    }
    if let Some(w) = row
        .weights
        .as_ref()
        .and_then(|w| non_empty_trimmed(w.language.as_deref()))
    {
        if w != "default" {
            return w.to_owned();
        }
    }
    "default".to_owned()
}

fn non_negative_finite_or_err(
    value: f64,
    field: &str,
    cand_idx: usize,
) -> Result<f64, CalibrationError> {
    if value.is_finite() && value >= 0.0 {
        Ok(value)
    } else {
        Err(CalibrationError::InvalidInput(format!(
            "candidate {cand_idx}: {field} must be finite and >= 0, got {value}"
        )))
    }
}

fn convert_features_v1(
    row: FeaturesV1Row,
    group_override: Option<&str>,
) -> Result<CalibrationQuery, CalibrationError> {
    debug_assert_eq!(row.schema, FEATURES_V1_SCHEMA);
    let group = resolve_group(&row, group_override);
    let category = non_empty_trimmed(row.category.as_deref())
        .map(str::to_owned)
        .unwrap_or_else(default_category);
    let mut candidates = Vec::with_capacity(row.candidates.len());
    for (ci, c) in row.candidates.into_iter().enumerate() {
        let raw_edit_cost = match (c.edit_cost, c.edits) {
            (Some(ec), _) => ec,
            (None, Some(edits)) => f64::from(edits),
            (None, None) => {
                return Err(CalibrationError::InvalidInput(format!(
                    "candidate {ci}: missing both edit_cost and edits"
                )));
            }
        };
        let tier_offset =
            non_negative_finite_or_err(c.tier_offset.unwrap_or(0.0), "tier_offset", ci)?;
        let edit_cost = non_negative_finite_or_err(raw_edit_cost, "edit_cost", ci)?;
        let trng_shape_nll =
            non_negative_finite_or_err(c.trng_shape_nll.unwrap_or(0.0), "trng_shape_nll", ci)?;
        let trng_attested_bonus = non_negative_finite_or_err(
            c.trng_attested_bonus.unwrap_or(0.0),
            "trng_attested_bonus",
            ci,
        )?;
        let lm_nll = non_negative_finite_or_err(c.lm_nll.unwrap_or(0.0), "lm_nll", ci)?;
        let lm_entropy = non_negative_finite_or_err(c.lm_entropy.unwrap_or(0.0), "lm_entropy", ci)?;
        let doc_word_bonus =
            non_negative_finite_or_err(c.doc_word_bonus.unwrap_or(0.0), "doc_word_bonus", ci)?;
        let doc_recency =
            non_negative_finite_or_err(c.doc_recency.unwrap_or(0.0), "doc_recency", ci)?;
        let is_vouched = c.is_vouched.unwrap_or(matches!(
            c.origin.as_deref(),
            Some("wordlist" | "fieldworks")
        ));
        candidates.push(CalibrationCandidate {
            is_gold: c.is_gold,
            tier_offset,
            edit_cost,
            trng_shape_nll,
            trng_attested_bonus,
            lm_nll,
            lm_entropy,
            doc_word_bonus,
            doc_recency,
            is_vouched,
        });
    }
    Ok(CalibrationQuery {
        group,
        category,
        candidates,
    })
}

fn parse_query_line_inner(
    line: &str,
    group_override: Option<&str>,
) -> Result<(CalibrationQuery, bool), CalibrationError> {
    let mut raw: Value = serde_json::from_str(line)
        .map_err(|e| CalibrationError::InvalidInput(format!("invalid JSON line: {e}")))?;

    match raw.get("schema") {
        Some(schema_val) => {
            let schema = schema_val.as_str().ok_or_else(|| {
                CalibrationError::InvalidInput(format!(
                    "expected string schema field, got {schema_val}"
                ))
            })?;
            if schema != FEATURES_V1_SCHEMA {
                return Err(CalibrationError::InvalidInput(format!(
                    "unsupported features schema {schema:?}; expected {FEATURES_V1_SCHEMA:?}"
                )));
            }
            let row: FeaturesV1Row = serde_json::from_value(raw).map_err(|e| {
                CalibrationError::InvalidInput(format!("invalid {FEATURES_V1_SCHEMA} row: {e}"))
            })?;
            Ok((convert_features_v1(row, group_override)?, true))
        }
        None => {
            let override_trimmed = non_empty_trimmed(group_override);
            if let (Some(g), Some(obj)) = (override_trimmed, raw.as_object_mut()) {
                obj.insert("group".to_owned(), Value::String(g.to_owned()));
                obj.remove("lang");
            }
            let mut q: CalibrationQuery = serde_json::from_value(raw).map_err(|e| {
                CalibrationError::InvalidInput(format!("invalid CalibrationQuery row: {e}"))
            })?;
            q.group = q.group.trim().to_owned();
            if q.group.is_empty() {
                return Err(CalibrationError::InvalidInput(
                    "direct CalibrationQuery row: group/lang must be non-empty".to_owned(),
                ));
            }
            Ok((q, false))
        }
    }
}

/// Parse one JSONL calibration line as either `pangloss.speller_bench.features/v1` or direct `CalibrationQuery`.
pub fn parse_query_line(
    line: &str,
    group_override: Option<&str>,
) -> Result<(CalibrationQuery, IngestSummary), CalibrationError> {
    let (query, is_features_v1) = parse_query_line_inner(line, group_override)?;
    let mut summary = IngestSummary::default();
    summary.record_query(is_features_v1, &query);
    Ok((query, summary))
}

/// Parse calibration JSONL rows; skips `features/v1` rows without any `is_gold` candidate.
pub fn parse_queries_jsonl(
    text: &str,
    group_override: Option<&str>,
) -> Result<(Vec<CalibrationQuery>, IngestSummary), CalibrationError> {
    let mut queries = Vec::new();
    let mut summary = IngestSummary::default();
    for (idx, line) in text.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let (query, is_features_v1) =
            parse_query_line_inner(trimmed, group_override).map_err(|e| match e {
                CalibrationError::InvalidInput(msg) => {
                    CalibrationError::InvalidInput(format!("line {}: {msg}", idx + 1))
                }
                other => other,
            })?;
        if is_features_v1
            && (query.candidates.is_empty() || !query.candidates.iter().any(|c| c.is_gold))
        {
            summary.skipped_no_gold_rows += 1;
            continue;
        }
        summary.record_query(is_features_v1, &query);
        queries.push(query);
    }
    Ok((queries, summary))
}
