//! `exportFwmd`: reads interlinear texts, Grammar Guide sections, open issues, and links from the session's `.fwdata`/`.fwbackup` path on demand and emits deterministic `.fw.md` documents without retaining the XML DOM in memory.

use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

use pg_fwdata::guide::{self, GuideAndIssues};
use pg_fwmd::export::{
    self, ExportSource, ExportedDoc, GuideSection, IssueEntry, LinkEntry, LinkOrigin,
    ProjectExport, RichParagraph, RichRun, SilfwRef,
};
use pg_fwmd::{
    export_texts_from_path, ExportOptions, ExportResult, ParsedMorph, ParsedWord, WordParser,
};
use pg_grammar::model::Grammar;
use pg_parse::bounded::RunBounds;
use pg_parse::{project_parse_analysis_occurrences, Morpher, ParseOptions, ParseRun};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::bounds::Bounds;
use crate::envelope::{AnswerBody, ErrorBody, ErrorCode, OpRequest};
use crate::ops::ServiceOp;
use crate::session::Session;
use crate::StopReason;

const VERSION: u32 = 1;

impl Session {
    /// Records the `.fwdata` or `.fwbackup` path backing a grammar slot so `exportFwmd` can read project records on demand.
    pub fn with_project_path(mut self, slot: usize, path: PathBuf) -> Self {
        if let Some(grammar) = self.grammars.get_mut(slot) {
            grammar.project_path = Some(path);
        }
        self
    }
}

impl ServiceOp for ExportFwmdRequest {
    const NAME: &'static str = "exportFwmd";
    const PANIC_MESSAGE: &'static str = "exportFwmd panicked; see stderr";
    const REQUEST_FIELDS: &'static [&'static str] =
        &["kind", "textGuids", "parseMissing", "language", "grammarId"];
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
        run_slot(session, slot, &self, bounds).map(|body| (slot, AnswerBody::ExportFwmd(body)))
    }
}

/// Request for `exportFwmd`: exports interlinear texts, Guide sections, open issues, or links from the session's FieldWorks project path.
#[derive(Debug, Clone, Default, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ExportFwmdRequest {
    /// Export kind: `"texts"` (default), `"guide"`, `"issues"`, `"links"`, or `"project"`.
    #[serde(default)]
    pub kind: Option<String>,
    /// Optional FieldWorks `Text` GUID filter (`"texts"` kind only); when absent or empty, every text is exported.
    #[serde(default)]
    pub text_guids: Option<Vec<String>>,
    /// When true (`"texts"` kind only), parse unanalyzed words with the session's loaded parser and mark them `\ap parser`.
    #[serde(default)]
    pub parse_missing: Option<bool>,
    /// Target grammar by language tag (ASCII case-insensitive). Exclusive with `grammarId`.
    #[serde(default)]
    pub language: Option<String>,
    /// Target grammar by `ready.grammars[].grammarId` (exact). Exclusive with `language`.
    #[serde(default)]
    pub grammar_id: Option<String>,
}

impl OpRequest for ExportFwmdRequest {
    fn validate(&self) -> Result<(), String> {
        let kind = self.kind.as_deref().unwrap_or("texts");
        if !matches!(kind, "texts" | "guide" | "issues" | "links" | "project") {
            return Err(format!(
                "unsupported exportFwmd kind {kind:?}; supported kinds: \"texts\", \"guide\", \"issues\", \"links\", \"project\""
            ));
        }
        if kind != "texts" {
            if self.text_guids.as_ref().is_some_and(|g| !g.is_empty()) {
                return Err(format!(
                    "textGuids applies only to kind \"texts\", not kind {kind:?}"
                ));
            }
            if self.parse_missing == Some(true) {
                return Err(format!(
                    "parseMissing applies only to kind \"texts\", not kind {kind:?}"
                ));
            }
        }
        if let Some(guids) = &self.text_guids {
            for guid in guids {
                if !pg_fwmd::is_safe_guid(guid.trim()) {
                    return Err(format!(
                        "invalid textGuids entry {guid:?}: expected ASCII letters, digits, and internal hyphens only"
                    ));
                }
            }
        }
        Ok(())
    }
}

/// One dangling, wrong-class, or orphaned GUID reference encountered while exporting `.fw.md`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct StaleTargetWire {
    pub guid: String,
    pub kind: String,
    pub reason: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text_guid: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<String>,
}

impl From<pg_fwmd::StaleTarget> for StaleTargetWire {
    fn from(t: pg_fwmd::StaleTarget) -> Self {
        Self {
            guid: t.guid,
            kind: t.kind,
            reason: t.reason,
            text_guid: t.text_guid,
            context: t.context,
        }
    }
}

/// One exported interlinear text document and its summary counts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct ExportedTextWire {
    pub guid: String,
    pub title: String,
    pub markdown: String,
    pub sha256: String,
    pub paragraphs: usize,
    pub segments: usize,
    pub words: usize,
    pub stale_targets: Vec<StaleTargetWire>,
}

impl From<pg_fwmd::ExportedText> for ExportedTextWire {
    fn from(t: pg_fwmd::ExportedText) -> Self {
        Self {
            guid: t.guid,
            title: t.title,
            markdown: t.markdown,
            sha256: t.sha256,
            paragraphs: t.paragraphs,
            segments: t.segments,
            words: t.words,
            stale_targets: t.stale_targets.into_iter().map(Into::into).collect(),
        }
    }
}

/// One deterministic exported Guide section or issue `.fw.md` document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct ExportedDocWire {
    pub kind: String,
    pub guid: String,
    pub id: String,
    pub title: String,
    pub markdown: String,
    pub sha256: String,
}

impl From<ExportedDoc> for ExportedDocWire {
    fn from(d: ExportedDoc) -> Self {
        Self {
            kind: d.kind,
            guid: d.guid,
            id: d.id,
            title: d.title,
            markdown: d.markdown,
            sha256: d.sha256,
        }
    }
}

/// Whether a link was authored in prose (`silfw://`) or derived from structure or shared morphemes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum LinkOriginWire {
    Authored,
    Derived,
}

impl From<LinkOrigin> for LinkOriginWire {
    fn from(o: LinkOrigin) -> Self {
        match o {
            LinkOrigin::Authored => Self::Authored,
            LinkOrigin::Derived => Self::Derived,
        }
    }
}

/// One entry in the exported bidirectional link list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct LinkEntryWire {
    pub from: String,
    pub to: String,
    pub kind: String,
    pub origin: LinkOriginWire,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool: Option<String>,
    pub resolved: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_class: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_url: Option<String>,
}

impl From<LinkEntry> for LinkEntryWire {
    fn from(l: LinkEntry) -> Self {
        Self {
            from: l.from,
            to: l.to,
            kind: l.kind,
            origin: l.origin.into(),
            text: l.text,
            tool: l.tool,
            resolved: l.resolved,
            target_class: l.target_class,
            raw_url: l.raw_url,
        }
    }
}

/// Response for `exportFwmd`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct ExportFwmdAnswer {
    pub texts: Vec<ExportedTextWire>,
    pub missing_targets: Vec<StaleTargetWire>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guide: Option<Vec<ExportedDocWire>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub issues: Option<Vec<ExportedDocWire>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub links: Option<Vec<LinkEntryWire>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dangling_links: Option<Vec<LinkEntryWire>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub findings: Option<Vec<String>>,
}

/// The `interfaces.serveOps.exportFwmd` capability object.
pub fn describe() -> Value {
    json!({
        "version": VERSION,
        "readOnly": true,
        "request": ExportFwmdRequest::REQUEST_FIELDS,
        "kinds": ["texts", "guide", "issues", "links", "project"],
        "errors": ExportFwmdRequest::ERROR_CODES,
    })
}

/// Adapter exposing a compiled `pg-parse` morpher as a `pg_fwmd::WordParser`.
pub struct MorpherWordParser<'a> {
    pub morpher: &'a Morpher,
    pub opts: &'a ParseOptions,
    pub grammar: &'a Grammar,
    pub run_bounds: Option<RunBounds>,
    /// Optional overall request deadline so `parseMissing` stops starting new words once expired.
    pub deadline: Option<web_time::Instant>,
    /// Latched bound stop reason when a request bound interrupts `parse_word`.
    pub stop_reason: Cell<Option<StopReason>>,
}

impl WordParser for MorpherWordParser<'_> {
    fn parse_word(&self, surface: &str) -> Option<ParsedWord> {
        if self.stop_reason.get().is_some() {
            return None;
        }
        let budget = if let Some(rb) = &self.run_bounds {
            if rb
                .cancel
                .as_ref()
                .is_some_and(|flag| flag.load(Ordering::Relaxed))
            {
                self.stop_reason.set(Some(StopReason::Cancelled));
                return None;
            }
            let mut effective = rb.clone();
            if let Some(deadline) = self.deadline {
                let remaining = deadline.saturating_duration_since(web_time::Instant::now());
                if remaining.is_zero() {
                    self.stop_reason.set(Some(StopReason::Deadline));
                    return None;
                }
                effective.timeout = Some(effective.timeout.map_or(remaining, |t| t.min(remaining)));
            }
            Some(self.morpher.bounded_word_budget(&effective))
        } else {
            None
        };
        let run = match budget.as_ref() {
            Some(b) => ParseRun::default().budget(b),
            None => ParseRun::default(),
        };
        let (outcome, _) = self.morpher.parse_word_run(surface, self.opts, &run);
        let stops = outcome.stop_reasons();
        if stops.timed_out || stops.word_mem_capped || stops.capture_capped || stops.capped {
            let cancelled = self
                .run_bounds
                .as_ref()
                .and_then(|rb| rb.cancel.as_ref())
                .is_some_and(|flag| flag.load(Ordering::Relaxed));
            self.stop_reason.set(Some(StopReason::of_budget(
                cancelled,
                stops.timed_out,
                stops.word_mem_capped || stops.capture_capped,
            )));
            return None;
        }
        if stops.invalid_shape {
            return None;
        }
        let first = outcome.structured.first()?;
        let occurrences = project_parse_analysis_occurrences(first, self.grammar).ok()?;
        let morphs = occurrences
            .into_iter()
            .map(|m| ParsedMorph {
                form: m.guessed_string.unwrap_or_default(),
                lemma: None,
                gloss: None,
                pos: None,
                allomorph_guid: m.form,
                msa_guid: m.msa,
                sense_guid: None,
            })
            .collect();
        Some(ParsedWord {
            morphs,
            word_gloss: None,
            word_pos: None,
            analysis_guid: None,
        })
    }
}

fn bound_stop_error(reason: StopReason) -> ErrorBody {
    let message = match reason {
        StopReason::Cancelled => "exportFwmd cancelled",
        StopReason::Deadline => "exportFwmd stopped: deadline reached",
        StopReason::MemoryLimit => "exportFwmd stopped: memory limit reached",
        _ => "exportFwmd stopped: work limit reached",
    };
    ErrorBody::new(ErrorCode::Internal, message).with_field("reason", reason.code())
}

/// Combined output of exporting Guide sections, open issues, links, and optionally interlinear texts.
pub struct ProjectExportBundle {
    pub exported: ProjectExport,
    pub text_export: Option<ExportResult>,
    pub findings: Vec<String>,
}

fn convert_to_export_source(parsed: &GuideAndIssues) -> ExportSource {
    ExportSource {
        project_name: parsed.project_name.clone(),
        default_analysis_ws: parsed.default_analysis_ws.clone(),
        default_vernacular_ws: parsed.default_vernacular_ws.clone(),
        known_objects: parsed.known_objects.clone(),
        guide_records: parsed
            .guide_records
            .iter()
            .map(|rec| GuideSection {
                guid: rec.guid.clone(),
                abbreviation: rec.abbreviation.clone(),
                title: rec.title.clone(),
                description: rec.description.clone(),
                parent_guid: rec.parent_guid.clone(),
                position: rec.position,
                discussion: convert_paragraphs(&rec.discussion),
            })
            .collect(),
        open_issues: parsed
            .open_issues
            .iter()
            .map(|issue| IssueEntry {
                guid: issue.guid.clone(),
                number: issue.number,
                raw_number: issue.raw_number.clone(),
                title: issue.title.clone(),
                status: issue.status.clone(),
                parent_guid: issue.parent_guid.clone(),
                raw_parent: issue.raw_parent.clone(),
                position: issue.position,
                data: issue.data.clone(),
                description: convert_paragraphs(&issue.description),
                discussion: convert_paragraphs(&issue.discussion),
                further_questions: convert_paragraphs(&issue.further_questions),
            })
            .collect(),
    }
}

fn convert_paragraphs(paragraphs: &[guide::RichParagraph]) -> Vec<RichParagraph> {
    paragraphs
        .iter()
        .map(|para| RichParagraph {
            style: para.style.clone(),
            default_ws: para.default_ws.clone(),
            runs: para
                .runs
                .iter()
                .map(|run| RichRun {
                    text: run.text.clone(),
                    ws: run.ws.clone(),
                    bold: run.bold,
                    italic: run.italic,
                    named_style: run.named_style.clone(),
                    silfw_link: run.silfw_link.as_ref().map(|link| SilfwRef {
                        raw_url: link.raw_url.clone(),
                        target_guid: link.target_guid.clone(),
                        tool: link.tool.clone(),
                        database: link.database.clone(),
                    }),
                })
                .collect(),
        })
        .collect()
}

fn merge_guide_child_dangling(parsed: &GuideAndIssues, exported: &mut ProjectExport) {
    let mut added = false;
    for dangling in &parsed.dangling_links {
        if dangling.kind != "guide-child" {
            continue;
        }
        let target_class = parsed.known_objects.get(&dangling.target_guid).cloned();
        exported.links.push(LinkEntry {
            from: dangling.from_guid.clone(),
            to: dangling.target_guid.clone(),
            kind: dangling.kind.clone(),
            origin: LinkOrigin::Derived,
            text: dangling.text.clone(),
            tool: dangling.tool.clone(),
            resolved: false,
            target_class,
            raw_url: dangling.raw_url.clone(),
        });
        added = true;
    }
    if added {
        exported.links.sort();
        exported.links.dedup();
        exported.dangling_links = exported
            .links
            .iter()
            .filter(|link| !link.resolved)
            .cloned()
            .collect();
    }
}

fn validate_docs(docs: &[ExportedDoc]) -> Result<(), String> {
    for doc in docs {
        let errs = export::validate_fwmd_document(&doc.markdown);
        if let Some(first) = errs.first() {
            return Err(format!(
                "exported {} document {} failed validation at line {} ({}): {}",
                doc.kind, doc.guid, first.line, first.code, first.message
            ));
        }
    }
    Ok(())
}

/// Reads Guide sections, open issues, links, and (for `"links"` / `"project"`) interlinear texts from a `.fwdata` or `.fwbackup` file.
pub fn export_project_from_path(
    path: &Path,
    kind: &str,
    project_name: Option<String>,
) -> Result<ProjectExportBundle, ErrorBody> {
    if !matches!(kind, "guide" | "issues" | "links" | "project") {
        return Err(ErrorBody::new(
            ErrorCode::BadRequest,
            format!("unsupported exportFwmd kind {kind:?}"),
        ));
    }
    let parsed = guide::read_guide_and_issues_from_path(path)
        .map_err(|e| ErrorBody::new(ErrorCode::BadRequest, e.to_string()))?;
    let source = convert_to_export_source(&parsed);
    let mut exported = export::export_project(&source);
    merge_guide_child_dangling(&parsed, &mut exported);
    let text_export = if matches!(kind, "links" | "project") {
        let options = ExportOptions {
            project_name,
            ..ExportOptions::default()
        };
        let (res, text_links) = pg_fwmd::export_texts_and_links_from_path(path, &options, None)
            .map_err(|e| ErrorBody::new(ErrorCode::BadRequest, e.to_string()))?;
        pg_fwmd::merge_text_links(&mut exported, &text_links, &parsed.known_objects);
        Some(res)
    } else {
        None
    };
    let validation = match kind {
        "guide" => validate_docs(&exported.guide),
        "issues" => validate_docs(&exported.issues),
        "links" => Ok(()),
        "project" => validate_docs(&exported.guide).and_then(|()| validate_docs(&exported.issues)),
        _ => Ok(()),
    };
    validation.map_err(|msg| ErrorBody::new(ErrorCode::Internal, msg))?;
    Ok(ProjectExportBundle {
        exported,
        text_export,
        findings: parsed.findings,
    })
}

pub(crate) fn run_slot(
    session: &Session,
    slot_idx: usize,
    request: &ExportFwmdRequest,
    bounds: &Bounds,
) -> Result<ExportFwmdAnswer, ErrorBody> {
    let runtime = &session.grammars[slot_idx];
    let Some(path) = &runtime.project_path else {
        return Err(ErrorBody::new(
            ErrorCode::BadRequest,
            "exportFwmd requires a session loaded from a FieldWorks .fwdata or .fwbackup project",
        ));
    };
    if bounds.is_cancelled() {
        return Err(bound_stop_error(StopReason::Cancelled));
    }
    let kind = request.kind.as_deref().unwrap_or("texts");
    if kind != "texts" {
        let bundle =
            export_project_from_path(path, kind, runtime.report.metadata.project_name.clone())?;
        if bounds.is_cancelled() {
            return Err(bound_stop_error(StopReason::Cancelled));
        }
        let (texts, missing_targets) = match bundle.text_export {
            Some(res) if kind == "project" => (
                res.texts.into_iter().map(Into::into).collect(),
                res.missing_targets.into_iter().map(Into::into).collect(),
            ),
            _ => (Vec::new(), Vec::new()),
        };
        let guide = matches!(kind, "guide" | "project")
            .then(|| bundle.exported.guide.into_iter().map(Into::into).collect());
        let issues = matches!(kind, "issues" | "project")
            .then(|| bundle.exported.issues.into_iter().map(Into::into).collect());
        let links = bundle.exported.links.into_iter().map(Into::into).collect();
        let dangling_links = bundle
            .exported
            .dangling_links
            .into_iter()
            .map(Into::into)
            .collect();
        return Ok(ExportFwmdAnswer {
            texts,
            missing_targets,
            guide,
            issues,
            links: Some(links),
            dangling_links: Some(dangling_links),
            findings: Some(bundle.findings),
        });
    }
    let options = ExportOptions {
        text_guids: request.text_guids.clone().unwrap_or_default(),
        parse_missing: request.parse_missing.unwrap_or(false),
        project_name: runtime.report.metadata.project_name.clone(),
    };
    let (exported, stop_reason) = if options.parse_missing {
        let rb = bounds.run_bounds();
        let deadline = rb
            .timeout
            .and_then(|t| web_time::Instant::now().checked_add(t));
        let parser_storage = MorpherWordParser {
            morpher: runtime.grammar_morpher(),
            opts: &runtime.opts,
            grammar: &runtime.grammar,
            run_bounds: Some(rb),
            deadline,
            stop_reason: Cell::new(None),
        };
        let exported = export_texts_from_path(path, &options, Some(&parser_storage))
            .map_err(|e| ErrorBody::new(ErrorCode::BadRequest, e.to_string()))?;
        (exported, parser_storage.stop_reason.get())
    } else {
        let exported = export_texts_from_path(path, &options, None)
            .map_err(|e| ErrorBody::new(ErrorCode::BadRequest, e.to_string()))?;
        (exported, None)
    };
    if bounds.is_cancelled() {
        return Err(bound_stop_error(StopReason::Cancelled));
    }
    if let Some(reason) = stop_reason {
        return Err(bound_stop_error(reason));
    }
    Ok(ExportFwmdAnswer {
        texts: exported.texts.into_iter().map(Into::into).collect(),
        missing_targets: exported
            .missing_targets
            .into_iter()
            .map(Into::into)
            .collect(),
        guide: None,
        issues: None,
        links: None,
        dangling_links: None,
        findings: None,
    })
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use pg_parse::EngineConfig;
    use serde_json::json;

    use crate::{CallCtx, CancelToken, GrammarSource, LoadReport, Request, Session};

    const ROOTS: &str = include_str!("../../tests/data/screen-guess-roots-grammar.xml");

    fn ask(session: &Session, fields: serde_json::Value) -> serde_json::Value {
        let mut line = fields;
        line["id"] = json!("fwmd-1");
        line["op"] = json!("exportFwmd");
        let response = match Request::from_value(line) {
            Ok(req) => crate::handle(
                session,
                req,
                &CallCtx {
                    cancel: &CancelToken::new(),
                    marks: None,
                },
            ),
            Err(err) => *err,
        };
        serde_json::to_value(response).unwrap()
    }

    fn base_session() -> Session {
        let grammar = Arc::new(pg_grammar::load(ROOTS).expect("fixture grammar loads"));
        Session::open(
            grammar,
            GrammarSource {
                semantic_hash: "ab".repeat(32),
                writing_system_digest: None,
            },
            EngineConfig::cli(),
            LoadReport::default(),
        )
    }

    #[test]
    fn refuses_session_without_fieldworks_project_path() {
        let session = base_session();
        let reply = ask(&session, json!({}));
        assert_eq!(reply["type"], "error");
        assert_eq!(reply["code"], "bad_request");
        assert!(reply["message"].as_str().unwrap().contains(".fwdata"));
    }

    #[test]
    fn refuses_unsupported_kind() {
        let session = base_session();
        let reply = ask(&session, json!({ "kind": "bogus" }));
        assert_eq!(reply["type"], "error");
        assert_eq!(reply["code"], "bad_request");
        let msg = reply["message"].as_str().unwrap();
        for kind in ["texts", "guide", "issues", "links", "project"] {
            assert!(msg.contains(kind), "{msg}");
        }
    }

    #[test]
    fn refuses_text_guids_and_parse_missing_for_non_texts_kinds() {
        let session = base_session();
        for kind in ["guide", "issues", "links", "project"] {
            let reply = ask(
                &session,
                json!({ "kind": kind, "textGuids": ["10000000-0000-0000-0000-000000000001"] }),
            );
            assert_eq!(reply["type"], "error", "{reply}");
            assert_eq!(reply["code"], "bad_request", "{reply}");
            assert!(
                reply["message"].as_str().unwrap().contains("textGuids"),
                "{reply}"
            );

            let reply = ask(&session, json!({ "kind": kind, "parseMissing": true }));
            assert_eq!(reply["type"], "error", "{reply}");
            assert_eq!(reply["code"], "bad_request", "{reply}");
            assert!(
                reply["message"].as_str().unwrap().contains("parseMissing"),
                "{reply}"
            );
        }
    }

    #[test]
    fn refuses_non_texts_kind_without_fieldworks_project_path() {
        let session = base_session();
        for kind in ["guide", "issues", "links", "project"] {
            let reply = ask(&session, json!({ "kind": kind }));
            assert_eq!(reply["type"], "error", "{reply}");
            assert_eq!(reply["code"], "bad_request", "{reply}");
            assert!(
                reply["message"].as_str().unwrap().contains(".fwdata"),
                "{reply}"
            );
        }
    }

    #[test]
    fn refuses_unreadable_fwdata_source_for_project_kind() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("does-not-exist.fwdata");
        let session = base_session().with_project_path(0, missing);
        let reply = ask(&session, json!({ "kind": "project" }));
        assert_eq!(reply["type"], "error", "{reply}");
        assert_eq!(reply["code"], "bad_request", "{reply}");
    }

    #[test]
    fn non_texts_kind_returns_cancelled_error_when_cancel_token_is_set() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("demo.fwdata");
        std::fs::write(&path, full_project_fwdata()).unwrap();
        let session = base_session().with_project_path(0, path);
        let cancel = CancelToken::new();
        cancel.cancel();
        let req = Request::from_value(json!({
            "id": "fwmd-cancel-project",
            "op": "exportFwmd",
            "kind": "project",
        }))
        .unwrap();
        let reply = serde_json::to_value(crate::handle(
            &session,
            req,
            &CallCtx {
                cancel: &cancel,
                marks: None,
            },
        ))
        .unwrap();
        assert_eq!(reply["type"], "error", "{reply}");
        assert_eq!(reply["reason"], "cancelled", "{reply}");
    }

    fn full_project_fwdata() -> &'static str {
        r#"<?xml version="1.0" encoding="utf-8"?>
<languageproject version="7000072">
  <rt class="LangProject" guid="00000000-0000-4000-8000-000000000001">
    <CurVernWss><Uni>qaa</Uni></CurVernWss>
    <CurAnalysisWss><Uni>en</Uni></CurAnalysisWss>
    <ResearchNotebook><objsur guid="00000000-0000-4000-8000-000000000002" t="o" /></ResearchNotebook>
    <Texts><objsur guid="10000000-0000-4000-8000-000000000030" t="o" /></Texts>
  </rt>
  <rt class="CmPossibilityList" guid="00000000-0000-4000-8000-000000000003">
    <Name><AUni ws="en">Grammar Guide</AUni></Name>
    <Possibilities><objsur guid="10000000-0000-4000-8000-000000000010" t="o" /></Possibilities>
  </rt>
  <rt class="CmPossibility" guid="10000000-0000-4000-8000-000000000010" ownerguid="00000000-0000-4000-8000-000000000003">
    <Abbreviation><AUni ws="en">GDR-1</AUni></Abbreviation>
    <Name><AUni ws="en">Stems</AUni></Name>
    <SubPossibilities><objsur guid="99999999-9999-4000-8000-000000000099" t="o" /></SubPossibilities>
    <Discussion><objsur guid="10000000-0000-4000-8000-000000000012" t="o" /></Discussion>
  </rt>
  <rt class="StText" guid="10000000-0000-4000-8000-000000000012">
    <Paragraphs><objsur guid="10000000-0000-4000-8000-000000000011" t="o" /></Paragraphs>
  </rt>
  <rt class="StTxtPara" guid="10000000-0000-4000-8000-000000000011">
    <StyleRules><Prop namedStyle="Normal" /></StyleRules>
    <Contents><Str><Run ws="en" externalLink="silfw://localhost/link?database=demo&amp;guid=21000000-0000-4000-8000-000000000001">Stem entry</Run></Str></Contents>
  </rt>
  <rt class="RnResearchNbk" guid="00000000-0000-4000-8000-000000000002">
    <Records><objsur guid="30000000-0000-4000-8000-000000000010" t="o" /></Records>
  </rt>
  <rt class="RnGenericRec" guid="30000000-0000-4000-8000-000000000010" ownerguid="00000000-0000-4000-8000-000000000002">
    <Title><Str><Run ws="en">Check stem link</Run></Str></Title>
    <Custom name="MotifIssueNumber"><Str><Run ws="en">7</Run></Str></Custom>
    <Custom name="MotifIssueStatus"><Str><Run ws="en">open</Run></Str></Custom>
    <Discussion><objsur guid="30000000-0000-4000-8000-000000000012" t="o" /></Discussion>
  </rt>
  <rt class="StText" guid="30000000-0000-4000-8000-000000000012">
    <Paragraphs><objsur guid="30000000-0000-4000-8000-000000000014" t="o" /></Paragraphs>
  </rt>
  <rt class="StTxtPara" guid="30000000-0000-4000-8000-000000000014">
    <StyleRules><Prop namedStyle="Normal" /></StyleRules>
    <Contents><Str><Run ws="en" externalLink="silfw://localhost/link?database=demo&amp;guid=88888888-8888-4000-8000-000000000088">Broken ref</Run></Str></Contents>
  </rt>
  <rt class="MoMorphType" guid="d7f713e8-e8cf-11d3-9764-00c04f186933">
    <Name><AUni ws="en">stem</AUni></Name>
  </rt>
  <rt class="PartOfSpeech" guid="20000000-0000-4000-8000-000000000001">
    <Abbreviation><AUni ws="en">N</AUni></Abbreviation>
  </rt>
  <rt class="LexEntry" guid="21000000-0000-4000-8000-000000000001">
    <CitationForm><AUni ws="qaa">kato</AUni></CitationForm>
    <LexemeForm><objsur guid="30000000-0000-4000-8000-000000000001" t="o" /></LexemeForm>
    <MorphoSyntaxAnalyses><objsur guid="40000000-0000-4000-8000-000000000001" t="o" /></MorphoSyntaxAnalyses>
    <Senses><objsur guid="50000000-0000-4000-8000-000000000001" t="o" /></Senses>
  </rt>
  <rt class="MoStemAllomorph" guid="30000000-0000-4000-8000-000000000001" ownerguid="21000000-0000-4000-8000-000000000001">
    <Form><AUni ws="qaa">kato</AUni></Form>
    <MorphType><objsur guid="d7f713e8-e8cf-11d3-9764-00c04f186933" t="r" /></MorphType>
  </rt>
  <rt class="MoStemMsa" guid="40000000-0000-4000-8000-000000000001" ownerguid="21000000-0000-4000-8000-000000000001">
    <PartOfSpeech><objsur guid="20000000-0000-4000-8000-000000000001" t="r" /></PartOfSpeech>
  </rt>
  <rt class="LexSense" guid="50000000-0000-4000-8000-000000000001" ownerguid="21000000-0000-4000-8000-000000000001">
    <Gloss><AUni ws="en">cat</AUni></Gloss>
    <MorphoSyntaxAnalysis><objsur guid="40000000-0000-4000-8000-000000000001" t="r" /></MorphoSyntaxAnalysis>
  </rt>
  <rt class="WfiWordform" guid="70000000-0000-4000-8000-000000000001">
    <Form><AUni ws="qaa">kato</AUni></Form>
    <Analyses><objsur guid="71000000-0000-4000-8000-000000000001" t="o" /></Analyses>
  </rt>
  <rt class="WfiAnalysis" guid="71000000-0000-4000-8000-000000000001" ownerguid="70000000-0000-4000-8000-000000000001">
    <MorphBundles><objsur guid="72000000-0000-4000-8000-000000000001" t="o" /></MorphBundles>
  </rt>
  <rt class="WfiMorphBundle" guid="72000000-0000-4000-8000-000000000001" ownerguid="71000000-0000-4000-8000-000000000001">
    <Morph><objsur guid="30000000-0000-4000-8000-000000000001" t="r" /></Morph>
    <Msa><objsur guid="40000000-0000-4000-8000-000000000001" t="r" /></Msa>
    <Sense><objsur guid="50000000-0000-4000-8000-000000000001" t="r" /></Sense>
  </rt>
  <rt class="Text" guid="10000000-0000-4000-8000-000000000030">
    <Name><AUni ws="en">Story</AUni></Name>
    <Contents><objsur guid="80000000-0000-4000-8000-000000000001" t="o" /></Contents>
  </rt>
  <rt class="StText" guid="80000000-0000-4000-8000-000000000001">
    <Paragraphs><objsur guid="81000000-0000-4000-8000-000000000001" t="o" /></Paragraphs>
  </rt>
  <rt class="StTxtPara" guid="81000000-0000-4000-8000-000000000001">
    <Contents><Str><Run ws="qaa">kato</Run></Str></Contents>
    <Segments><objsur guid="82000000-0000-4000-8000-000000000001" t="o" /></Segments>
  </rt>
  <rt class="Segment" guid="82000000-0000-4000-8000-000000000001">
    <Analyses><objsur guid="71000000-0000-4000-8000-000000000001" t="r" /></Analyses>
  </rt>
</languageproject>
"#
    }

    #[test]
    fn exports_guide_issues_links_and_project_with_dangling_links_and_findings() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("demo.fwdata");
        std::fs::write(&path, full_project_fwdata()).unwrap();
        let session = base_session().with_project_path(0, path);

        let texts_reply = ask(&session, json!({ "kind": "texts" }));
        assert_eq!(texts_reply["type"], "result", "{texts_reply}");
        for omitted in ["guide", "issues", "links", "danglingLinks", "findings"] {
            assert!(
                texts_reply.get(omitted).is_none(),
                "texts reply must omit {omitted}: {texts_reply}"
            );
        }

        let guide_reply = ask(&session, json!({ "kind": "guide" }));
        assert_eq!(guide_reply["type"], "result", "{guide_reply}");
        assert_eq!(guide_reply["texts"].as_array().unwrap().len(), 0);
        assert_eq!(guide_reply["guide"].as_array().unwrap().len(), 1);
        assert!(guide_reply.get("issues").is_none());
        let guide_dangling = guide_reply["danglingLinks"].as_array().unwrap();
        assert!(
            guide_dangling.iter().any(|l| {
                l["kind"] == "guide-child" && l["to"] == "99999999-9999-4000-8000-000000000099"
            }),
            "{guide_dangling:?}"
        );
        assert!(guide_reply["findings"].is_array());

        let issues_reply = ask(&session, json!({ "kind": "issues" }));
        assert_eq!(issues_reply["type"], "result", "{issues_reply}");
        assert_eq!(issues_reply["texts"].as_array().unwrap().len(), 0);
        assert!(issues_reply.get("guide").is_none());
        assert_eq!(issues_reply["issues"].as_array().unwrap().len(), 1);
        let issues_dangling = issues_reply["danglingLinks"].as_array().unwrap();
        assert!(
            issues_dangling.iter().any(|l| {
                l["kind"] == "silfw"
                    && l["origin"] == "authored"
                    && l["to"] == "88888888-8888-4000-8000-000000000088"
            }),
            "{issues_dangling:?}"
        );

        let links_reply = ask(&session, json!({ "kind": "links" }));
        assert_eq!(links_reply["type"], "result", "{links_reply}");
        assert_eq!(links_reply["texts"].as_array().unwrap().len(), 0);
        assert!(links_reply.get("guide").is_none());
        assert!(links_reply.get("issues").is_none());
        let links = links_reply["links"].as_array().unwrap();
        assert!(
            links.iter().any(|l| {
                l["kind"] == "shared-morpheme"
                    && l["origin"] == "derived"
                    && l["from"] == "71000000-0000-4000-8000-000000000001"
                    && l["to"] == "10000000-0000-4000-8000-000000000010"
            }),
            "{links:?}"
        );

        let project_reply = ask(&session, json!({ "kind": "project" }));
        assert_eq!(project_reply["type"], "result", "{project_reply}");
        assert_eq!(project_reply["texts"].as_array().unwrap().len(), 1);
        assert_eq!(project_reply["guide"].as_array().unwrap().len(), 1);
        assert_eq!(project_reply["issues"].as_array().unwrap().len(), 1);
        assert_eq!(project_reply["links"], links_reply["links"]);
        assert_eq!(project_reply["danglingLinks"], links_reply["danglingLinks"]);
        assert_eq!(project_reply["findings"], links_reply["findings"]);
        assert!(project_reply["missingTargets"].is_array());
    }

    fn sample_fwdata(word: &str) -> String {
        format!(
            r#"<?xml version="1.0" encoding="utf-8"?>
<languageproject version="7000072">
  <rt class="LangProject" guid="00000000-0000-0000-0000-000000000001">
    <CurVernWss><Uni>qaa</Uni></CurVernWss>
    <CurAnalysisWss><Uni>en</Uni></CurAnalysisWss>
    <Texts><objsur guid="10000000-0000-0000-0000-000000000001" t="o" /></Texts>
  </rt>
  <rt class="MoMorphType" guid="d7f713e8-e8cf-11d3-9764-00c04f186933">
    <Name><AUni ws="en">stem</AUni></Name>
  </rt>
  <rt class="PartOfSpeech" guid="20000000-0000-0000-0000-000000000001">
    <Abbreviation><AUni ws="en">N</AUni></Abbreviation>
  </rt>
  <rt class="LexEntry" guid="21000000-0000-0000-0000-000000000001">
    <CitationForm><AUni ws="qaa">{word}</AUni></CitationForm>
    <LexemeForm><objsur guid="30000000-0000-0000-0000-000000000001" t="o" /></LexemeForm>
    <MorphoSyntaxAnalyses><objsur guid="40000000-0000-0000-0000-000000000001" t="o" /></MorphoSyntaxAnalyses>
    <Senses><objsur guid="50000000-0000-0000-0000-000000000001" t="o" /></Senses>
  </rt>
  <rt class="MoStemAllomorph" guid="30000000-0000-0000-0000-000000000001" ownerguid="21000000-0000-0000-0000-000000000001">
    <Form><AUni ws="qaa">{word}</AUni></Form>
    <MorphType><objsur guid="d7f713e8-e8cf-11d3-9764-00c04f186933" t="r" /></MorphType>
  </rt>
  <rt class="MoStemMsa" guid="40000000-0000-0000-0000-000000000001" ownerguid="21000000-0000-0000-0000-000000000001">
    <PartOfSpeech><objsur guid="20000000-0000-0000-0000-000000000001" t="r" /></PartOfSpeech>
  </rt>
  <rt class="LexSense" guid="50000000-0000-0000-0000-000000000001" ownerguid="21000000-0000-0000-0000-000000000001">
    <Gloss><AUni ws="en">cat</AUni></Gloss>
    <MorphoSyntaxAnalysis><objsur guid="40000000-0000-0000-0000-000000000001" t="r" /></MorphoSyntaxAnalysis>
  </rt>
  <rt class="WfiWordform" guid="70000000-0000-0000-0000-000000000001">
    <Form><AUni ws="qaa">{word}</AUni></Form>
  </rt>
  <rt class="Text" guid="10000000-0000-0000-0000-000000000001">
    <Name><AUni ws="en">Sample</AUni></Name>
    <Contents><objsur guid="80000000-0000-0000-0000-000000000001" t="o" /></Contents>
  </rt>
  <rt class="StText" guid="80000000-0000-0000-0000-000000000001">
    <Paragraphs><objsur guid="81000000-0000-0000-0000-000000000001" t="o" /></Paragraphs>
  </rt>
  <rt class="StTxtPara" guid="81000000-0000-0000-0000-000000000001">
    <Contents><Str><Run ws="qaa">{word}</Run></Str></Contents>
    <Segments><objsur guid="82000000-0000-0000-0000-000000000001" t="o" /></Segments>
  </rt>
  <rt class="Segment" guid="82000000-0000-0000-0000-000000000001">
    <Analyses><objsur guid="70000000-0000-0000-0000-000000000001" t="r" /></Analyses>
  </rt>
</languageproject>
"#
        )
    }

    fn session_with_source_guids() -> Session {
        let mut grammar = pg_grammar::load(ROOTS).expect("fixture grammar loads");
        for morpheme in &mut grammar.morphemes {
            morpheme.source_msa_guid = Some("40000000-0000-0000-0000-000000000001".into());
        }
        for source in &mut grammar.allomorph_sources {
            source.form_guids = vec![Some("30000000-0000-0000-0000-000000000001".into())];
        }
        Session::open(
            Arc::new(grammar),
            GrammarSource {
                semantic_hash: "ab".repeat(32),
                writing_system_digest: None,
            },
            EngineConfig::cli(),
            LoadReport::default(),
        )
    }

    #[test]
    fn refuses_blank_or_unsafe_text_guids() {
        let session = base_session();
        for bad in [json!(["   "]), json!([""]), json!(["../escape"])] {
            let reply = ask(&session, json!({ "textGuids": bad }));
            assert_eq!(reply["type"], "error", "{reply}");
            assert_eq!(reply["code"], "bad_request", "{reply}");
            assert!(
                reply["message"].as_str().unwrap().contains("textGuids"),
                "{reply}"
            );
        }
    }

    #[test]
    fn exports_texts_on_demand_from_project_path() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("demo.fwdata");
        std::fs::write(&path, sample_fwdata("kat")).unwrap();
        let session = session_with_source_guids().with_project_path(0, path);
        let reply = ask(&session, json!({ "kind": "texts", "parseMissing": true }));
        assert_eq!(reply["type"], "result", "{reply}");
        assert_eq!(reply["op"], "exportFwmd");
        let texts = reply["texts"].as_array().unwrap();
        assert_eq!(texts.len(), 1);
        assert_eq!(texts[0]["title"], "Sample");
        assert_eq!(texts[0]["words"], 1);
        let md = texts[0]["markdown"].as_str().unwrap();
        assert!(md.contains("\\tx-qaa  kat"), "{md}");
        assert!(md.contains("\\ap  parser"), "{md}");
        assert!(md.contains("\\mb-qaa  kat"), "{md}");
        assert!(
            md.contains("\\am  30000000-0000-0000-0000-000000000001"),
            "{md}"
        );
        assert!(
            md.contains("\\ms  40000000-0000-0000-0000-000000000001"),
            "{md}"
        );
        assert!(texts[0]["sha256"].as_str().unwrap().len() == 64);
        assert!(reply["missingTargets"].as_array().unwrap().is_empty());
    }

    #[test]
    fn parse_missing_returns_deadline_error_when_deadline_is_passed() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("demo.fwdata");
        std::fs::write(&path, sample_fwdata("kat")).unwrap();
        let session = session_with_source_guids().with_project_path(0, path);
        let reply = crate::bounds::with_deadline_passed(|| {
            ask(
                &session,
                json!({ "kind": "texts", "parseMissing": true, "wordTimeoutMs": 1000 }),
            )
        });
        assert_eq!(reply["type"], "error", "{reply}");
        assert_eq!(reply["reason"], "deadline", "{reply}");
    }

    #[test]
    fn returns_cancelled_error_even_when_parse_missing_is_false() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("demo.fwdata");
        std::fs::write(&path, sample_fwdata("kat")).unwrap();
        let session = base_session().with_project_path(0, path);
        let cancel = CancelToken::new();
        cancel.cancel();
        let req = Request::from_value(json!({
            "id": "fwmd-cancel-no-parse",
            "op": "exportFwmd",
            "parseMissing": false,
        }))
        .unwrap();
        let reply = serde_json::to_value(crate::handle(
            &session,
            req,
            &CallCtx {
                cancel: &cancel,
                marks: None,
            },
        ))
        .unwrap();
        assert_eq!(reply["type"], "error", "{reply}");
        assert_eq!(reply["reason"], "cancelled", "{reply}");
    }

    #[test]
    fn parse_missing_returns_cancelled_error_when_cancel_token_is_set() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("demo.fwdata");
        std::fs::write(&path, sample_fwdata("kat")).unwrap();
        let session = base_session().with_project_path(0, path);
        let cancel = CancelToken::new();
        cancel.cancel();
        let req = Request::from_value(json!({
            "id": "fwmd-cancel",
            "op": "exportFwmd",
            "parseMissing": true,
        }))
        .unwrap();
        let reply = serde_json::to_value(crate::handle(
            &session,
            req,
            &CallCtx {
                cancel: &cancel,
                marks: None,
            },
        ))
        .unwrap();
        assert_eq!(reply["type"], "error", "{reply}");
        assert_eq!(reply["reason"], "cancelled", "{reply}");
    }

    #[test]
    fn parse_word_preserves_repeated_affix_occurrences() {
        use std::cell::Cell;

        use pg_fwmd::WordParser;
        use pg_grammar::model::{AllomorphOwner, MorphRuleDef, MorphemeOwner};
        use pg_parse::ParseOptions;

        const XML: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language>
    <Name>RepeatAffixFwmd</Name>
    <PartsOfSpeech><PartOfSpeech id="posV"><Name>V</Name></PartOfSpeech></PartsOfSpeech>
    <CharacterDefinitionTable id="t1">
      <Name>Main</Name>
      <SegmentDefinitions>
        <SegmentDefinition id="cK"><Representations><Representation>k</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cA"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cT"><Representations><Representation>t</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cI"><Representations><Representation>i</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cS"><Representations><Representation>s</Representation></Representations></SegmentDefinition>
      </SegmentDefinitions>
    </CharacterDefinitionTable>
    <NaturalClasses>
      <FeatureNaturalClass id="ncAny"><Name>Any</Name></FeatureNaturalClass>
    </NaturalClasses>
    <Strata>
      <Stratum characterDefinitionTable="t1" morphologicalRuleOrder="unordered" morphologicalRules="mrCaus">
        <Name>Main</Name>
        <MorphologicalRuleDefinitions>
          <MorphologicalRule id="mrCaus" multipleApplication="2" requiredPartsOfSpeech="posV" outputPartOfSpeech="posV">
            <Name>caus</Name>
            <MorphemeId>CAUS</MorphemeId>
            <MorphologicalSubrules>
              <MorphologicalSubrule id="sCaus">
                <MorphologicalInput><PhoneticSequence id="st"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
                <MorphologicalOutput><CopyFromInput index="st" /><InsertSegments><PhoneticShape>is</PhoneticShape></InsertSegments></MorphologicalOutput>
              </MorphologicalSubrule>
            </MorphologicalSubrules>
          </MorphologicalRule>
        </MorphologicalRuleDefinitions>
        <LexicalEntries>
          <LexicalEntry id="eRoot" partOfSpeech="posV">
            <MorphemeId>KAT</MorphemeId>
            <Allomorphs><Allomorph id="aRoot"><PhoneticShape>kat</PhoneticShape></Allomorph></Allomorphs>
          </LexicalEntry>
        </LexicalEntries>
      </Stratum>
    </Strata>
  </Language>
</HermitCrabInput>"#;
        const ROOT_FORM: &str = "30000000-0000-0000-0000-000000000001";
        const ROOT_MSA: &str = "40000000-0000-0000-0000-000000000001";
        const CAUS_FORM: &str = "30000000-0000-0000-0000-000000000002";
        const CAUS_MSA: &str = "40000000-0000-0000-0000-000000000002";

        let mut grammar = pg_grammar::load(XML).expect("repeat-affix grammar loads");
        for info in &mut grammar.morphemes {
            let key = info.morph_id.as_deref().unwrap_or(info.xml_key.as_str());
            let (entry_guid, msa_guid) = if key == "CAUS" || key == "mrCaus" {
                ("21000000-0000-0000-0000-000000000002", CAUS_MSA)
            } else {
                ("21000000-0000-0000-0000-000000000001", ROOT_MSA)
            };
            info.owner = Some(MorphemeOwner {
                entry_guid: entry_guid.to_string(),
                keys_by_infl_type: false,
            });
            info.source_msa_guid = Some(msa_guid.to_string());
        }
        for (allo_idx, owner) in grammar.allomorph_owners.iter().copied().enumerate() {
            let source = &mut grammar.allomorph_sources[allo_idx];
            match owner {
                AllomorphOwner::Root(_, _) => {
                    source.form_guids = vec![Some(ROOT_FORM.to_string())];
                }
                AllomorphOwner::Affix(rule_id, _) => {
                    if matches!(
                        grammar.mrules[rule_id.0 as usize],
                        MorphRuleDef::AffixProcess(_)
                    ) {
                        source.form_guids = vec![Some(CAUS_FORM.to_string())];
                    }
                }
            }
        }
        let grammar = Arc::new(grammar);
        let morpher = EngineConfig::cli().build(Arc::clone(&grammar));
        let opts = ParseOptions::default();
        let parser = super::MorpherWordParser {
            morpher: &morpher,
            opts: &opts,
            grammar: &grammar,
            run_bounds: None,
            deadline: None,
            stop_reason: Cell::new(None),
        };
        let parsed = parser
            .parse_word("katisis")
            .expect("repeated-affix word parses");
        let forms: Vec<_> = parsed
            .morphs
            .iter()
            .map(|m| m.allomorph_guid.as_deref())
            .collect();
        assert_eq!(
            forms,
            vec![Some(ROOT_FORM), Some(CAUS_FORM), Some(CAUS_FORM)]
        );
        let msas: Vec<_> = parsed
            .morphs
            .iter()
            .map(|m| m.msa_guid.as_deref())
            .collect();
        assert_eq!(msas, vec![Some(ROOT_MSA), Some(CAUS_MSA), Some(CAUS_MSA)]);
    }
}
