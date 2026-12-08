//! Browser entry point for the PanGloss demo (`PanGloss-demo`, a sibling repo): a thin
//! `wasm-bindgen` wrapper over the existing `pg-grammar` / `pg-parse` / `pg-realize` pipeline.
//! Mirrors `pg-cli`'s `parse --gloss --natural-gloss=eng` glue (`pg-cli/src/main.rs`
//! `print_realize_lines`) but for a whole run of text at once, tokenized here rather than one
//! word at a time on a command line.
//!
#![forbid(unsafe_code)]

use std::collections::HashMap;
use std::sync::Arc;

use pg_grammar::model::{Grammar, MorphRuleDef};
use pg_parse::EngineConfig;
use pg_parse::WordAnalysis;
use pg_realize::{gloss_bundle, leipzig, to_ir, RealizeMap, Realizer, TableRealizer};
use pg_service::Session;
use serde::{Deserialize, Serialize};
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

#[derive(Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
struct AnalysisOut {
    /// Leipzig-style gloss, e.g. `1-child` (`pg_realize::leipzig`).
    leipzig: String,
    /// Natural-English realization text, e.g. `child` (`pg_realize::Realizer::realize`).
    gloss: String,
    /// False when the realizer only partially covered the analysis's features.
    complete: bool,
    /// Leftover feature tags the realizer couldn't render into `gloss` (empty when `complete`).
    residue: Vec<String>,
    /// True if this analysis came from the guess-root fallback (word absent from the lexicon).
    guessed: bool,
    provenance: pg_parse::AnalysisProvenance,
    /// One entry per surface morpheme, same order as `pg_realize::GlossBundle.tokens`: each morpheme's `<Property name="ID">` value if it has one, `None` otherwise; for a FieldWorks-converted grammar this is the LCM Hvo the `LexicalDataDump` sidecar is keyed by.
    morpheme_ids: Vec<Option<String>>,
}

/// Everything about a parsed word that's deterministic for a given (grammar, exact authored word) pair, safe to cache and replay without re-running the morpher; kept separate from `TokenOut`, which also carries call-specific bookkeeping that must not be cached.
#[derive(Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
struct CachedWord {
    /// Overlay revision that produced this record; a caller-provided record is reusable only when it exactly matches the handle's current revision.
    overlay_revision: pg_lexicon::Revision,
    /// Every surviving analysis, in `ParseOutcome.structured` order (first is what the view stacks under the word); empty for words with no surviving analysis at all.
    analyses: Vec<AnalysisOut>,
    /// `ParseOutcome.capped`: the analysis cascade hit its work cap before exhausting search.
    capped: bool,
    /// The per-word retained parser-state memory budget interrupted the search; `capped` is also true.
    #[serde(default)]
    word_mem_capped: bool,
    /// `ParseOutcome.invalid_shape`: the word contains characters outside the grammar's orthography, so it was never run through the cascade.
    invalid_shape: bool,
    /// `ParseOutcome.candidates_generated`: total synthesis candidates the parser produced before the validity/match gate, win or lose.
    candidates_generated: usize,
    /// `ParseOutcome.structured.len()`: the subset of `candidates_generated` that survived the gate and became an entry in `analyses`.
    candidates_accepted: usize,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct TokenOut {
    /// `"word"` for a token that went through morphological analysis, `"other"` for whitespace/punctuation/digits passed through verbatim.
    kind: &'static str,
    /// Original surface text, unchanged; concatenating every token's `text` in order reconstructs the input exactly.
    text: String,
    /// Every surviving analysis, in `ParseOutcome.structured` order; empty for `"other"` tokens and for words with no surviving analysis at all.
    analyses: Vec<AnalysisOut>,
    /// `ParseOutcome.capped`: the analysis cascade hit its work cap before exhausting search.
    capped: bool,
    /// The per-word retained parser-state memory budget interrupted the search; `capped` is also true.
    word_mem_capped: bool,
    /// `ParseOutcome.invalid_shape`: the word contains characters outside the grammar's orthography, so it was never run through the cascade.
    invalid_shape: bool,
    /// See `CachedWord::candidates_generated`. `0` for `"other"` tokens.
    candidates_generated: usize,
    /// See `CachedWord::candidates_accepted`. `0` for `"other"` tokens.
    candidates_accepted: usize,
    /// Wall-clock milliseconds this call spent in `Morpher::parse_word_opts` for this word; `0.0` for a cache hit or an `"other"` token.
    parse_ms: f64,
    /// True if this word's result came from the `cache` argument to `PanGlossGrammar::analyze_text` rather than a fresh parse; always `false` for `"other"` tokens.
    from_cache: bool,
}

/// Return value of `PanGlossGrammar::analyze_text`: the token stream to render, plus every newly-parsed word's `CachedWord`, keyed by surface form, for the caller to merge into its persistent cache; words already present in the `cache` argument aren't echoed back.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AnalyzeTextResult {
    tokens: Vec<TokenOut>,
    new_cache_entries: HashMap<String, CachedWord>,
}

/// Build one `CachedWord` from a list of confirmed analyses plus the diagnostic fields carried by the runtime, so the gloss/leipzig/realize construction is written once.
struct CacheAnalysis {
    structured: Vec<WordAnalysis>,
    capped: bool,
    word_mem_capped: bool,
    invalid_shape: bool,
    candidates_generated: usize,
    overlay_revision: pg_lexicon::Revision,
}

fn build_cached_word(
    grammar: &Grammar,
    realize_map: &RealizeMap,
    realizer: &TableRealizer,
    lower: &str,
    analysis: CacheAnalysis,
) -> CachedWord {
    let analyses: Vec<AnalysisOut> = analysis
        .structured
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
            AnalysisOut {
                leipzig: leipzig_tag,
                gloss: realization.text,
                complete: realization.complete,
                residue: realization.residue,
                guessed: wa.guessed,
                provenance: wa.provenance.clone(),
                morpheme_ids,
            }
        })
        .collect();
    CachedWord {
        overlay_revision: analysis.overlay_revision,
        candidates_accepted: analyses.len(),
        analyses,
        capped: analysis.capped,
        word_mem_capped: analysis.word_mem_capped,
        invalid_shape: analysis.invalid_shape,
        candidates_generated: analysis.candidates_generated,
    }
}

/// A loaded grammar plus the (grammar-independent) English realization pipeline, kept together so
/// JS makes one object per grammar and calls `PanGlossGrammar::analyze_text` on it repeatedly.
#[wasm_bindgen]
pub struct PanGlossGrammar {
    session: Session,
    runtime: pg_lexicon::SuppliedLexiconRuntime,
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
        let runtime = pg_lexicon::SuppliedLexiconRuntime::with_policy(
            Arc::clone(session.grammar_arc()),
            xml,
            config,
        )
        .map_err(|e| js_err("initialize supplied lexicon", &e))?;
        Ok(PanGlossGrammar {
            session,
            runtime,
            realize_map,
            realizer,
        })
    }

    /// Tokenizes `text` and runs every word token through the full analyze -> gloss -> realize
    /// pipeline, returning `{ tokens, newCacheEntries }` (see `AnalyzeTextResult`). Unknown words
    /// still produce a guessed-root analysis (`ParseOptions::with_guess_root(true)`) rather than an
    /// empty `analyses` array — showing the guess path is part of what the demo is for, not a
    /// fallback to hide.
    ///
    /// `cache` is a JS object (or `undefined`/`null`) mapping an exact surface word to a previously
    /// returned `CachedWord` (i.e. the accumulated `newCacheEntries` of every prior call, merged
    /// by the caller) — words present there skip re-analysis entirely and are replayed verbatim,
    /// so re-analyzing the same chapter (or any text sharing vocabulary with one already seen)
    /// only pays the parse cost for genuinely new words. The cache is keyed per-grammar by
    /// construction (it's only ever passed to the same `PanGlossGrammar` instance the caller got
    /// it from), so callers don't need to namespace it themselves.
    ///
    /// `profile` is a serialized `pg-analyzer` segmentation profile and is required: null or undefined
    /// is an error, because an empty profile would split words at apostrophes, U+2019, ZWJ and ZWNJ.
    ///
    #[wasm_bindgen(js_name = analyzeText)]
    pub fn analyze_text(
        &mut self,
        text: &str,
        cache: JsValue,
        profile: JsValue,
    ) -> Result<JsValue, JsValue> {
        let cache: HashMap<String, CachedWord> = if cache.is_undefined() || cache.is_null() {
            HashMap::new()
        } else {
            serde_wasm_bindgen::from_value(cache).map_err(|e| JsValue::from_str(&e.to_string()))?
        };

        let mut new_cache_entries: HashMap<String, CachedWord> = HashMap::new();

        let mut tokens: Vec<TokenOut> = Vec::new();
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
        for piece in pieces {
            let token = match piece {
                Piece::Other(s) => TokenOut {
                    kind: "other",
                    text: s.to_string(),
                    analyses: Vec::new(),
                    capped: false,
                    word_mem_capped: false,
                    invalid_shape: false,
                    candidates_generated: 0,
                    candidates_accepted: 0,
                    parse_ms: 0.0,
                    from_cache: false,
                },
                Piece::Word(word) => {
                    // Machine/LibLCM lexical identity is writing-system aware; preserve the authored token exactly.
                    let lexical = word.to_string();

                    let current_revision = self.runtime.snapshot().revision().clone();
                    let (cached, from_cache, parse_ms) = if let Some(hit) = cache
                        .get(&lexical)
                        .filter(|hit| hit.overlay_revision == current_revision)
                    {
                        (hit.clone(), true, 0.0)
                    } else {
                        let start = Instant::now();
                        // `guess_fallback: true`, explicit and load-bearing: unlike the FFI wire format (which can't mark a guessed analysis), this demo always presents a guess as a guess.
                        let outcome = self.runtime.analyze_word_opts(&lexical, None, true);
                        let structured = outcome.structured;
                        let capped = outcome.capped;
                        let word_mem_capped = outcome.word_mem_capped;
                        let invalid_shape = outcome.invalid_shape;
                        let candidates_generated = outcome.candidates_generated;
                        let overlay_revision = outcome.revision;
                        let elapsed = start.elapsed().as_secs_f64() * 1000.0;
                        let fresh = build_cached_word(
                            self.session.grammar(),
                            &self.realize_map,
                            &self.realizer,
                            &lexical,
                            CacheAnalysis {
                                structured,
                                capped,
                                word_mem_capped,
                                invalid_shape,
                                candidates_generated,
                                overlay_revision,
                            },
                        );
                        new_cache_entries.insert(lexical.clone(), fresh.clone());
                        (fresh, false, elapsed)
                    };

                    TokenOut {
                        kind: "word",
                        text: word.to_string(),
                        analyses: cached.analyses,
                        capped: cached.capped,
                        word_mem_capped: cached.word_mem_capped,
                        invalid_shape: cached.invalid_shape,
                        candidates_generated: cached.candidates_generated,
                        candidates_accepted: cached.candidates_accepted,
                        parse_ms,
                        from_cache,
                    }
                }
            };
            tokens.push(token);
        }

        let result = AnalyzeTextResult {
            tokens,
            new_cache_entries,
        };
        // Default serde-wasm-bindgen serializes a Rust `HashMap` as a JS `Map`, but `new_cache_entries` must come back as a plain object so the caller can `Object.assign` it into its own cache.
        let serializer = serde_wasm_bindgen::Serializer::json_compatible();
        result
            .serialize(&serializer)
            .map_err(|e| JsValue::from_str(&e.to_string()))
    }

    #[wasm_bindgen(js_name = classCatalog)]
    pub fn class_catalog(&self) -> Result<JsValue, JsValue> {
        let snapshot = self.runtime.snapshot();
        to_js(&CatalogOut {
            signatures: self.runtime.catalog().signatures(),
            revision: snapshot.revision(),
        })
    }

    #[wasm_bindgen(js_name = addSuppliedEntry)]
    pub fn add_supplied_entry(&self, request: JsValue) -> Result<JsValue, JsValue> {
        to_js(&self.runtime.add(from_js(request)?).map_err(structured_js)?)
    }

    #[wasm_bindgen(js_name = getSuppliedEntry)]
    pub fn get_supplied_entry(&self, id: &str) -> Result<JsValue, JsValue> {
        let id = pg_lexicon::EntryId::parse(id).map_err(structured_js)?;
        let entry = self
            .runtime
            .get(&id)
            .ok_or_else(|| structured_js(api_error("entry_not_found", "entry not found")))?;
        to_js(&entry)
    }

    #[wasm_bindgen(js_name = listSuppliedEntries)]
    pub fn list_supplied_entries(&self) -> Result<JsValue, JsValue> {
        to_js(&self.runtime.list())
    }

    #[wasm_bindgen(js_name = searchSuppliedEntries)]
    pub fn search_supplied_entries(&self, request: JsValue) -> Result<JsValue, JsValue> {
        let request: pg_lexicon::SearchRequest = from_js(request)?;
        to_js(&self.runtime.search(&request))
    }

    #[wasm_bindgen(js_name = updateSuppliedEntry)]
    pub fn update_supplied_entry(&self, request: JsValue) -> Result<JsValue, JsValue> {
        to_js(
            &self
                .runtime
                .update(from_js(request)?)
                .map_err(structured_js)?,
        )
    }

    #[wasm_bindgen(js_name = removeSuppliedEntry)]
    pub fn remove_supplied_entry(&self, request: JsValue) -> Result<JsValue, JsValue> {
        to_js(
            &self
                .runtime
                .remove(from_js(request)?)
                .map_err(structured_js)?,
        )
    }

    #[wasm_bindgen(js_name = clearSuppliedEntries)]
    pub fn clear_supplied_entries(&self, request: JsValue) -> Result<JsValue, JsValue> {
        to_js(
            &self
                .runtime
                .clear(from_js(request)?)
                .map_err(structured_js)?,
        )
    }

    #[wasm_bindgen(js_name = setGlossLanguage)]
    pub fn set_gloss_language(&self, request: JsValue) -> Result<JsValue, JsValue> {
        to_js(
            &self
                .runtime
                .set_gloss_language(from_js(request)?)
                .map_err(structured_js)?,
        )
    }

    #[wasm_bindgen(js_name = setEntryAuthority)]
    pub fn set_entry_authority(&self, request: JsValue) -> Result<JsValue, JsValue> {
        to_js(
            &self
                .runtime
                .set_authority(from_js(request)?)
                .map_err(structured_js)?,
        )
    }

    #[wasm_bindgen(js_name = exportSuppliedLexicon)]
    pub fn export_supplied_lexicon(&self) -> Result<JsValue, JsValue> {
        to_js(&self.runtime.export_document())
    }

    #[wasm_bindgen(js_name = importSuppliedLexicon)]
    pub fn import_supplied_lexicon(&self, request: JsValue) -> Result<JsValue, JsValue> {
        to_js(
            &self
                .runtime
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
        let matrix =
            pg_lexicon::classify(self.session.grammar_arc(), self.runtime.catalog(), request)
                .map_err(structured_js)?;
        to_js(&matrix)
    }

    #[wasm_bindgen(js_name = analyzeWord)]
    pub fn analyze_word(&mut self, word: &str) -> Result<JsValue, JsValue> {
        let outcome = self.analyze_unified(word);
        to_js(&UnifiedAnalysisOut::from(outcome))
    }
}

impl PanGlossGrammar {
    /// The owned session every service op runs on, for the Rust tests that replay the shared transcripts below the bindgen shim.
    pub fn session(&self) -> &Session {
        &self.session
    }

    /// `guess_fallback: true` keeps every guess this crate returns marked in `UnifiedAnalysisOut`.
    fn analyze_unified(&mut self, word: &str) -> pg_lexicon::UnifiedAnalysis {
        self.runtime.analyze_word_opts(word, None, true)
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CatalogOut<'a> {
    signatures: &'a [pg_lexicon::ClassSignature],
    revision: &'a pg_lexicon::Revision,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct UnifiedAnalysisOut {
    analyses: Vec<(String, String)>,
    structured: Vec<StructuredAnalysisOut>,
    capped: bool,
    /// The per-word retained parser-state memory budget interrupted the search; `capped` is also true.
    word_mem_capped: bool,
    invalid_shape: bool,
    timed_out: bool,
    guessed: bool,
    candidates_generated: usize,
    revision: pg_lexicon::Revision,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct StructuredAnalysisOut {
    morpheme_ids: Vec<u32>,
    root_morpheme_index: i32,
    pos_id: Option<u32>,
    guessed: bool,
    provenance: pg_parse::AnalysisProvenance,
    supplied_root: Option<pg_parse::SuppliedRoot>,
}

impl From<pg_lexicon::UnifiedAnalysis> for UnifiedAnalysisOut {
    fn from(value: pg_lexicon::UnifiedAnalysis) -> Self {
        Self {
            analyses: value.analyses,
            structured: value
                .structured
                .into_iter()
                .map(|analysis| StructuredAnalysisOut {
                    morpheme_ids: analysis.morpheme_ids,
                    root_morpheme_index: analysis.root_morpheme_index,
                    pos_id: analysis.pos_id,
                    guessed: analysis.guessed,
                    provenance: analysis.provenance,
                    supplied_root: analysis.supplied_root,
                })
                .collect(),
            capped: value.capped,
            word_mem_capped: value.word_mem_capped,
            invalid_shape: value.invalid_shape,
            timed_out: value.timed_out,
            guessed: value.guessed,
            candidates_generated: value.candidates_generated,
            revision: value.revision,
        }
    }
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
