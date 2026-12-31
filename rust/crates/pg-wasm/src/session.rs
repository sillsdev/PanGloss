//! `PanGlossSession`: the browser's `pangloss serve`. One session holds one or more grammars (`.pgpack` files made by
//! `pangloss pack`, or HermitCrab XML), any number of Hunspell dictionary packs, the spelling marks, and answers every
//! service op through the same dispatcher as `serve` and the C ABI.
//!
//! The loaders are the ones `serve` uses (`pg_service::decode_pack_bundle`, `attach_pack_bundle_to_session`,
//! `Session::open_multi`, `with_dictionaries`, `load_dictionary_pack`); this module only gathers the documents a page
//! hands over, in the order `serve` applies them, and applies the start-up checks `serve` applies. There is no `.fwdata` here: the
//! browser loads a `.pgpack`. A pack carrying `SCRN` screens from its serialized cascade layers (no
//! compiler); a pack without one answers `suggest` by parsing and filtering.
//!
//! The browser-facing methods are thin shims over the `Result<_, StructuredError>` methods below them, which native
//! tests drive.

use std::sync::Arc;

use pg_lexicon::StructuredError;
use pg_parse::EngineConfig;
use pg_service::{
    DictionaryPack, DocumentStatsLimits, ErrorBody, GrammarInput, LoadReport, LoadedPackBundle,
    Session, Sources, SpellingMarks,
};
use wasm_bindgen::prelude::*;

use crate::{refusal_error_in, structured_error, structured_js, word_mem_cap_bytes};

/// The most grammars (packs and XML documents together) one session holds.
pub const MAX_SESSION_GRAMMARS: usize = 8;
/// The most dictionary packs one session holds.
pub const MAX_SESSION_DICTIONARIES: usize = 8;
/// The most bytes of one HermitCrab XML grammar document.
pub const MAX_GRAMMAR_XML_BYTES: usize = 32 * 1024 * 1024;
/// The most bytes of one dictionary pack's documents (`aff`, `dic`, manifest and word list together).
pub const MAX_DICTIONARY_BYTES: usize = 32 * 1024 * 1024;
/// The most bytes of the spelling-marks sources document and of the text-policy document, each.
pub const MAX_SESSION_DOCUMENT_BYTES: usize = 8 * 1024 * 1024;
/// The most input bytes one session takes in all: pack files, XML grammars, dictionary text, sources and text policy.
/// A host that passes more gets `session_limit_exceeded` and not an out-of-memory abort, which would lose the whole module.
pub const MAX_SESSION_INPUT_BYTES: usize = 128 * 1024 * 1024;
/// The most unpacked bytes across all `.pgpack` files in one session.
pub const MAX_SESSION_UNPACKED_BYTES: u64 = 256 * 1024 * 1024;

/// How the builder sizes every grammar's engine.
#[derive(Clone, Copy)]
enum Limits {
    Browser,
    Without,
    WordMemMib(u32),
}

enum Pending {
    Xml {
        xml: String,
        language: Option<String>,
    },
    Pack {
        bundle: Box<LoadedPackBundle>,
        language: Option<String>,
        load_ms: u64,
    },
}

/// Gathers the documents of a [`PanGlossSession`]; `build` opens it. Grammars take slots in the order they are added, the first is the primary.
#[wasm_bindgen]
pub struct PanGlossSessionBuilder {
    pending: Vec<Pending>,
    dictionaries: Vec<DictionaryPack>,
    sources_json: String,
    text_policy: Option<String>,
    limits: Limits,
    stats: Option<DocumentStatsLimits>,
    /// Bytes of every pack, grammar and dictionary input taken so far, against [`MAX_SESSION_INPUT_BYTES`].
    input_bytes: usize,
    /// Cumulative unpacked bytes of `.pgpack` sections loaded so far, against [`MAX_SESSION_UNPACKED_BYTES`].
    unpacked_bytes: u64,
}

fn limit_error(what: &str, bytes: u64, limit: u64) -> StructuredError {
    StructuredError {
        code: "session_limit_exceeded".into(),
        message: format!("{what}: {bytes} bytes or items exceed the session limit of {limit}"),
        details: serde_json::json!({ "limit": limit, "got": bytes }),
    }
}

/// A `.pgpack` payload refusal as the `{code, message, details}` error of this class.
fn payload_error(err: pg_service::PackPayloadError) -> StructuredError {
    match err {
        pg_service::PackPayloadError::IncompatibleRuntimeFeatures { required, provided } => {
            crate::pack::incompatible_features_error(&required, &provided)
        }
        other => structured_error("pack_payload_invalid", other.to_string()),
    }
}

impl PanGlossSessionBuilder {
    /// Counts `bytes` of input toward [`MAX_SESSION_INPUT_BYTES`]; refuses before any of it is decoded.
    fn charge(&mut self, what: &str, bytes: usize) -> Result<(), StructuredError> {
        let total = self.input_bytes.saturating_add(bytes);
        if total > MAX_SESSION_INPUT_BYTES {
            return Err(limit_error(
                what,
                total as u64,
                MAX_SESSION_INPUT_BYTES as u64,
            ));
        }
        self.input_bytes = total;
        Ok(())
    }

    /// Counts `bytes` of unpacked `.pgpack` sections toward `max_session_unpacked`.
    fn charge_unpacked(
        &mut self,
        what: &str,
        bytes: u64,
        max_session_unpacked: u64,
    ) -> Result<(), StructuredError> {
        let total = self.unpacked_bytes.saturating_add(bytes);
        if total > max_session_unpacked {
            return Err(limit_error(what, total, max_session_unpacked));
        }
        self.unpacked_bytes = total;
        Ok(())
    }

    fn check_grammar_slot(&self, what: &str) -> Result<(), StructuredError> {
        if self.pending.len() >= MAX_SESSION_GRAMMARS {
            return Err(limit_error(
                what,
                (self.pending.len() + 1) as u64,
                MAX_SESSION_GRAMMARS as u64,
            ));
        }
        Ok(())
    }

    fn engine_config(&self) -> Result<EngineConfig, StructuredError> {
        match self.limits {
            Limits::Browser => Ok(EngineConfig::browser()),
            Limits::Without => Ok(EngineConfig::without_limits()),
            Limits::WordMemMib(mib) => {
                let cap = word_mem_cap_bytes(mib)?;
                Ok(EngineConfig::browser().with_word_mem_cap(cap))
            }
        }
    }

    /// Adds a `.pgpack` (a whole file's bytes), validated under `PackLimits::untrusted_wasm()` and the runtime-feature containment of ADR 0004. `language_override` binds the grammar to one language tag instead of its vernacular writing systems, as `serve --grammar <language>=<pack>` does.
    pub fn pack(
        self,
        bytes: &[u8],
        language_override: Option<String>,
    ) -> Result<Self, StructuredError> {
        self.pack_with_budget(
            bytes,
            language_override,
            pg_pack::PackLimits::untrusted_wasm(),
            MAX_SESSION_UNPACKED_BYTES,
        )
    }

    fn pack_with_budget(
        mut self,
        bytes: &[u8],
        language_override: Option<String>,
        mut limits: pg_pack::PackLimits,
        max_session_unpacked: u64,
    ) -> Result<Self, StructuredError> {
        self.check_grammar_slot("addPack: grammars")?;
        self.charge("addPack", bytes.len())?;
        let started = web_time::Instant::now();
        // Tighten the per-pack cap to the remaining session budget so validation stops before unpacking past it.
        let remaining = max_session_unpacked.saturating_sub(self.unpacked_bytes);
        let session_tighter = limits
            .max_total_unpacked_bytes
            .is_none_or(|cap| remaining < cap);
        if session_tighter {
            limits.max_total_unpacked_bytes = Some(remaining);
        }
        let read = pg_pack::read_pack_with_limits(bytes, limits).map_err(|e| match e {
            pg_pack::PgPackError::TotalUnpackedExceedsLimit { declared, .. } if session_tighter => {
                limit_error(
                    "addPack: unpacked",
                    self.unpacked_bytes.saturating_add(declared),
                    max_session_unpacked,
                )
            }
            other => structured_error("pack_container_invalid", other.to_string()),
        })?;
        self.charge_unpacked(
            "addPack: unpacked",
            read.total_unpacked_bytes,
            max_session_unpacked,
        )?;
        let bundle = pg_service::decode_pack_bundle(&read, &limits).map_err(|e| match e {
            pg_service::PackPayloadError::TotalUnpackedExceedsLimit { declared, .. }
                if session_tighter =>
            {
                limit_error(
                    "addPack: unpacked",
                    // `charge_unpacked` above already counted this pack's stored sections.
                    self.unpacked_bytes
                        .saturating_add(declared - read.total_unpacked_bytes),
                    max_session_unpacked,
                )
            }
            other => payload_error(other),
        })?;
        self.charge_unpacked(
            "addPack: unpacked",
            bundle.total_unpacked_bytes - read.total_unpacked_bytes,
            max_session_unpacked,
        )?;
        self.pending.push(Pending::Pack {
            bundle: Box::new(bundle),
            language: language_override,
            load_ms: started.elapsed().as_millis() as u64,
        });
        Ok(self)
    }

    /// Adds a HermitCrab XML grammar (parsed at `build`, under the limits set by then).
    pub fn grammar_xml(
        mut self,
        xml: &str,
        language_override: Option<String>,
    ) -> Result<Self, StructuredError> {
        self.check_grammar_slot("addGrammarXml: grammars")?;
        if xml.len() > MAX_GRAMMAR_XML_BYTES {
            return Err(limit_error(
                "addGrammarXml: document",
                xml.len() as u64,
                MAX_GRAMMAR_XML_BYTES as u64,
            ));
        }
        self.charge("addGrammarXml", xml.len())?;
        self.pending.push(Pending::Xml {
            xml: xml.to_string(),
            language: language_override,
        });
        Ok(self)
    }

    /// Adds a Hunspell dictionary pack from its documents: `aff`, `dic`, the `.pgdict.json` manifest and, when the manifest names a word list, that list's text. A language has one spelling source (ADR 0020), checked at `build`.
    pub fn dictionary(
        mut self,
        language: &str,
        aff: &str,
        dic: &str,
        pgdict_json: &str,
        word_list: Option<String>,
    ) -> Result<Self, StructuredError> {
        if self.dictionaries.len() >= MAX_SESSION_DICTIONARIES {
            return Err(limit_error(
                "addDictionary: dictionaries",
                (self.dictionaries.len() + 1) as u64,
                MAX_SESSION_DICTIONARIES as u64,
            ));
        }
        let bytes =
            aff.len() + dic.len() + pgdict_json.len() + word_list.as_ref().map_or(0, String::len);
        if bytes > MAX_DICTIONARY_BYTES {
            return Err(limit_error(
                "addDictionary: documents",
                bytes as u64,
                MAX_DICTIONARY_BYTES as u64,
            ));
        }
        self.charge("addDictionary", bytes)?;
        let pack = pg_service::load_dictionary_pack(
            language,
            &format!("{language}.pgdict"),
            aff,
            dic,
            pgdict_json,
            word_list.as_deref(),
        )
        .map_err(|message| StructuredError {
            code: "invalid_dictionary".into(),
            message: format!("addDictionary: {message}"),
            details: serde_json::json!({ "language": language }),
        })?;
        self.dictionaries.push(pack);
        Ok(self)
    }

    /// Opens the session: every grammar, the dictionaries, the text policy and the marks, with the start-up checks `serve` applies.
    pub fn open(mut self) -> Result<PanGlossSession, StructuredError> {
        let policy_bytes = self.text_policy.as_ref().map_or(0, String::len);
        for (what, bytes) in [
            ("withSources", self.sources_json.len()),
            ("withTextPolicy", policy_bytes),
        ] {
            if bytes > MAX_SESSION_DOCUMENT_BYTES {
                return Err(limit_error(
                    what,
                    bytes as u64,
                    MAX_SESSION_DOCUMENT_BYTES as u64,
                ));
            }
        }
        let documents = self.sources_json.len() + policy_bytes;
        self.charge("build: sources and text policy", documents)?;
        if self.pending.is_empty() {
            return Err(structured_error(
                "bad_request",
                "build: at least one grammar is required (addPack or addGrammarXml)",
            ));
        }
        let config = self.engine_config()?;
        let mut inputs = Vec::with_capacity(self.pending.len());
        let mut bundles = Vec::new();
        for (slot, pending) in self.pending.into_iter().enumerate() {
            match pending {
                Pending::Xml { xml, language } => inputs.push(
                    GrammarInput::from_hc_xml(&xml, config, language).map_err(|e| {
                        structured_error("grammar_load_failed", format!("load grammar: {e}"))
                    })?,
                ),
                Pending::Pack {
                    bundle,
                    language,
                    load_ms,
                } => {
                    inputs.push(GrammarInput {
                        grammar: Arc::clone(&bundle.grammar),
                        source: bundle.source.clone(),
                        config,
                        report: LoadReport {
                            load_ms,
                            diagnostics: bundle.load_diagnostics(),
                            metadata: bundle.trace_metadata.clone(),
                            ..LoadReport::default()
                        },
                        language_override: language,
                    });
                    bundles.push((slot, bundle));
                }
            }
        }
        let refuse = |refused: ErrorBody| structured_refusal("build", refused);
        if self.text_policy.is_none() {
            pg_service::refuse_conflicting_text_policies(bundles.iter().map(|(_, b)| &**b))
                .map_err(refuse)?;
        }
        let mut session = Session::open_multi(inputs).map_err(refuse)?;
        if let Some(limits) = self.stats {
            session = session.with_document_stats_limits(limits);
        }
        for (slot, bundle) in &bundles {
            session =
                pg_service::attach_pack_bundle_to_session(session, *slot, bundle).map_err(|e| {
                    structured_error(
                        "pack_payload_invalid",
                        format!("cannot apply pack extras: {e}"),
                    )
                })?;
        }
        if !self.dictionaries.is_empty() {
            session = session
                .with_dictionaries(self.dictionaries)
                .map_err(refuse)?;
        }
        if let Some(text) = self.text_policy.as_deref() {
            session = session.with_workspace_text_policy(text).map_err(refuse)?;
        }
        session
            .check_loadable()
            .map_err(|message| structured_error("grammar_load_failed", message))?;
        // No threads here: the first `suggest` would build each screen inside the call, out of reach of a cancel.
        session.build_screens();
        session.lexicon().map_err(|e| {
            structured_error(
                &e.code,
                format!("initialize supplied lexicon: {}", e.message),
            )
        })?;
        let marks = if self.sources_json.is_empty() {
            SpellingMarks::default()
        } else {
            Sources::from_json(&self.sources_json)
                .and_then(|sources| sources.bind_marks(&session))
                .map_err(refuse)?
        };
        Ok(PanGlossSession { session, marks })
    }
}

fn structured_refusal(context: &str, refused: ErrorBody) -> StructuredError {
    refusal_error_in(context, refused)
}

#[wasm_bindgen]
impl PanGlossSessionBuilder {
    #[wasm_bindgen(constructor)]
    pub fn new() -> PanGlossSessionBuilder {
        PanGlossSessionBuilder {
            pending: Vec::new(),
            dictionaries: Vec::new(),
            sources_json: String::new(),
            text_policy: None,
            limits: Limits::Browser,
            stats: None,
            input_bytes: 0,
            unpacked_bytes: 0,
        }
    }

    /// Adds a `.pgpack` file's bytes, as `pangloss serve --grammar [<language>=]<file.pgpack>` loads one: validated under the browser's untrusted-pack limits (64 MiB compressed in all, 128 MiB unpacked, 48 MiB of screen layers, bounded decode; 256 MiB unpacked per session) and the pack's required runtime features against this build's. An optional `languageOverride` binds the grammar to that language tag. A pack with a `SCRN` section screens from it; one without falls back to parse-and-filter, and neither fails the load. Compressed (`--compress`) sections need a build with `pack-gzip`; without it the pack is refused (`pack_container_invalid`).
    #[wasm_bindgen(js_name = addPack)]
    pub fn add_pack(
        self,
        bytes: &[u8],
        language_override: Option<String>,
    ) -> Result<PanGlossSessionBuilder, JsValue> {
        self.pack(bytes, language_override).map_err(structured_js)
    }

    /// Adds a HermitCrab XML grammar document (parsed when `build` runs), for tests and the demo; a `.pgpack` is the production form.
    #[wasm_bindgen(js_name = addGrammarXml)]
    pub fn add_grammar_xml(
        self,
        xml: &str,
        language_override: Option<String>,
    ) -> Result<PanGlossSessionBuilder, JsValue> {
        self.grammar_xml(xml, language_override)
            .map_err(structured_js)
    }

    /// Adds a Hunspell dictionary pack, `serve --dictionary <language>=<prefix>` with the files' text in hand: `aff`, `dic`, the `.pgdict.json` manifest text, and the word list's text when the manifest names one (`word_list`). The identity hash covers all of them, so a pack reads the same on every host. A language has one spelling source, a grammar or a dictionary; a clash is an error at `build`.
    #[wasm_bindgen(js_name = addDictionary)]
    pub fn add_dictionary(
        self,
        language: &str,
        aff: &str,
        dic: &str,
        pgdict_json: &str,
        word_list: Option<String>,
    ) -> Result<PanGlossSessionBuilder, JsValue> {
        self.dictionary(language, aff, dic, pgdict_json, word_list)
            .map_err(structured_js)
    }

    /// The `sources_json` of the C ABI's `hc_service_open`: `{"spellingMarks":[<pangloss-spelling-marks/v1 document>, ...]}`. Replaces any given before; empty text means none. A malformed source, or one bound to a language no spelling source holds, is refused by `build`.
    #[wasm_bindgen(js_name = withSources)]
    pub fn with_sources(mut self, sources_json: &str) -> PanGlossSessionBuilder {
        self.sources_json = sources_json.to_string();
        self
    }

    /// A `pangloss-text-policy/v1` TOML document, `serve --text-policy`: it overrides the text policies the packs embed (without it, packs whose embedded policies differ are refused).
    #[wasm_bindgen(js_name = withTextPolicy)]
    pub fn with_text_policy(mut self, text_policy_toml: &str) -> PanGlossSessionBuilder {
        self.text_policy = Some(text_policy_toml.to_string());
        self
    }

    /// No attempt or work limit on any grammar (`PanGlossGrammar.withoutWorkLimits`): a pathological word blocks the thread that calls, so run this off the UI thread.
    #[wasm_bindgen(js_name = withoutWorkLimits)]
    pub fn without_work_limits(mut self) -> PanGlossSessionBuilder {
        self.limits = Limits::Without;
        self
    }

    /// A counted per-word memory ceiling in MiB on every grammar; zero is unbounded.
    #[wasm_bindgen(js_name = withWordMemCapMib)]
    pub fn with_word_mem_cap_mib(mut self, mib: u32) -> PanGlossSessionBuilder {
        self.limits = Limits::WordMemMib(mib);
        self
    }

    /// Live `documentStats` caps (`maxBytes` and `maxDocs`); `0` for either disables live document counting.
    #[wasm_bindgen(js_name = withDocumentStatsLimits)]
    pub fn with_document_stats_limits(
        mut self,
        max_bytes: usize,
        max_docs: usize,
    ) -> PanGlossSessionBuilder {
        self.stats = Some(DocumentStatsLimits::new(max_bytes, max_docs));
        self
    }

    /// Opens the session. Throws a `{code, message, details}` error when a grammar will not load, two grammars or a dictionary claim one language (ADR 0020), an unlabelled grammar shares a session, the text policies conflict, or the sources are refused.
    pub fn build(self) -> Result<PanGlossSession, JsValue> {
        self.open().map_err(structured_js)
    }
}

impl Default for PanGlossSessionBuilder {
    fn default() -> Self {
        Self::new()
    }
}

/// A multi-grammar service session: `ready()` and `call(requestJson)` are `pangloss serve`'s `ready` record and request lines.
#[wasm_bindgen]
pub struct PanGlossSession {
    session: Session,
    marks: SpellingMarks,
}

#[wasm_bindgen]
impl PanGlossSession {
    /// The primary grammar's identity, `ready.grammarId`; `ready().grammars[]` names every slot's.
    #[wasm_bindgen(getter, js_name = grammarId)]
    pub fn grammar_id(&self) -> String {
        self.session.grammar_id().to_string()
    }

    /// A hash of the effective engine options that change an answer, `ready.configHash`.
    #[wasm_bindgen(getter, js_name = configHash)]
    pub fn config_hash(&self) -> String {
        self.session.config_hash().to_string()
    }

    /// The `ready` record as JSON, the one `pangloss serve` writes for the same grammars, dictionaries and sources (a dictionary's `sourceId` is `<language>.pgdict` here, where the CLI uses the file prefix): `grammars[]` (languages, identity, `trainingCounts` per pack), `dictionaries`, `spellingMarks`, the `capabilities` this build answers.
    pub fn ready(&self) -> String {
        serde_json::to_string(&self.session.ready().with_spelling_marks(&self.marks))
            .expect("the ready record serializes")
    }

    /// Answers one request, a JSON object as `pangloss serve` reads per line, with one response JSON object, through the same dispatcher: the same ops, answers and refusals as `serve`. Every refusal and failure is a response (`"type":"error"`); this never throws. See `PanGlossGrammar.call` for `onPartial`.
    pub fn call(&self, request_json: &str, on_partial: Option<js_sys::Function>) -> String {
        crate::call::call(&self.session, &self.marks, request_json, None, on_partial)
    }

    /// `call` that can be cancelled while it runs: stops at the search's next poll, answering `cancelled`, once `cancelView[0]` (an `Int32Array`, over a `SharedArrayBuffer` when another worker sets it) is non-zero. See `PanGlossGrammar.callWithCancel`.
    #[wasm_bindgen(js_name = callWithCancel)]
    pub fn call_with_cancel(
        &self,
        request_json: &str,
        cancel_view: Option<js_sys::Int32Array>,
        on_partial: Option<js_sys::Function>,
    ) -> String {
        crate::call::call(
            &self.session,
            &self.marks,
            request_json,
            cancel_view,
            on_partial,
        )
    }
}

impl PanGlossSession {
    /// The session every service op runs on, for the Rust tests that replay the shared transcripts below the bindgen shim.
    pub fn session(&self) -> &Session {
        &self.session
    }

    /// The spelling marks this session answers with, which ride every call.
    pub fn marks(&self) -> &SpellingMarks {
        &self.marks
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn fixture(name: &str) -> Vec<u8> {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../tools/fixtures/wasm-session")
            .join(name);
        std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
    }

    #[test]
    fn session_unpacked_limit_caps_cumulative_packs_before_unpacking() {
        assert_eq!(MAX_SESSION_UNPACKED_BYTES, 256 * 1024 * 1024);
        assert!(MAX_SESSION_UNPACKED_BYTES >= MAX_SESSION_INPUT_BYTES as u64);

        let pack = fixture("screen.pgpack");
        let limits = pg_pack::PackLimits::untrusted_wasm();
        let unpacked = pg_pack::read_pack_with_limits(&pack, limits)
            .unwrap()
            .total_unpacked_bytes;

        // Exact boundary for two packs passes.
        let exact = PanGlossSessionBuilder::new()
            .pack_with_budget(&pack, Some("aa".into()), limits, unpacked * 2)
            .unwrap()
            .pack_with_budget(&pack, Some("bb".into()), limits, unpacked * 2);
        assert!(exact.is_ok());

        // One byte tighter refuses the second pack with session_limit_exceeded.
        let budget = unpacked * 2 - 1;
        let err = PanGlossSessionBuilder::new()
            .pack_with_budget(&pack, Some("aa".into()), limits, budget)
            .unwrap()
            .pack_with_budget(&pack, Some("bb".into()), limits, budget)
            .err()
            .expect("second pack must exceed session unpacked budget");
        assert_eq!(err.code, "session_limit_exceeded");
        assert_eq!(err.details["limit"], serde_json::json!(budget));
        assert!(err.details["got"].as_u64().unwrap() > budget);
    }

    #[test]
    fn session_unpacked_limit_counts_gzipped_pack_unpacked_size() {
        let compressed = fixture("screen-compressed.pgpack");
        let limits = pg_pack::PackLimits::untrusted_wasm();
        let unpacked = pg_pack::read_pack_with_limits(&compressed, limits)
            .unwrap()
            .total_unpacked_bytes;
        assert!(unpacked > compressed.len() as u64);

        // Budget fits compressed wire bytes but not unpacked payload bytes.
        let budget = compressed.len() as u64;
        let err = PanGlossSessionBuilder::new()
            .pack_with_budget(&compressed, Some("aa".into()), limits, budget)
            .err()
            .expect("compressed pack must be refused against unpacked session budget");
        assert_eq!(err.code, "session_limit_exceeded");
        assert_eq!(err.details["limit"], serde_json::json!(budget));
    }

    /// `screen.pgpack` as payload format 2, with `META` text that one GUID repeats.
    fn guid_heavy_pack() -> Vec<u8> {
        const GUID: &str = "0f1e2d3c-4b5a-6978-8796-a5b4c3d2e1f0";
        let limits = pg_pack::PackLimits::untrusted_wasm();
        let read = pg_pack::read_pack_with_limits(&fixture("screen.pgpack"), limits).unwrap();
        let mut meta: serde_json::Value =
            serde_json::from_slice(read.meta_payload.as_deref().unwrap()).unwrap();
        meta["senseGlosses"] = serde_json::json!({ "s": GUID.repeat(100) });
        let meta = serde_json::to_vec(&meta).unwrap();
        let (runt, meta) = pg_service::intern_pack_guids(&read.runtime_payload, &meta).unwrap();

        let mut manifest = read.manifest.clone();
        manifest.required_runtime_features.payload_format_version =
            pg_service::RUNTIME_PAYLOAD_FORMAT_VERSION;
        manifest.package_fingerprint =
            pg_pack::fingerprint_v2_hex(&runt, b"", Some(&meta), None, None);
        let sections = pg_pack::PackV2Sections {
            meta_payload: Some(&meta),
            ..pg_pack::PackV2Sections::minimal(&runt, b"")
        };
        pg_pack::write_pack_v2(&manifest, &sections).unwrap()
    }

    #[test]
    fn session_unpacked_limit_counts_guid_expansion() {
        let pack = guid_heavy_pack();
        let limits = pg_pack::PackLimits::untrusted_wasm();
        let stored = pg_pack::read_pack_with_limits(&pack, limits)
            .unwrap()
            .total_unpacked_bytes;
        let session = PanGlossSessionBuilder::new()
            .pack_with_budget(&pack, Some("aa".into()), limits, u64::MAX)
            .unwrap();
        let expanded = session.unpacked_bytes;
        assert!(expanded > stored);

        let err = PanGlossSessionBuilder::new()
            .pack_with_budget(&pack, Some("aa".into()), limits, expanded - 1)
            .err()
            .expect("expanded bytes must count against the session budget");
        assert_eq!(err.code, "session_limit_exceeded");
        assert_eq!(err.details["got"], serde_json::json!(expanded));
    }
}
