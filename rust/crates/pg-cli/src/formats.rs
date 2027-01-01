//! Every format `pangloss` writes: its `schema` id, integer `schemaVersion` and form, as `--describe` lists them in `outputSchema`.

use serde::Serialize;
use serde_json::Value;

/// How a format is laid out, so a host knows which declared versions are in a document and which are in a stream or file.
#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Form {
    /// One JSON document that carries `schema` and `schemaVersion` itself.
    Json,
    /// JSON Lines: the first line (or each line's `type`) names the format; the version is declared here.
    Jsonl,
    Tsv,
    Sqlite,
}

/// One declared format.
#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Format {
    pub(crate) schema: &'static str,
    pub(crate) schema_version: u32,
    pub(crate) form: Form,
}

const fn doc(schema: &'static str, schema_version: u32) -> Format {
    Format {
        schema,
        schema_version,
        form: Form::Json,
    }
}

const fn lines(schema: &'static str, schema_version: u32) -> Format {
    Format {
        schema,
        schema_version,
        form: Form::Jsonl,
    }
}

pub(crate) const DESCRIBE: Format = doc("pangloss.describe", 2);
pub(crate) const TRACE_DETAILS: Format = doc(
    pg_service::rich_trace::SCHEMA,
    pg_service::rich_trace::SCHEMA_VERSION,
);
pub(crate) const TRACE: Format = doc(
    pg_service::trace_render::SCHEMA,
    pg_service::trace_render::SCHEMA_VERSION,
);
pub(crate) const WHY_NOT: Format =
    doc(pg_parse::why_not::SCHEMA, pg_parse::why_not::SCHEMA_VERSION);
pub(crate) const WHY_NOT_ROWS: Format = lines("pangloss.whynot-rows", 1);
pub(crate) const GRAMMAR_HEALTH: Format = doc(
    pg_grammar::grammar_health::report::GRAMMAR_HEALTH_SCHEMA,
    pg_grammar::grammar_health::report::GRAMMAR_HEALTH_SCHEMA_VERSION,
);
pub(crate) const DIAGNOSTICS: Format = doc("pangloss.diagnostics", 1);
pub(crate) const COMPILE_ERROR: Format = doc(
    crate::compile_failure::SCHEMA,
    crate::compile_failure::SCHEMA_VERSION,
);
pub(crate) const FACTS_RESULT: Format = doc("pangloss.facts-result", 1);
pub(crate) const EXPORT_FWMD: Format = doc(
    crate::export_fwmd_cmd::SCHEMA,
    crate::export_fwmd_cmd::SCHEMA_VERSION,
);
pub(crate) const EXPORT_HC_XML: Format = doc("pangloss.export-hc-xml", 1);
/// A marks document names itself by `format`, `pangloss-spelling-marks/v1`, so the declared id is the family name and the version is the `v1`.
pub(crate) const SPELLING_MARKS: Format = doc("pangloss-spelling-marks", 1);
/// A word-lists document names itself by `format`, `pangloss-word-lists/v2`, as a marks document does.
pub(crate) const WORD_LISTS: Format = doc("pangloss-word-lists", 2);
pub(crate) const IMPORT_WORDS_RESULT: Format = doc("pangloss.import-fieldworks-words", 1);
pub(crate) const SNAPSHOT: Format = doc(pg_snapshot::SCHEMA, pg_snapshot::SCHEMA_VERSION);
pub(crate) const TEXT_ANALYSIS: Format = doc(pg_analyzer::SCHEMA, pg_analyzer::SCHEMA_VERSION);
pub(crate) const STATS_MANIFEST: Format = doc(
    crate::stats_manifest::SCHEMA,
    crate::stats_manifest::SCHEMA_VERSION,
);
/// What `keyboard-cost-table` writes and `suggest` reads as `costTable`.
pub(crate) const COST_TABLE: Format = doc(
    pg_service::cost_table::SCHEMA,
    pg_service::cost_table::SCHEMA_VERSION,
);
pub(crate) const COST_COMPARE: Format = doc("pangloss.cost-compare", 1);
pub(crate) const TRANSLATE_DIFF: Format = doc(
    pg_service::translation_diff::SCHEMA,
    pg_service::translation_diff::SCHEMA_VERSION,
);
pub(crate) const MORPHEME_STATS: Format = doc(
    pg_service::morpheme_stats::SCHEMA,
    pg_service::morpheme_stats::SCHEMA_VERSION,
);
pub(crate) const READINGS_HISTOGRAM: Format = doc("pangloss.readings-histogram", 1);
pub(crate) const PHONOLOGY_EXAMPLES: Format = doc("pangloss.phonology-examples", 3);
pub(crate) const PACK: Format = doc("pangloss.pack", 1);
pub(crate) const SCREEN: Format = doc("pangloss.screen", 2);
pub(crate) const SCREEN_ROWS: Format = lines("pangloss.screen-row", 2);
pub(crate) const FIND_ROWS: Format = lines(
    pg_service::ops::find::FIND_ROW_SCHEMA,
    pg_service::ops::find::FIND_ROW_VERSION,
);
pub(crate) const SPELLER_BENCH: Format = doc("pangloss.spellerBench", 1);

pub(crate) const SERVE: Format = lines(pg_service::SCHEMA, pg_service::SCHEMA_VERSION);
pub(crate) const DIAGNOSTIC: Format =
    lines(crate::diagnostic::SCHEMA, crate::diagnostic::SCHEMA_VERSION);
pub(crate) const RETIRE: Format =
    lines(crate::retire::RETIRE_SCHEMA, crate::retire::RETIRE_VERSION);
pub(crate) const PARSE_ANALYSIS: Format = lines(
    pg_parse::PARSE_ANALYSIS_PROFILE,
    pg_parse::PARSE_ANALYSIS_SCHEMA_VERSION,
);
pub(crate) const STATS_ROWS: Format = lines("pangloss.stats", 1);
pub(crate) const GENERATE_ROWS: Format = lines("pangloss.generate-rows", 1);
pub(crate) const BATCH_TSV: Format = Format {
    schema: "pangloss.batch-tsv",
    schema_version: crate::BATCH_TSV_VERSION,
    form: Form::Tsv,
};
pub(crate) const RULE_DIAGNOSTICS_TSV: Format = Format {
    schema: "pangloss.rule-diagnostics-tsv",
    schema_version: 1,
    form: Form::Tsv,
};
pub(crate) const FACTS: Format = Format {
    schema: pg_facts::FACT_FORMAT,
    schema_version: pg_facts::FACT_SCHEMA_VERSION,
    form: Form::Sqlite,
};
pub(crate) const STATS_CACHE: Format = Format {
    schema: "pangloss.stats-cache",
    schema_version: pg_stats::SCHEMA_VERSION as u32,
    form: Form::Sqlite,
};

/// Puts `schema` and `schemaVersion` on a document built as a JSON object, first renaming the keys in `renamed` (old, new) so an old version key does not stay beside the new one.
pub(crate) fn stamp(mut document: Value, format: Format, renamed: &[(&str, &str)]) -> Value {
    let object = document
        .as_object_mut()
        .expect("a stamped document is a JSON object");
    for (old, new) in renamed {
        if let Some(value) = object.remove(*old) {
            object.insert((*new).to_string(), value);
        }
    }
    object.insert("schema".into(), Value::from(format.schema));
    object.insert("schemaVersion".into(), Value::from(format.schema_version));
    document
}
