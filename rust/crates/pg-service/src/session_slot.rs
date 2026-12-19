//! Per-grammar slots, language binding, multi-grammar identity hashes, and `ready.grammars` entries.

use std::sync::{Arc, OnceLock, RwLock};

use pg_analyzer::{DictionaryPack, SegmentationProfile};
use pg_grammar::model::Grammar;
use pg_grammar::stats_identity::StatsIdentityCatalog;
use pg_lexicon::{Revision, StructuredError, SuppliedLexiconRuntime};
use pg_parse::{EngineConfig, Morpher, ParseOptions};
use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::envelope::{ErrorBody, ErrorCode, Limits};
use crate::feature_abbr::FeatureAbbreviations;
use crate::rich_trace::TraceMetadata;
use crate::session::{
    Engine, GrammarIdParts, GrammarSource, LoadReport, LoadTiming, ParseView, WritingSystems,
};

/// One grammar supplied to [`crate::Session::open_multi`].
pub struct GrammarInput {
    pub grammar: Arc<Grammar>,
    pub source: GrammarSource,
    pub config: EngineConfig,
    pub report: LoadReport,
    /// Explicit language tag (`--grammar <lang>=<path>`), overriding the grammar's vernacular writing systems.
    pub language_override: Option<String>,
}

/// One grammar resident in a multi-grammar session (`ready.grammars[]`).
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct GrammarEntry {
    /// `pg1:<semantic>:<writingSystems>:<engineBuild>`.
    pub grammar_id: String,
    pub grammar_id_parts: GrammarIdParts,
    /// Ordered language tags bound to this grammar (explicit `--grammar` tag or project vernacular writing systems).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub languages: Vec<String>,
    /// True on the primary grammar (`grammars[0]`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<bool>,
    /// Per-grammar `configHash`.
    pub config_hash: String,
    /// Per-grammar `inputsStamp` covering this grammar, its lexicon, and its spelling marks / word lists.
    pub inputs_stamp: String,
    /// This grammar's writing systems, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub writing_systems: Option<WritingSystems>,
    pub has_script_inventory: bool,
    pub diagnostics: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timing: Option<LoadTiming>,
}

/// The writing systems a `segment` request may name, each with the profile that decides its word-forming characters.
pub(crate) struct Segmentation {
    /// Vernacular tags then analysis tags, the default first. Empty for a grammar with no writing systems.
    pub(crate) systems: Vec<(String, SegmentationProfile)>,
    /// What a grammar with no writing systems answers with: the Unicode word categories alone.
    pub(crate) baseline: SegmentationProfile,
    /// The default vernacular writing system (or explicit override). `None` for an unlabelled grammar with no writing systems.
    pub(crate) vernacular: Option<String>,
}

impl Segmentation {
    pub(crate) fn new(metadata: &TraceMetadata, language_override: Option<&str>) -> Self {
        let baseline = SegmentationProfile::from_word_forming("unicode-14", []);
        let mut systems: Vec<(String, SegmentationProfile)> = Vec::new();
        let exemplar_profile = |tag: &str| {
            if !metadata.exemplar_characters.is_empty() {
                SegmentationProfile::from_word_forming(
                    &format!("writing-system:{tag}"),
                    metadata.exemplar_characters.iter().flat_map(|e| e.chars()),
                )
            } else {
                baseline.clone()
            }
        };
        if let Some(tag) = language_override {
            systems.push((tag.to_string(), exemplar_profile(tag)));
        }
        let vern = if language_override.is_some() {
            &[][..]
        } else {
            metadata.vernacular_writing_systems.as_slice()
        };
        let tags = vern.iter().chain(&metadata.analysis_writing_systems);
        for (i, tag) in tags.enumerate() {
            if systems
                .iter()
                .any(|(known, _)| known.eq_ignore_ascii_case(tag))
            {
                continue;
            }
            // Only the default vernacular writing system's LDML exemplars are in the snapshot.
            let profile = if i == 0
                && language_override.is_none()
                && !metadata.vernacular_writing_systems.is_empty()
                && !metadata.exemplar_characters.is_empty()
            {
                exemplar_profile(tag)
            } else {
                baseline.clone()
            };
            systems.push((tag.clone(), profile));
        }
        let vernacular = language_override
            .map(str::to_string)
            .or_else(|| metadata.vernacular_writing_systems.first().cloned());
        Self {
            systems,
            baseline,
            vernacular,
        }
    }
}

/// Ordered, case-insensitive-deduped bound tags; an explicit override replaces vernacular writing systems.
pub(crate) fn compute_bound_languages(
    metadata: &TraceMetadata,
    language_override: Option<&str>,
) -> Vec<String> {
    if let Some(lang) = language_override {
        return vec![lang.to_string()];
    }
    let mut out: Vec<String> = Vec::new();
    for tag in &metadata.vernacular_writing_systems {
        if !out
            .iter()
            .any(|existing| existing.eq_ignore_ascii_case(tag))
        {
            out.push(tag.clone());
        }
    }
    out
}

/// Immutable (plus lazily initialized) state owned by one grammar slot inside a [`crate::Session`].
pub(crate) struct GrammarSlot {
    pub(crate) grammar: Arc<Grammar>,
    pub(crate) morpher: OnceLock<Arc<Morpher>>,
    pub(crate) lexicon: OnceLock<Result<SuppliedLexiconRuntime, StructuredError>>,
    pub(crate) lexicon_source: String,
    pub(crate) training: RwLock<Option<Arc<crate::morpheme_stats::Training>>>,
    pub(crate) config: EngineConfig,
    pub(crate) opts: ParseOptions,
    pub(crate) report: LoadReport,
    pub(crate) script_inventory: OnceLock<crate::script::Inventory>,
    /// Static grammar lexicon trigrams (root allomorphs + affix shapes, never SuppliedRoots).
    pub(crate) static_ngrams: OnceLock<pg_analyzer::NgramProfile>,
    #[cfg(not(test))]
    pub(crate) alphabet: OnceLock<crate::candidates::Alphabet>,
    pub(crate) identities: OnceLock<StatsIdentityCatalog>,
    pub(crate) feature_abbreviations: FeatureAbbreviations,
    pub(crate) lexicon_search_rows: OnceLock<Vec<crate::ops::lexicon_search::IndexedRow>>,
    pub(crate) grammar_id_parts: GrammarIdParts,
    pub(crate) grammar_id: String,
    pub(crate) config_hash: String,
    pub(crate) static_inputs_hash: String,
    pub(crate) segmentation: Segmentation,
    pub(crate) bound_languages: Vec<String>,
    #[cfg(feature = "screen-runtime")]
    pub(crate) screens: Arc<crate::screen::builds::ScreenBuilds>,
}

impl GrammarSlot {
    pub(crate) fn new(input: GrammarInput, engine: &Engine, ceilings: &Limits) -> Self {
        let GrammarInput {
            grammar,
            source,
            config,
            report,
            language_override,
        } = input;
        let grammar_id_parts = GrammarIdParts::new(&source, engine);
        let guess_roots = config.guess.unwrap_or(grammar.guess_roots);
        let identity = ConfigIdentity {
            limits: ceilings,
            guess_roots,
            remove_redundant_deletion_unapplications: config.redundant_deletions.unwrap_or(true),
            engine_overrides: config.identity_overrides(),
            dictionaries: Vec::new(),
        };
        let segmentation = Segmentation::new(&report.metadata, language_override.as_deref());
        let bound_languages =
            compute_bound_languages(&report.metadata, language_override.as_deref());
        let config_hash = hash_config(&identity);
        let grammar_id = grammar_id_parts.id();
        let feature_abbreviations = FeatureAbbreviations::for_grammar(&grammar);
        let static_inputs_hash = compute_static_inputs_hash(
            &grammar_id,
            &config_hash,
            &segmentation,
            &report.metadata,
            &[],
        );
        #[cfg(feature = "screen-runtime")]
        let screens = crate::screen::builds::ScreenBuilds::new(
            Arc::clone(&grammar),
            crate::screen::BuildLimits::default().bytes,
        );
        Self {
            opts: ParseOptions::default().with_guess_root(guess_roots),
            grammar,
            morpher: OnceLock::new(),
            lexicon: OnceLock::new(),
            lexicon_source: source.semantic_hash,
            training: RwLock::new(None),
            config,
            report,
            script_inventory: OnceLock::new(),
            static_ngrams: OnceLock::new(),
            #[cfg(not(test))]
            alphabet: OnceLock::new(),
            identities: OnceLock::new(),
            feature_abbreviations,
            lexicon_search_rows: OnceLock::new(),
            grammar_id,
            grammar_id_parts,
            config_hash,
            static_inputs_hash,
            segmentation,
            bound_languages,
            #[cfg(feature = "screen-runtime")]
            screens,
        }
    }

    pub(crate) fn matches_language(&self, tag: &str) -> bool {
        self.bound_languages
            .iter()
            .any(|lang| lang.eq_ignore_ascii_case(tag))
    }

    pub(crate) fn matched_language(&self, tag: &str) -> Option<&str> {
        self.bound_languages
            .iter()
            .find(|lang| lang.eq_ignore_ascii_case(tag))
            .map(String::as_str)
    }

    pub(crate) fn grammar_morpher(&self) -> &Arc<Morpher> {
        self.morpher
            .get_or_init(|| Arc::new(self.config.build(Arc::clone(&self.grammar))))
    }

    pub(crate) fn lexicon(&self) -> Result<&SuppliedLexiconRuntime, StructuredError> {
        self.lexicon
            .get_or_init(|| {
                SuppliedLexiconRuntime::with_policy(
                    Arc::clone(&self.grammar),
                    &self.lexicon_source,
                    self.config,
                )
            })
            .as_ref()
            .map_err(Clone::clone)
    }

    pub(crate) fn lexicon_revision(&self) -> Revision {
        if let Some(Ok(lexicon)) = self.lexicon.get() {
            return lexicon.snapshot().revision().clone();
        }
        Revision::initial()
    }

    pub(crate) fn lexicon_content_hash(&self) -> String {
        match self.lexicon.get() {
            Some(Ok(lexicon)) => lexicon.snapshot().active_content_hash().to_string(),
            _ => pg_lexicon::empty_active_content_hash().to_string(),
        }
    }

    pub(crate) fn parse_view(&self) -> ParseView {
        if let Some(Ok(lexicon)) = self.lexicon.get() {
            let snapshot = lexicon.snapshot();
            let morpher = if snapshot.has_roots() {
                lexicon.morpher(&snapshot)
            } else {
                Arc::clone(self.grammar_morpher())
            };
            let overridden = pg_lexicon::active_override_ids(snapshot.entries());
            return ParseView {
                revision: snapshot.revision().clone(),
                morpher,
                overridden,
                lexicon_hash: snapshot.active_content_hash().to_string(),
            };
        }
        ParseView {
            revision: Revision::initial(),
            morpher: Arc::clone(self.grammar_morpher()),
            overridden: Vec::new(),
            lexicon_hash: pg_lexicon::empty_active_content_hash().to_string(),
        }
    }

    pub(crate) fn lexicon_snapshot(&self) -> Option<Arc<pg_lexicon::LexiconSnapshot>> {
        let Some(Ok(lexicon)) = self.lexicon.get() else {
            return None;
        };
        let snapshot = lexicon.snapshot();
        snapshot.has_roots().then_some(snapshot)
    }

    pub(crate) fn diagnostics(&self) -> Value {
        if self.report.diagnostics.is_null() {
            Value::Array(Vec::new())
        } else {
            self.report.diagnostics.clone()
        }
    }

    pub(crate) fn training(&self) -> Option<Arc<crate::morpheme_stats::Training>> {
        self.training
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    pub(crate) fn replace_training(
        &self,
        training: Option<crate::morpheme_stats::Training>,
    ) -> bool {
        let mut held = self
            .training
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let new = training.map(Arc::new);
        let changed = match (&*held, &new) {
            (None, None) => false,
            (Some(a), Some(b)) => **a != **b,
            _ => true,
        };
        if changed {
            *held = new;
        }
        changed
    }

    pub(crate) fn entry(
        &self,
        default: bool,
        marks: &crate::SpellingMarks,
        lists: &crate::HeldWordLists,
        has_script_inventory: bool,
        text_policy_sha256: Option<&str>,
    ) -> GrammarEntry {
        let inputs_stamp = compute_slot_inputs_stamp(
            &self.static_inputs_hash,
            &self.bound_languages,
            marks,
            lists,
            &self.lexicon_content_hash(),
            text_policy_sha256,
        );
        GrammarEntry {
            grammar_id: self.grammar_id.clone(),
            grammar_id_parts: self.grammar_id_parts.clone(),
            languages: self.bound_languages.clone(),
            default: default.then_some(true),
            config_hash: self.config_hash.clone(),
            inputs_stamp,
            writing_systems: WritingSystems::from_metadata(&self.report.metadata),
            has_script_inventory,
            diagnostics: self.diagnostics(),
            timing: self.report.timing,
        }
    }
}

/// Validates ADR 0020 uniqueness; refuses unlabelled grammars when `grammars.len() > 1`.
pub(crate) fn validate_grammar_bindings(grammars: &[GrammarSlot]) -> Result<(), ErrorBody> {
    if grammars.is_empty() {
        return Err(ErrorBody::new(
            ErrorCode::BadRequest,
            "at least one grammar is required",
        ));
    }
    if grammars.len() > 1 {
        let mut seen: Vec<(&str, usize)> = Vec::new();
        for (idx, slot) in grammars.iter().enumerate() {
            if slot.bound_languages.is_empty() {
                return Err(ErrorBody::new(
                    ErrorCode::BadRequest,
                    format!(
                        "grammar {} ({}) has no writing systems; in a multi-grammar session give it an explicit tag with --grammar <language>=<path>",
                        idx, slot.grammar_id
                    ),
                )
                .with_field("reason", "language_required")
                .with_field("grammarId", slot.grammar_id.as_str()));
            }
            for lang in &slot.bound_languages {
                if seen.iter().any(|(prev, _)| prev.eq_ignore_ascii_case(lang)) {
                    return Err(ErrorBody::new(
                        ErrorCode::BadRequest,
                        format!(
                            "language {lang:?} already has a spelling source (another grammar); a language has one source, a grammar or a dictionary, never both"
                        ),
                    )
                    .with_field("language", lang.as_str()));
                }
                seen.push((lang.as_str(), idx));
            }
        }
    }
    Ok(())
}

/// The session options that change an answer, hashed into `configHash` (single-grammar shape).
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ConfigIdentity<'a> {
    pub(crate) limits: &'a Limits,
    pub(crate) guess_roots: bool,
    pub(crate) remove_redundant_deletion_unapplications: bool,
    /// Present only when a configuration sets what no host request can: an experiment switch, a capture cap or the final-template override.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) engine_overrides: Option<String>,
    /// The packs the session holds (language and content hash); absent with none, so a session without packs keeps its hash.
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    pub(crate) dictionaries: Vec<(String, &'a str)>,
}

/// Multi-grammar `configHash` identity (used only when `grammars.len() > 1`).
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct MultiConfigIdentity<'a> {
    limits: &'a Limits,
    grammars: Vec<(&'a str, &'a str, Vec<String>)>,
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    dictionaries: Vec<(String, &'a str)>,
}

/// The packs as (lowercased language, content hash) sorted, so the hash does not depend on `--dictionary` order.
pub(crate) fn packs_by_language(packs: &[DictionaryPack]) -> Vec<(String, &str)> {
    let mut named: Vec<(String, &str)> = packs
        .iter()
        .map(|p| {
            (
                p.identity().language.to_ascii_lowercase(),
                p.identity().source_sha256.as_str(),
            )
        })
        .collect();
    named.sort();
    named
}

pub(crate) fn hash_config(identity: &ConfigIdentity<'_>) -> String {
    let config_bytes = serde_json::to_vec(identity).expect("config identity serializes");
    Sha256::digest(config_bytes)
        .iter()
        .take(8)
        .map(|b| format!("{b:02x}"))
        .collect()
}

pub(crate) fn hash_session_config(
    ceilings: &Limits,
    grammars: &[GrammarSlot],
    dictionaries: &[DictionaryPack],
) -> String {
    if grammars.len() == 1 {
        let g = &grammars[0];
        return hash_config(&ConfigIdentity {
            limits: ceilings,
            guess_roots: g.config.guess.unwrap_or(g.grammar.guess_roots),
            remove_redundant_deletion_unapplications: g.config.redundant_deletions.unwrap_or(true),
            engine_overrides: g.config.identity_overrides(),
            dictionaries: packs_by_language(dictionaries),
        });
    }
    let mut entries: Vec<(&str, &str, Vec<String>)> = grammars
        .iter()
        .map(|g| {
            let mut langs: Vec<String> = g
                .bound_languages
                .iter()
                .map(|l| l.to_ascii_lowercase())
                .collect();
            langs.sort();
            (g.grammar_id.as_str(), g.config_hash.as_str(), langs)
        })
        .collect();
    entries.sort();
    let identity = MultiConfigIdentity {
        limits: ceilings,
        grammars: entries,
        dictionaries: packs_by_language(dictionaries),
    };
    let config_bytes = serde_json::to_vec(&identity).expect("multi config identity serializes");
    Sha256::digest(config_bytes)
        .iter()
        .take(8)
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Static session inputs that affect `check` answers, hashed once per session open/dictionary attach.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct StaticCheckInputs<'a> {
    grammar_id: &'a str,
    config_hash: &'a str,
    check_language: Option<&'a str>,
    exemplar_characters: Vec<&'a str>,
    dictionaries: Vec<(&'a str, &'a str)>,
}

pub(crate) fn compute_static_inputs_hash(
    grammar_id: &str,
    config_hash: &str,
    segmentation: &Segmentation,
    metadata: &TraceMetadata,
    dictionaries: &[DictionaryPack],
) -> String {
    let mut exemplar_characters: Vec<&str> = metadata
        .exemplar_characters
        .iter()
        .map(String::as_str)
        .collect();
    exemplar_characters.sort_unstable();
    exemplar_characters.dedup();
    let mut dicts: Vec<(&str, &str)> = dictionaries
        .iter()
        .map(|pack| {
            let id = pack.identity();
            (id.language.as_str(), id.source_sha256.as_str())
        })
        .collect();
    dicts.sort_by(|a, b| {
        a.0.to_ascii_lowercase()
            .cmp(&b.0.to_ascii_lowercase())
            .then_with(|| a.cmp(b))
    });
    let inputs = StaticCheckInputs {
        grammar_id,
        config_hash,
        check_language: segmentation.vernacular.as_deref(),
        exemplar_characters,
        dictionaries: dicts,
    };
    sha256_hex(&serde_json::to_vec(&inputs).expect("static check inputs serialize"))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct MultiStaticCheckInputs<'a> {
    config_hash: &'a str,
    grammars: Vec<&'a str>,
    dictionaries: Vec<(&'a str, &'a str)>,
}

pub(crate) fn compute_session_static_inputs_hash(
    config_hash: &str,
    grammars: &[GrammarSlot],
    dictionaries: &[DictionaryPack],
) -> String {
    if grammars.len() == 1 {
        let g = &grammars[0];
        return compute_static_inputs_hash(
            &g.grammar_id,
            config_hash,
            &g.segmentation,
            &g.report.metadata,
            dictionaries,
        );
    }
    let mut dicts: Vec<(&str, &str)> = dictionaries
        .iter()
        .map(|pack| {
            let id = pack.identity();
            (id.language.as_str(), id.source_sha256.as_str())
        })
        .collect();
    dicts.sort_by(|a, b| {
        a.0.to_ascii_lowercase()
            .cmp(&b.0.to_ascii_lowercase())
            .then_with(|| a.cmp(b))
    });
    let inputs = MultiStaticCheckInputs {
        config_hash,
        grammars: grammars
            .iter()
            .map(|g| g.static_inputs_hash.as_str())
            .collect(),
        dictionaries: dicts,
    };
    sha256_hex(&serde_json::to_vec(&inputs).expect("multi static check inputs serialize"))
}

/// All session inputs that a `check` answer depends on, combined into the opaque `inputsStamp`.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CheckInputsIdentity<'a> {
    static_hash: &'a str,
    spelling_marks: Vec<(String, String)>,
    word_lists: Vec<(&'a str, &'a str)>,
    lexicon_hash: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    text_policy_sha256: Option<&'a str>,
}

pub(crate) fn compute_inputs_stamp(
    static_hash: &str,
    marks: &crate::SpellingMarks,
    lists: &crate::HeldWordLists,
    lexicon_hash: &str,
    text_policy_sha256: Option<&str>,
) -> String {
    let mut spelling_marks: Vec<(String, String)> = marks
        .entries()
        .into_iter()
        .map(|entry| (entry.language, entry.source_sha256))
        .collect();
    spelling_marks.sort_by(|a, b| {
        a.0.to_ascii_lowercase()
            .cmp(&b.0.to_ascii_lowercase())
            .then_with(|| a.cmp(b))
    });
    let identity = CheckInputsIdentity {
        static_hash,
        spelling_marks,
        word_lists: lists.entries(),
        lexicon_hash,
        text_policy_sha256,
    };
    sha256_hex(&serde_json::to_vec(&identity).expect("check inputs identity serializes"))
}

pub(crate) fn compute_slot_inputs_stamp(
    slot_static_hash: &str,
    bound_languages: &[String],
    marks: &crate::SpellingMarks,
    lists: &crate::HeldWordLists,
    lexicon_hash: &str,
    text_policy_sha256: Option<&str>,
) -> String {
    let belongs = |lang: &str| {
        bound_languages.is_empty()
            || bound_languages
                .iter()
                .any(|bound| bound.eq_ignore_ascii_case(lang))
    };
    let mut spelling_marks: Vec<(String, String)> = marks
        .entries()
        .into_iter()
        .filter(|entry| belongs(&entry.language))
        .map(|entry| (entry.language, entry.source_sha256))
        .collect();
    spelling_marks.sort_by(|a, b| {
        a.0.to_ascii_lowercase()
            .cmp(&b.0.to_ascii_lowercase())
            .then_with(|| a.cmp(b))
    });
    let word_lists: Vec<(&str, &str)> = lists
        .entries()
        .into_iter()
        .filter(|(lang, _)| belongs(lang))
        .collect();
    let identity = CheckInputsIdentity {
        static_hash: slot_static_hash,
        spelling_marks,
        word_lists,
        lexicon_hash,
        text_policy_sha256,
    };
    sha256_hex(&serde_json::to_vec(&identity).expect("slot check inputs identity serializes"))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct MultiCheckInputsIdentity<'a> {
    static_hash: &'a str,
    spelling_marks: Vec<(String, String)>,
    word_lists: Vec<(&'a str, &'a str)>,
    lexicon_hashes: Vec<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    text_policy_sha256: Option<&'a str>,
}

pub(crate) fn compute_multi_inputs_stamp(
    static_hash: &str,
    marks: &crate::SpellingMarks,
    lists: &crate::HeldWordLists,
    lexicon_hashes: &[&str],
    text_policy_sha256: Option<&str>,
) -> String {
    if lexicon_hashes.len() == 1 {
        return compute_inputs_stamp(
            static_hash,
            marks,
            lists,
            lexicon_hashes[0],
            text_policy_sha256,
        );
    }
    let mut spelling_marks: Vec<(String, String)> = marks
        .entries()
        .into_iter()
        .map(|entry| (entry.language, entry.source_sha256))
        .collect();
    spelling_marks.sort_by(|a, b| {
        a.0.to_ascii_lowercase()
            .cmp(&b.0.to_ascii_lowercase())
            .then_with(|| a.cmp(b))
    });
    let identity = MultiCheckInputsIdentity {
        static_hash,
        spelling_marks,
        word_lists: lists.entries(),
        lexicon_hashes: lexicon_hashes.to_vec(),
        text_policy_sha256,
    };
    sha256_hex(&serde_json::to_vec(&identity).expect("multi check inputs identity serializes"))
}

pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}
