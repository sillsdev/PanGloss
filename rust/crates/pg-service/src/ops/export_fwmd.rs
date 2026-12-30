//! `exportFwmd`: streams interlinear FieldWorks texts from the session's `.fwdata`/`.fwbackup` path on demand and emits deterministic `.fw.md` documents without retaining the XML DOM in memory.

use std::cell::Cell;
use std::path::PathBuf;
use std::sync::atomic::Ordering;

use pg_fwmd::{export_texts_from_path, ExportOptions, ParsedMorph, ParsedWord, WordParser};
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
    /// Records the `.fwdata` or `.fwbackup` path backing a grammar slot so `exportFwmd` can stream texts on demand.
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

/// Request for `exportFwmd`: exports interlinear texts from the session's FieldWorks project path.
#[derive(Debug, Clone, Default, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ExportFwmdRequest {
    /// Export kind; only `"texts"` is supported (default when omitted).
    #[serde(default)]
    pub kind: Option<String>,
    /// Optional FieldWorks `Text` GUID filter; when absent or empty, every text is exported.
    #[serde(default)]
    pub text_guids: Option<Vec<String>>,
    /// When true, parse unanalyzed words with the session's loaded parser and mark them `\ap parser`.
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
        if let Some(kind) = &self.kind {
            if kind != "texts" {
                return Err(format!(
                    "unsupported exportFwmd kind {kind:?}; supported kinds: \"texts\""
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

/// Response for `exportFwmd`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct ExportFwmdAnswer {
    pub texts: Vec<ExportedTextWire>,
    pub missing_targets: Vec<StaleTargetWire>,
}

/// The `interfaces.serveOps.exportFwmd` capability object.
pub fn describe() -> Value {
    json!({
        "version": VERSION,
        "readOnly": true,
        "request": ExportFwmdRequest::REQUEST_FIELDS,
        "kinds": ["texts"],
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
        let reply = ask(&session, json!({ "kind": "guide" }));
        assert_eq!(reply["type"], "error");
        assert_eq!(reply["code"], "bad_request");
        assert!(reply["message"].as_str().unwrap().contains("texts"));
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
