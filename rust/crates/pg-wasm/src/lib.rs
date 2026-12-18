//! Browser entry point for the PanGloss demo (`PanGloss-demo`, a sibling repo): a thin
//! `wasm-bindgen` wrapper over the shared service session. `call` answers every service request through
//! the same dispatcher as `pangloss serve` and the C ABI; the other methods are the supplied-lexicon and
//! class-catalog surface.
//!
#![forbid(unsafe_code)]

use pg_parse::EngineConfig;
use pg_service::{CallCtx, CancelToken, DocumentStatsLimits, Session, Sources, SpellingMarks};
use serde::Serialize;
use wasm_bindgen::prelude::*;

/// `.pgpack` load-time compatibility (ADR 0004 `required ⊆ provided` containment) -- see `pack`'s
/// own module doc. `PgPack` below is this module's wasm-bindgen-facing wrapper.
pub mod pack;

/// Call once from JS before anything else — routes Rust panics to `console.error` instead of a
/// silent abort, the only setup a `--target web` module needs beyond `init()`.
#[wasm_bindgen(start)]
pub fn start() {
    console_error_panic_hook::set_once();
}

/// A loaded grammar session, so
/// JS makes one object per grammar and calls `PanGlossGrammar::call` on it repeatedly.
#[wasm_bindgen]
pub struct PanGlossGrammar {
    session: Session,
    /// The spelling marks given by `withSources`; they ride every `call` and stay out of the session, as on the C ABI's service handle.
    marks: SpellingMarks,
}

thread_local! {
    /// The `onPartial` function of the call now running on this thread; the sink the core is given holds no JS value, so it is `Send + Sync`.
    static ON_PARTIAL: std::cell::RefCell<Option<js_sys::Function>> = const { std::cell::RefCell::new(None) };
}

#[wasm_bindgen]
impl PanGlossGrammar {
    /// `xml` is a HermitCrab grammar document (`<HermitCrabInput>...`, e.g. the output of
    /// FieldWorks' `GenerateHCConfig.exe`, or `pg_grammar`'s own test fixtures).
    #[wasm_bindgen(constructor)]
    pub fn new(xml: &str) -> Result<PanGlossGrammar, JsValue> {
        Self::with_policy(xml, EngineConfig::browser())
    }

    /// `new` with no attempt or work limit, for a deployed grammar the host trusts: a pathological
    /// word runs until it finishes and blocks the calling thread, so run this off the UI thread.
    #[wasm_bindgen(js_name = withoutWorkLimits)]
    pub fn without_work_limits(xml: &str) -> Result<PanGlossGrammar, JsValue> {
        Self::with_policy(xml, EngineConfig::without_limits())
    }

    /// Construct with a counted per-word memory ceiling in MiB; zero is unbounded.
    #[wasm_bindgen(js_name = withWordMemCapMib)]
    pub fn with_word_mem_cap(xml: &str, mib: u32) -> Result<PanGlossGrammar, JsValue> {
        let word_mem_cap = if mib == 0 {
            None
        } else {
            Some(
                (mib as usize)
                    .checked_mul(1024 * 1024)
                    .ok_or_else(|| JsValue::from_str("word memory cap exceeds address space"))?,
            )
        };
        let policy = EngineConfig::browser().with_word_mem_cap(word_mem_cap);
        Self::with_policy(xml, policy)
    }

    /// Configure live `documentStats` caps (`maxBytes` and `maxDocs`). Pass `0` for either cap to disable live document counting.
    #[wasm_bindgen(js_name = withDocumentStatsLimits)]
    pub fn with_document_stats_limits(
        mut self,
        max_bytes: usize,
        max_docs: usize,
    ) -> PanGlossGrammar {
        self.session = self
            .session
            .with_document_stats_limits(DocumentStatsLimits::new(max_bytes, max_docs));
        self
    }

    fn with_policy(xml: &str, config: EngineConfig) -> Result<PanGlossGrammar, JsValue> {
        let session = Session::open_hc_xml(xml, config)
            .map_err(|e| JsValue::from_str(&format!("load grammar: {e}")))?;
        session
            .lexicon()
            .map_err(|e| js_err("initialize supplied lexicon", &e))?;
        Ok(PanGlossGrammar {
            session,
            marks: SpellingMarks::default(),
        })
    }

    #[wasm_bindgen(js_name = classCatalog)]
    pub fn class_catalog(&self) -> Result<JsValue, JsValue> {
        let lexicon = self.lexicon()?;
        let snapshot = lexicon.snapshot();
        to_js(&CatalogOut {
            signatures: lexicon.catalog().signatures(),
            revision: snapshot.revision(),
        })
    }

    #[wasm_bindgen(js_name = addSuppliedEntry)]
    pub fn add_supplied_entry(&self, request: JsValue) -> Result<JsValue, JsValue> {
        to_js(
            &self
                .lexicon()?
                .add(from_js(request)?)
                .map_err(structured_js)?,
        )
    }

    #[wasm_bindgen(js_name = getSuppliedEntry)]
    pub fn get_supplied_entry(&self, id: &str) -> Result<JsValue, JsValue> {
        let id = pg_lexicon::EntryId::parse(id).map_err(structured_js)?;
        let entry = self
            .lexicon()?
            .get(&id)
            .ok_or_else(|| structured_js(api_error("entry_not_found", "entry not found")))?;
        to_js(&entry)
    }

    #[wasm_bindgen(js_name = listSuppliedEntries)]
    pub fn list_supplied_entries(&self) -> Result<JsValue, JsValue> {
        to_js(&self.lexicon()?.list())
    }

    #[wasm_bindgen(js_name = searchSuppliedEntries)]
    pub fn search_supplied_entries(&self, request: JsValue) -> Result<JsValue, JsValue> {
        let request: pg_lexicon::SearchRequest = from_js(request)?;
        to_js(&self.lexicon()?.search(&request))
    }

    #[wasm_bindgen(js_name = updateSuppliedEntry)]
    pub fn update_supplied_entry(&self, request: JsValue) -> Result<JsValue, JsValue> {
        to_js(
            &self
                .lexicon()?
                .update(from_js(request)?)
                .map_err(structured_js)?,
        )
    }

    #[wasm_bindgen(js_name = removeSuppliedEntry)]
    pub fn remove_supplied_entry(&self, request: JsValue) -> Result<JsValue, JsValue> {
        to_js(
            &self
                .lexicon()?
                .remove(from_js(request)?)
                .map_err(structured_js)?,
        )
    }

    #[wasm_bindgen(js_name = clearSuppliedEntries)]
    pub fn clear_supplied_entries(&self, request: JsValue) -> Result<JsValue, JsValue> {
        to_js(
            &self
                .lexicon()?
                .clear(from_js(request)?)
                .map_err(structured_js)?,
        )
    }

    #[wasm_bindgen(js_name = setGlossLanguage)]
    pub fn set_gloss_language(&self, request: JsValue) -> Result<JsValue, JsValue> {
        to_js(
            &self
                .lexicon()?
                .set_gloss_language(from_js(request)?)
                .map_err(structured_js)?,
        )
    }

    #[wasm_bindgen(js_name = setEntryAuthority)]
    pub fn set_entry_authority(&self, request: JsValue) -> Result<JsValue, JsValue> {
        to_js(
            &self
                .lexicon()?
                .set_authority(from_js(request)?)
                .map_err(structured_js)?,
        )
    }

    #[wasm_bindgen(js_name = exportSuppliedLexicon)]
    pub fn export_supplied_lexicon(&self) -> Result<JsValue, JsValue> {
        to_js(&self.lexicon()?.export_document())
    }

    #[wasm_bindgen(js_name = importSuppliedLexicon)]
    pub fn import_supplied_lexicon(&self, request: JsValue) -> Result<JsValue, JsValue> {
        to_js(
            &self
                .lexicon()?
                .import(from_js(request)?)
                .map_err(structured_js)?,
        )
    }

    /// The loaded grammar's identity, `pg1:<semantic>:<writing systems>:<engine build>`: the same text `ready.grammarId` carries on `pangloss serve` and the C ABI. Key caches on it.
    #[wasm_bindgen(getter, js_name = grammarId)]
    pub fn grammar_id(&self) -> String {
        self.session.grammar_id().to_string()
    }

    /// A hash of the effective engine options that change an answer, the `ready.configHash` of the other adapters.
    #[wasm_bindgen(getter, js_name = configHash)]
    pub fn config_hash(&self) -> String {
        self.session.config_hash().to_string()
    }

    #[wasm_bindgen(js_name = classificationMatrix)]
    pub fn classification_matrix(&self, request: JsValue) -> Result<JsValue, JsValue> {
        let request = from_js(request)?;
        let matrix = pg_lexicon::classify(
            self.session.grammar_arc(),
            self.lexicon()?.catalog(),
            request,
        )
        .map_err(structured_js)?;
        to_js(&matrix)
    }

    /// Holds the sources this grammar answers with, `{"spellingMarks":[<pangloss-spelling-marks/v1 document>, ...]}`: the `sources_json` of the C ABI's `hc_service_open`, read by the same code. Marks stay out of `grammarId` and `configHash`; `ready()` lists each document's `sourceSha256`. A source that is malformed, or binds to a language no spelling source holds, is an error and nothing is held. Empty text means none. Replaces any sources given before.
    #[wasm_bindgen(js_name = withSources)]
    pub fn with_sources(self, sources_json: &str) -> Result<PanGlossGrammar, JsValue> {
        self.held_sources(sources_json)
            .map_err(|refused| structured_js(refusal_error(refused)))
    }

    /// The `ready` record as JSON, byte for byte the one `pangloss serve` and `hc_service_open` write for the same grammar and sources, `spellingMarks` included.
    pub fn ready(&self) -> String {
        serde_json::to_string(&self.session.ready().with_spelling_marks(&self.marks))
            .expect("the ready record serializes")
    }

    /// Answers one request, a JSON object as `pangloss serve` reads per line, with one response JSON object: the same ops, answers and refusals as serve and `hc_service_call`, through the same dispatcher. Every refusal and failure is a response (`"type":"error"`); this never throws. A request that asks for a first answer (`suggest` with `firstAnswerMs`) calls `onPartial` with each `{"type":"partial",...}` frame as JSON, synchronously and before this returns; there is no timer thread here, so the frame is sent at the search's next poll, between two candidates (a screen build or one slow verdict can delay it). Without `onPartial` such a request gets its final frame alone. An exception in `onPartial` is dropped.
    pub fn call(&self, request_json: &str, on_partial: Option<js_sys::Function>) -> String {
        let cancel = CancelToken::new();
        let ctx = CallCtx {
            cancel: &cancel,
            marks: Some(&self.marks),
        };
        let response = match pg_service::Request::from_line(request_json) {
            Ok(request) => pg_service::handle_framed(
                &self.session,
                request,
                &ctx,
                on_partial.map(|function| {
                    ON_PARTIAL.with(|slot| *slot.borrow_mut() = Some(function));
                    Box::new(|frame: pg_service::Response| {
                        let text = serde_json::to_string(&frame).expect("a response serializes");
                        ON_PARTIAL.with(|slot| {
                            if let Some(function) = slot.borrow().as_ref() {
                                let _ = function.call1(&JsValue::NULL, &JsValue::from_str(&text));
                            }
                        });
                    }) as Box<dyn Fn(pg_service::Response) + Send + Sync>
                }),
            ),
            Err(refused) => *refused,
        };
        ON_PARTIAL.with(|slot| *slot.borrow_mut() = None);
        serde_json::to_string(&response).expect("a response serializes")
    }
}

impl PanGlossGrammar {
    /// `with_sources` below the bindgen shim, so native tests reach its refusals; `refusal_error` shapes them for JS.
    pub fn held_sources_error(refused: pg_service::ErrorBody) -> pg_lexicon::StructuredError {
        refusal_error(refused)
    }

    pub fn held_sources(
        mut self,
        sources_json: &str,
    ) -> Result<PanGlossGrammar, pg_service::ErrorBody> {
        self.marks = Sources::from_json(sources_json)?.bind_marks(&self.session)?;
        Ok(self)
    }

    /// The owned session every service op runs on, for the Rust tests that replay the shared transcripts below the bindgen shim.
    pub fn session(&self) -> &Session {
        &self.session
    }

    fn lexicon(&self) -> Result<&pg_lexicon::SuppliedLexiconRuntime, JsValue> {
        self.session.lexicon().map_err(structured_js)
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CatalogOut<'a> {
    signatures: &'a [pg_lexicon::ClassSignature],
    revision: &'a pg_lexicon::Revision,
}

fn from_js<T: serde::de::DeserializeOwned>(value: JsValue) -> Result<T, JsValue> {
    serde_wasm_bindgen::from_value(value).map_err(|error| {
        structured_js(pg_lexicon::StructuredError {
            code: "invalid_json".into(),
            message: "request does not match the PanGloss JSON schema".into(),
            details: serde_json::json!({"error":error.to_string()}),
        })
    })
}

fn to_js<T: Serialize + ?Sized>(value: &T) -> Result<JsValue, JsValue> {
    value
        .serialize(&serde_wasm_bindgen::Serializer::json_compatible())
        .map_err(|error| JsValue::from_str(&error.to_string()))
}

fn structured_js(error: pg_lexicon::StructuredError) -> JsValue {
    to_js(&error).unwrap_or_else(|serialization| serialization)
}

/// A refused `withSources` as the `{code, message, details}` error of the other methods; `details` carries the refusal's own members (`hint`, per-code fields).
fn refusal_error(refused: pg_service::ErrorBody) -> pg_lexicon::StructuredError {
    let code = match serde_json::to_value(refused.code) {
        Ok(serde_json::Value::String(code)) => code,
        _ => "invalid_sources".to_string(),
    };
    let mut details = refused.fields;
    if let Some(hint) = refused.hint {
        details.insert("hint".into(), serde_json::Value::String(hint));
    }
    pg_lexicon::StructuredError {
        code,
        message: format!("withSources: {}", refused.message),
        details: serde_json::Value::Object(details),
    }
}

fn api_error(code: &str, message: &str) -> pg_lexicon::StructuredError {
    pg_lexicon::StructuredError {
        code: code.into(),
        message: message.into(),
        details: serde_json::Value::Null,
    }
}

/// The wasm-bindgen-facing handle for a validated `.pgpack` artifact.
/// Construction runs `pack::load_pack_with_limits(..., pg_pack::PackLimits::untrusted_wasm())`: the
/// container's own structural validation, then ADR 0004's `required ⊆ provided` runtime-feature
/// containment check against this build's own `pack::provided_runtime_features` -- replacing
/// what would otherwise be a monolithic engine-compatibility-identifier equality check. A pack
/// requiring a runtime feature this build does not provide is refused here with a typed
/// `pack_incompatible_runtime_features` diagnostic (see `pack_load_err_to_js`), never a crash.
///
/// Every getter below is a read-only view over the manifest `pack::load_pack_with_limits` already accepted;
/// this handle constructs no working analyzer from the packaged runtime/foma payload
/// bytes -- see `pack`'s own module doc "Analysis-only boundary" section for that scope
/// boundary. Loading a pack here performs zero FST/lexc compilation.
#[wasm_bindgen]
pub struct PgPack {
    loaded: pack::LoadedPack,
}

#[wasm_bindgen]
impl PgPack {
    /// `bytes` is a complete `.pgpack` container (see `pg_pack::format`'s own byte-layout doc).
    /// `Err` iff the container itself is structurally invalid (bad magic/version, oversize or
    /// truncated section, digest or fingerprint mismatch, ...) OR iff its
    /// `required_runtime_features` is not a subset of this build's `provided` set -- both fail
    /// closed with a typed, JS-inspectable diagnostic rather than a panic.
    #[wasm_bindgen(constructor)]
    pub fn new(bytes: &[u8]) -> Result<PgPack, JsValue> {
        let loaded = pack::load_pack_with_limits(bytes, pg_pack::PackLimits::untrusted_wasm())
            .map_err(pack_load_err_to_js)?;
        Ok(PgPack { loaded })
    }

    /// `pg_pack::PackManifest::grammar_id` -- this pack's stable grammar/package identity.
    #[wasm_bindgen(js_name = grammarId)]
    pub fn grammar_id(&self) -> String {
        self.loaded.manifest.grammar_id.clone()
    }

    /// `"unsigned"`, `"valid"`, or `"invalid"` (`pg_pack::SignatureState`). Reported for the
    /// caller's information only -- R2A: signature state never gates a load or analysis, so this
    /// is meaningful regardless of its value.
    #[wasm_bindgen(js_name = signatureState)]
    pub fn signature_state(&self) -> String {
        match self.loaded.signature_state {
            pg_pack::SignatureState::Unsigned => "unsigned",
            pg_pack::SignatureState::Valid => "valid",
            pg_pack::SignatureState::Invalid => "invalid",
        }
        .to_string()
    }

    /// The FST-health "admission result" (`pg_health::health::HealthReport::admission`, reused
    /// verbatim -- see `pack::LoadedPack::fst_health_admission`'s doc), as its lowercase
    /// `Severity` name (`"within_limits"`, `"elevated"`, `"large_multiplier"`,
    /// `"not_production_ready"`, `"machine_limit"`, or `"cannot_represent"`).
    #[wasm_bindgen(js_name = fstHealthAdmission)]
    pub fn fst_health_admission(&self) -> String {
        match self.loaded.fst_health_admission() {
            pg_health::health::Severity::WithinLimits => "within_limits",
            pg_health::health::Severity::Elevated => "elevated",
            pg_health::health::Severity::LargeMultiplier => "large_multiplier",
            pg_health::health::Severity::NotProductionReady => "not_production_ready",
            pg_health::health::Severity::MachineLimit => "machine_limit",
            pg_health::health::Severity::CannotRepresent => "cannot_represent",
        }
        .to_string()
    }

    /// The complete FST-health report (`pg_health::health::HealthReport`, reused verbatim) as its
    /// own canonical JSON shape -- every finding, not just the aggregated admission severity.
    #[wasm_bindgen(js_name = fstHealthReport)]
    pub fn fst_health_report(&self) -> Result<JsValue, JsValue> {
        to_js(&self.loaded.manifest.fst_health)
    }

    /// This pack's required-runtime-feature set (`pg_pack::RequiredRuntimeFeatures`), the same
    /// value `PgPack::new` already checked against this build's provided set.
    #[wasm_bindgen(js_name = requiredRuntimeFeatures)]
    pub fn required_runtime_features(&self) -> Result<JsValue, JsValue> {
        to_js(&self.loaded.manifest.required_runtime_features)
    }
}

/// Maps `pack::PackLoadError` to this crate's usual `StructuredError` JSON shape, so JS callers get one consistent `{code, message, details}` diagnostic regardless of which layer refused the pack.
fn pack_load_err_to_js(err: pack::PackLoadError) -> JsValue {
    let structured = match err {
        pack::PackLoadError::Container(inner) => pg_lexicon::StructuredError {
            code: "pack_container_invalid".into(),
            message: inner.to_string(),
            details: serde_json::Value::Null,
        },
        pack::PackLoadError::IncompatibleRuntimeFeatures { required, provided } => {
            pg_lexicon::StructuredError {
                code: "pack_incompatible_runtime_features".into(),
                message: "pack requires a runtime feature this Runtime build does not provide \
                    (ADR 0004): upgrade PanGloss to run this grammar"
                    .into(),
                details: serde_json::json!({
                    "required": required,
                    "provided": {
                        "payloadFormatVersions": provided.payload_format_versions,
                        "runtimeOperations": provided.runtime_operations,
                        "fomaFeatureLevel": provided.foma_feature_level,
                        "hcPortSemver": [
                            provided.hc_port_semver.0,
                            provided.hc_port_semver.1,
                            provided.hc_port_semver.2,
                        ],
                        "extensions": provided.extensions,
                    },
                }),
            }
        }
    };
    structured_js(structured)
}

#[wasm_bindgen]
pub struct ClassificationGuide {
    inner: pg_lexicon::ClassificationGuide,
}

#[wasm_bindgen]
impl ClassificationGuide {
    #[wasm_bindgen(constructor)]
    pub fn new(matrix: JsValue) -> Result<ClassificationGuide, JsValue> {
        Ok(Self {
            inner: pg_lexicon::ClassificationGuide::new(from_js(matrix)?),
        })
    }

    pub fn answer(&mut self, form_id: &str, judgment: JsValue) -> Result<JsValue, JsValue> {
        self.inner
            .answer(form_id, from_js(judgment)?)
            .map_err(structured_js)?;
        to_js(&serde_json::json!({"answered":true}))
    }

    pub fn undo(&mut self) -> bool {
        self.inner.undo()
    }

    #[wasm_bindgen(js_name = remainingSignatures)]
    pub fn remaining_signatures(&self) -> Result<JsValue, JsValue> {
        to_js(&self.inner.remaining_signatures())
    }

    #[wasm_bindgen(js_name = nextForm)]
    pub fn next_form(&self) -> Result<JsValue, JsValue> {
        to_js(&self.inner.next_form())
    }

    #[wasm_bindgen(js_name = allUsefulForms)]
    pub fn all_useful_forms(&self) -> Result<JsValue, JsValue> {
        to_js(&self.inner.all_useful_forms())
    }

    #[wasm_bindgen(js_name = finalSelection)]
    pub fn final_selection(&self) -> Result<JsValue, JsValue> {
        to_js(&self.inner.final_selection())
    }

    pub fn matrix(&self) -> Result<JsValue, JsValue> {
        to_js(self.inner.matrix())
    }
}

fn js_err(action: &str, e: &dyn std::fmt::Debug) -> JsValue {
    JsValue::from_str(&format!("{action}: {e:?}"))
}

#[cfg(test)]
mod tests;
