//! Exports FieldWorks interlinear texts from `.fwdata` and `.fwbackup` files into deterministic `.fw.md` documents using `{.gloss}` blocks.
#![forbid(unsafe_code)]

pub mod export;
mod format;
mod render;
pub mod text_links;
mod xml;

pub use text_links::{merge_text_links, TextAnalysisRef, TextLinkData, TextSilfwRef};
pub use xml::{is_safe_guid, GraphBuilder};

use std::io::BufRead;
use std::path::Path;

use serde::Serialize;
use thiserror::Error;

/// Errors raised when reading the input project file. Stale or dangling GUID references inside a readable project become diagnostics instead of errors.
#[derive(Debug, Error)]
pub enum ExportError {
    #[error("failed to read project: {0}")]
    Io(#[source] std::io::Error),
    #[error("malformed XML: {0}")]
    Xml(String),
    #[error("not a .fwdata file: no <rt> records found")]
    NotFwdata,
    #[error("not a .fwbackup: {0}")]
    Backup(String),
}

/// One dangling, wrong-class, or orphaned GUID reference encountered during export.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StaleTarget {
    pub guid: String,
    pub kind: String,
    pub reason: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text_guid: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<String>,
}

/// One exported interlinear text document and its summary counts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportedText {
    pub guid: String,
    pub title: String,
    pub markdown: String,
    pub sha256: String,
    pub paragraphs: usize,
    pub segments: usize,
    pub words: usize,
    pub stale_targets: Vec<StaleTarget>,
}

/// Complete result of exporting interlinear texts from a project.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportResult {
    pub texts: Vec<ExportedText>,
    pub missing_targets: Vec<StaleTarget>,
}

/// Options controlling text selection and optional parser fallback.
#[derive(Debug, Clone, Default)]
pub struct ExportOptions {
    /// Canonical or raw FieldWorks `Text` GUIDs to export; empty exports all texts.
    pub text_guids: Vec<String>,
    /// When true and a `WordParser` is supplied, unanalyzed words receive a parser reading marked `\ap parser`.
    pub parse_missing: bool,
    /// Optional FieldWorks database name used in `silfw://` deep links; defaults to the input filename stem.
    pub project_name: Option<String>,
}

/// One morpheme returned by an optional parser fallback for an unanalyzed word.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ParsedMorph {
    pub form: String,
    pub lemma: Option<String>,
    pub gloss: Option<String>,
    pub pos: Option<String>,
    pub allomorph_guid: Option<String>,
    pub msa_guid: Option<String>,
    pub sense_guid: Option<String>,
}

/// One analyzed word reading returned by an optional parser fallback.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ParsedWord {
    pub morphs: Vec<ParsedMorph>,
    pub word_gloss: Option<String>,
    pub word_pos: Option<String>,
    pub analysis_guid: Option<String>,
}

/// Optional parser hook so `pg-fwmd` stays decoupled from `pg-parse`.
pub trait WordParser {
    fn parse_word(&self, surface: &str) -> Option<ParsedWord>;
}

/// Streams a `.fwdata` or `.fwbackup` from `path` on demand and exports its interlinear texts as deterministic LF `.fw.md`.
pub fn export_texts_from_path(
    path: &Path,
    options: &ExportOptions,
    parser: Option<&dyn WordParser>,
) -> Result<ExportResult, ExportError> {
    let (graph, discovered_name) = xml::parse_path(path)?;
    Ok(render::export_graph(
        &graph,
        options,
        discovered_name,
        parser,
    ))
}

/// Streams a `.fwdata` XML document from any buffered reader and exports its interlinear texts as deterministic LF `.fw.md`.
pub fn export_texts_from_reader<R: BufRead>(
    reader: R,
    options: &ExportOptions,
    parser: Option<&dyn WordParser>,
) -> Result<ExportResult, ExportError> {
    let graph = xml::parse_reader(reader)?;
    Ok(render::export_graph(&graph, options, None, parser))
}

/// Streams a `.fwdata` or `.fwbackup` from `path` on demand and exports its interlinear texts along with extracted links and morpheme references.
pub fn export_texts_and_links_from_path(
    path: &Path,
    options: &ExportOptions,
    parser: Option<&dyn WordParser>,
) -> Result<(ExportResult, Vec<TextLinkData>), ExportError> {
    let (graph, discovered_name) = xml::parse_path(path)?;
    Ok(render::export_graph_with_links(
        &graph,
        options,
        discovered_name,
        parser,
    ))
}

/// Streams a `.fwdata` XML document from any buffered reader and exports its interlinear texts along with extracted links and morpheme references.
pub fn export_texts_and_links_from_reader<R: BufRead>(
    reader: R,
    options: &ExportOptions,
    parser: Option<&dyn WordParser>,
) -> Result<(ExportResult, Vec<TextLinkData>), ExportError> {
    let graph = xml::parse_reader(reader)?;
    Ok(render::export_graph_with_links(
        &graph, options, None, parser,
    ))
}

/// Exports interlinear texts from an incrementally populated `GraphBuilder`.
pub fn export_texts_from_builder(
    builder: GraphBuilder,
    options: &ExportOptions,
    project_name: Option<String>,
    parser: Option<&dyn WordParser>,
) -> Result<ExportResult, ExportError> {
    let graph = builder.into_graph()?;
    Ok(render::export_graph(&graph, options, project_name, parser))
}

#[cfg(test)]
mod tests;
