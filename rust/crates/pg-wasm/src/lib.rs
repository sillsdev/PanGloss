//! Browser entry point for the PanGloss demo (`PanGloss-demo`, a sibling repo): a thin
//! `wasm-bindgen` wrapper over the existing `pg-grammar` / `pg-parse` / `pg-realize` pipeline.
//! Mirrors `pg-cli`'s `parse --gloss --natural-gloss=eng` glue (`pg-cli/src/main.rs`
//! `print_realize_lines`) but for a whole run of text at once, tokenized here rather than one
//! word at a time on a command line.
//!
#![forbid(unsafe_code)]

use pg_grammar::model::{Grammar, MorphRuleDef};
use pg_parse::EngineConfig;
use pg_parse::WordAnalysis;
use pg_realize::{gloss_bundle, leipzig, to_ir, RealizeMap, Realizer, TableRealizer};
use pg_service::{CallCtx, CancelToken, Session, WordVerdict};
use serde::Serialize;
use wasm_bindgen::prelude::*;
use web_time::Instant;

/// `.pgpack` load-time compatibility (ADR 0004 `required ⊆ provided` containment) -- see `pack`'s
/// own module doc. `PgPack` below is this module's wasm-bindgen-facing wrapper.
pub mod pack;

/// Call once from JS before anything else — routes Rust panics to `console.error` instead of a
/// silent abort, the only setup a `--target web` module needs beyond `init()`.
#[wasm_bindgen(start)]
pub fn start() {
    console_error_panic_hook::set_once();
}

/// The English rendering of one analysis, in the order of the verdict's `structured`.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Gloss {
    /// Leipzig-style gloss, e.g. `1-child` (`pg_realize::leipzig`).
    leipzig: String,
    /// Natural-English realization text, e.g. `child` (`pg_realize::Realizer::realize`).
    gloss: String,
    /// False when the realizer only partially covered the analysis's features.
    complete: bool,
    /// Leftover feature tags the realizer couldn't render into `gloss` (empty when `complete`).
    residue: Vec<String>,
    /// One entry per surface morpheme, same order as `pg_realize::GlossBundle.tokens`: each morpheme's `<Property name="ID">` value if it has one, `None` otherwise; for a FieldWorks-converted grammar this is the LCM Hvo the `LexicalDataDump` sidecar is keyed by.
    morpheme_ids: Vec<Option<String>>,
}

/// One piece of the text: a word with the session's verdict on it, or whitespace and punctuation passed through.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct TokenOut {
    /// `"word"` for a token that was checked, `"other"` for whitespace/punctuation/digits passed through verbatim.
    kind: &'static str,
    /// Original surface text, unchanged; concatenating every token's `text` in order reconstructs the input exactly.
    text: String,
    #[serde(flatten)]
    verdict: Option<WordVerdict>,
    /// One per analysis of `verdict`; empty for `"other"` tokens.
    glosses: Vec<Gloss>,
    /// Wall-clock milliseconds this call spent checking the word; `0.0` for an `"other"` token.
    check_ms: f64,
}

#[derive(Serialize)]
struct AnalyzeTextResult {
    tokens: Vec<TokenOut>,
}

fn glosses_of(
    grammar: &Grammar,
    realize_map: &RealizeMap,
    realizer: &TableRealizer,
    lower: &str,
    analyses: &[WordAnalysis],
) -> Vec<Gloss> {
    analyses
        .iter()
        .map(|wa| {
            let bundle = gloss_bundle(grammar, wa);
            let leipzig_tag = leipzig(&bundle, lower);
            let ir = to_ir(&bundle, realize_map, lower);
            let realization = realizer.realize(&ir);
            let morpheme_ids = bundle
                .tokens
                .iter()
                .map(|t| {
                    t.properties
                        .iter()
                        .find(|(k, _)| k == "ID")
                        .map(|(_, v)| v.clone())
                })
                .collect();
            Gloss {
                leipzig: leipzig_tag,
                gloss: realization.text,
                complete: realization.complete,
                residue: realization.residue,
                morpheme_ids,
            }
        })
        .collect()
}

/// A loaded grammar plus the (grammar-independent) English realization pipeline, kept together so
/// JS makes one object per grammar and calls `PanGlossGrammar::analyze_text` on it repeatedly.
#[wasm_bindgen]
pub struct PanGlossGrammar {
    session: Session,
    realize_map: RealizeMap,
    realizer: TableRealizer,
}

/// Every affix-morpheme `<Gloss>` string in `grammar` (`AffixProcess`/`Realizational` rules' own morpheme gloss, never lexical-entry root glosses); this is the vocabulary `pg_realize::infer_english` matches its English alias table against, where a root gloss like "house" would only ever add noise.
fn affix_glosses(grammar: &Grammar) -> Vec<String> {
    grammar
        .mrules
        .iter()
        .filter_map(|mrule| match mrule {
            MorphRuleDef::AffixProcess(def) => Some(def.morpheme),
            MorphRuleDef::Realizational(def) => Some(def.morpheme),
            MorphRuleDef::Compounding(_) => None,
        })
        .filter_map(|morpheme_id| grammar.morphemes.get(morpheme_id.0 as usize))
        .filter_map(|info| info.gloss.clone())
        .collect()
}

/// Build the `RealizeMap` a `PanGlossGrammar` should use: start from `pg_realize::infer_english` over the grammar's affix-morpheme glosses, then, if `realize_toml` is non-empty, parse it and let it override the base per-key (sidecar wins).
fn build_realize_map(grammar: &Grammar, realize_toml: Option<&str>) -> Result<RealizeMap, JsValue> {
    let glosses = affix_glosses(grammar);
    let mut map = pg_realize::infer_english(glosses.iter().map(String::as_str));
    if let Some(text) = realize_toml {
        if !text.trim().is_empty() {
            let sidecar = RealizeMap::parse(text).map_err(|e| js_err("parse realize-map", &e))?;
            map.extend_overriding(sidecar);
        }
    }
    Ok(map)
}

#[wasm_bindgen]
impl PanGlossGrammar {
    /// `xml` is a HermitCrab grammar document (`<HermitCrabInput>...`, e.g. the output of
    /// FieldWorks' `GenerateHCConfig.exe`, or `pg_grammar`'s own test fixtures). `realize_toml` is
    /// the optional per-grammar `pg_realize::RealizeMap` sidecar (`samples/data/*-realize.toml`'s
    /// format) — pass `None`/empty when a grammar has no sidecar; `pg_realize` already degrades
    /// gracefully to Leipzig-only glosses in that case (e.g. today's Sena sample).
    #[wasm_bindgen(constructor)]
    pub fn new(xml: &str, realize_toml: Option<String>) -> Result<PanGlossGrammar, JsValue> {
        Self::with_policy(xml, realize_toml, EngineConfig::browser())
    }

    /// `new` with no attempt or work limit, for a deployed grammar the host trusts: a pathological
    /// word runs until it finishes and blocks the calling thread, so run this off the UI thread.
    #[wasm_bindgen(js_name = withoutWorkLimits)]
    pub fn without_work_limits(
        xml: &str,
        realize_toml: Option<String>,
    ) -> Result<PanGlossGrammar, JsValue> {
        Self::with_policy(xml, realize_toml, EngineConfig::without_limits())
    }

    /// Construct with a counted per-word memory ceiling in MiB; zero is unbounded.
    #[wasm_bindgen(js_name = withWordMemCap)]
    pub fn with_word_mem_cap(
        xml: &str,
        realize_toml: Option<String>,
        mib: u32,
    ) -> Result<PanGlossGrammar, JsValue> {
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
        Self::with_policy(xml, realize_toml, policy)
    }

    fn with_policy(
        xml: &str,
        realize_toml: Option<String>,
        config: EngineConfig,
    ) -> Result<PanGlossGrammar, JsValue> {
        let session = Session::open_hc_xml(xml, config).map_err(|e| js_err("load grammar", &e))?;
        let realizer =
            TableRealizer::new().map_err(|e| js_err("load embedded English table", &e))?;
        let realize_map = build_realize_map(session.grammar(), realize_toml.as_deref())?;
        session
            .lexicon()
            .map_err(|e| js_err("initialize supplied lexicon", &e))?;
        Ok(PanGlossGrammar {
            session,
            realize_map,
            realizer,
        })
    }

    /// Tokenizes `text` and checks every word token through the session's word verdict, returning
    /// `{ tokens }` (see `AnalyzeTextResult`): each word carries its `status`, analyses and stop flags, and the
    /// glosses the realizer makes of each analysis. A word the grammar has no analysis for has none, never a
    /// guessed one: a guessed root is not evidence that a word is valid.
    ///
    /// The session keeps the verdicts of the current lexicon revision, so re-analyzing text that shares vocabulary
    /// only pays for new words, and a root added through any adapter changes the next answer.
    ///
    /// `profile` is a serialized `pg-analyzer` segmentation profile and is required: null or undefined
    /// is an error, because an empty profile would split words at apostrophes, U+2019, ZWJ and ZWNJ.
    #[wasm_bindgen(js_name = analyzeText)]
    pub fn analyze_text(&self, text: &str, profile: JsValue) -> Result<JsValue, JsValue> {
        let supplied_profile: Option<pg_analyzer::SegmentationProfile> =
            if profile.is_null() || profile.is_undefined() {
                None
            } else {
                Some(
                    serde_wasm_bindgen::from_value(profile)
                        .map_err(|e| JsValue::from_str(&e.to_string()))?,
                )
            };
        let pieces =
            segment_text(text, supplied_profile.as_ref()).map_err(|e| JsValue::from_str(&e))?;
        let mut tokens: Vec<TokenOut> = Vec::new();
        for piece in pieces {
            tokens.push(match piece {
                Piece::Other(s) => TokenOut {
                    kind: "other",
                    text: s.to_string(),
                    verdict: None,
                    glosses: Vec::new(),
                    check_ms: 0.0,
                },
                Piece::Word(word) => {
                    let start = Instant::now();
                    let verdict = self.session.check_word(
                        word,
                        &CallCtx {
                            cancel: &CancelToken::new(),
                        },
                    );
                    let check_ms = start.elapsed().as_secs_f64() * 1000.0;
                    let glosses = glosses_of(
                        self.session.grammar(),
                        &self.realize_map,
                        &self.realizer,
                        word,
                        &verdict.structured,
                    );
                    TokenOut {
                        kind: "word",
                        text: word.to_string(),
                        verdict: Some(WordVerdict::clone(&verdict)),
                        glosses,
                        check_ms,
                    }
                }
            });
        }
        // `serde-wasm-bindgen`'s default turns a Rust map into a JS `Map`; json-compatible keeps objects plain.
        to_js(&AnalyzeTextResult { tokens })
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

    /// The session's verdict on one word, as `analyzeText` reports it for a word token, without the glosses.
    #[wasm_bindgen(js_name = analyzeWord)]
    pub fn analyze_word(&self, word: &str) -> Result<JsValue, JsValue> {
        to_js(&WordVerdict::clone(&self.session.check_word(
            word,
            &CallCtx {
                cancel: &CancelToken::new(),
            },
        )))
    }
}

impl PanGlossGrammar {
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

fn api_error(code: &str, message: &str) -> pg_lexicon::StructuredError {
    pg_lexicon::StructuredError {
        code: code.into(),
        message: message.into(),
        details: serde_json::Value::Null,
    }
}

/// The wasm-bindgen-facing handle for a validated `.pgpack` artifact.
/// Construction runs `pack::load_pack`: the
/// container's own structural validation, then ADR 0004's `required ⊆ provided` runtime-feature
/// containment check against this build's own `pack::provided_runtime_features` -- replacing
/// what would otherwise be a monolithic engine-compatibility-identifier equality check. A pack
/// requiring a runtime feature this build does not provide is refused here with a typed
/// `pack_incompatible_runtime_features` diagnostic (see `pack_load_err_to_js`), never a crash.
///
/// Every getter below is a read-only view over the manifest `pack::load_pack` already accepted;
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
        let loaded = pack::load_pack(bytes).map_err(pack_load_err_to_js)?;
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

enum Piece<'a> {
    Word(&'a str),
    Other(&'a str),
}

/// Split `text` into word and other pieces with `pg_analyzer::analyze`. A missing profile is an error: an empty one would split at apostrophes, U+2019, ZWJ and ZWNJ that the writing system may configure as word-forming (ADR 0011).
fn segment_text<'a>(
    text: &'a str,
    profile: Option<&pg_analyzer::SegmentationProfile>,
) -> Result<Vec<Piece<'a>>, String> {
    let Some(profile) = profile else {
        return Err(
            "analyzeText requires a segmentation profile derived from the writing system (as `pangloss analyze-text --profile`); there is no default"
                .into(),
        );
    };
    let result = pg_analyzer::analyze(text, pg_analyzer::ProfileInput::Profile(profile), &[])?;
    let mut pieces = Vec::new();
    let mut previous = 0;
    for word in &result.occurrences {
        if previous < word.utf8[0] {
            pieces.push(Piece::Other(&text[previous..word.utf8[0]]));
        }
        pieces.push(Piece::Word(&text[word.utf8[0]..word.utf8[1]]));
        previous = word.utf8[1];
    }
    if previous < text.len() {
        pieces.push(Piece::Other(&text[previous..]));
    }
    Ok(pieces)
}

#[cfg(test)]
mod tests;
