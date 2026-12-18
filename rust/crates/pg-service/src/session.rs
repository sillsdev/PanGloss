//! What the core holds between requests, and the `ready` record it announces.

use std::sync::{Arc, Mutex, OnceLock, RwLock};

use pg_analyzer::{DictionaryPack, SegmentationProfile};
use pg_grammar::model::Grammar;
use pg_grammar::stats_identity::StatsIdentityCatalog;
use pg_lexicon::{Revision, StructuredError, SuppliedLexiconRuntime};
use pg_parse::{EngineConfig, Morpher, ParseOptions};
use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::envelope::{ErrorBody, ErrorCode, Limits, Op, SCHEMA, SCHEMA_VERSION};
use crate::feature_abbr::FeatureAbbreviations;
use crate::rich_trace::TraceMetadata;

/// The engine that answers: its release and the build it came from.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Engine {
    pub version: String,
    pub build: String,
}

/// Wall-clock milliseconds the loader spent, shown in `ready` and per answer only under `--timing`.
#[derive(Debug, Clone, Copy, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct LoadTiming {
    pub import_ms: u64,
    pub compile_ms: u64,
}

/// The data a grammar was compiled from, as the adapter hashed it; the parts of a [`GrammarIdParts`] the adapter owns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GrammarSource {
    /// SHA-256 hex of the semantic grammar: `Snapshot::grammar_hash()` for an fwdata or snapshot input, and of the
    /// file bytes for HC XML, which has no snapshot. Never of an fwdata file's own bytes or mtime.
    pub semantic_hash: String,
    /// `Snapshot::writing_system_digest()`; `None` for HC XML, which carries no writing systems.
    pub writing_system_digest: Option<String>,
}

/// The three parts of a `grammarId`, so a host can see which one changed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct GrammarIdParts {
    /// The first 32 hex digits of the semantic grammar hash.
    pub semantic: String,
    /// The first 16 hex digits of the writing-system digest, or `none` for a grammar with no writing systems.
    pub writing_systems: String,
    /// The engine release and the first 12 hex digits of its source digest: `0.39.19+0123456789ab`.
    pub engine_build: String,
}

impl GrammarIdParts {
    pub fn new(source: &GrammarSource, engine: &Engine) -> Self {
        let prefix = |hex: &str, n: usize| hex.chars().take(n).collect::<String>();
        // `build` is `pangloss/<version>+<revision>`; a build with no revision keeps its whole text.
        let build = engine
            .build
            .strip_prefix("pangloss/")
            .unwrap_or(&engine.build);
        let engine_build = match build.split_once('+') {
            Some((version, revision)) => format!("{version}+{}", prefix(revision, 12)),
            None => build.to_string(),
        };
        Self {
            semantic: prefix(&source.semantic_hash, 32),
            writing_systems: source
                .writing_system_digest
                .as_deref()
                .map_or_else(|| "none".to_string(), |digest| prefix(digest, 16)),
            engine_build,
        }
    }

    /// `pg1:<semantic>:<writing systems>:<engine build>`. The only place the text is built.
    pub fn id(&self) -> String {
        format!(
            "pg1:{}:{}:{}",
            self.semantic, self.writing_systems, self.engine_build
        )
    }
}

/// The session options that change an answer, hashed into `configHash`.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ConfigIdentity<'a> {
    limits: &'a Limits,
    guess_roots: bool,
    remove_redundant_deletion_unapplications: bool,
    /// Present only when a configuration sets what no host request can: an experiment switch, a capture cap or the final-template override.
    #[serde(skip_serializing_if = "Option::is_none")]
    engine_overrides: Option<String>,
    /// The packs the session holds (language and content hash); absent with none, so a session without packs keeps its hash.
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    dictionaries: Vec<(String, &'a str)>,
}

/// The packs as (lowercased language, content hash) sorted, so the hash does not depend on `--dictionary` order.
fn packs_by_language(packs: &[DictionaryPack]) -> Vec<(String, &str)> {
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

fn hash_config(identity: &ConfigIdentity<'_>) -> String {
    let config_bytes = serde_json::to_vec(identity).expect("config identity serializes");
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

fn compute_static_inputs_hash(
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

/// All session inputs that a `check` answer depends on, combined into the opaque `inputsStamp`.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CheckInputsIdentity<'a> {
    static_hash: &'a str,
    spelling_marks: Vec<(String, String)>,
    word_lists: Vec<(&'a str, &'a str)>,
    lexicon_hash: &'a str,
}

fn compute_inputs_stamp(
    static_hash: &str,
    marks: &crate::SpellingMarks,
    lists: &crate::HeldWordLists,
    lexicon_hash: &str,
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
    };
    sha256_hex(&serde_json::to_vec(&identity).expect("check inputs identity serializes"))
}

/// Snapshot of the session's parser view at one point in time, pairing one lexicon revision/content hash with its morpher and overridden official entry ids.
pub(crate) struct ParseView {
    pub(crate) revision: Revision,
    pub(crate) morpher: Arc<Morpher>,
    pub(crate) overridden: Vec<String>,
    pub(crate) lexicon_hash: String,
}

/// What the adapter observed while loading the grammar; every field is empty for an adapter that observed nothing.
#[derive(Debug, Clone, Default)]
pub struct LoadReport {
    pub load_ms: u64,
    /// The load's `pangloss.diagnostics` document; `null` reads as an empty list.
    pub diagnostics: Value,
    /// `Some` turns timings on, in `ready` and in every parse answer.
    pub timing: Option<LoadTiming>,
    /// What a trace-details document says about where the grammar came from.
    pub metadata: TraceMetadata,
}

/// A loaded grammar, its one parser, its engine configuration and its identity. Owns everything it answers from, so it
/// is shared as `Arc<Session>` and outlives whatever opened it.
pub struct Session {
    grammar: Arc<Grammar>,
    /// Built on the first request that parses, so a host that only uses the session's identity never pays for it.
    morpher: OnceLock<Arc<Morpher>>,
    /// The supplied-lexicon overlay every adapter shares, built on first use. Its error is a grammar that cannot carry one.
    lexicon: OnceLock<Result<SuppliedLexiconRuntime, StructuredError>>,
    /// What the lexicon's source fingerprint is taken from: the semantic hash of the grammar.
    lexicon_source: String,
    /// Word verdicts for the lexicon revision they were computed at; see [`crate::verdict`].
    pub(crate) verdicts: Mutex<crate::verdict::VerdictCache>,
    /// Finished `suggest` answers; see [`crate::suggest_cache`].
    pub(crate) suggestions: Mutex<crate::suggest_cache::SuggestCache>,
    /// A person's accepted and ignored words, replaced by `wordLists`. Never part of a cache key of the verdict cache: they are read after it.
    word_lists: RwLock<crate::held_word_lists::HeldWordLists>,
    /// Training counts that rank `suggest`, replaced by `morphemeStats`: one cost per morpheme of the grammar, so never larger than its inventory. Read after the suggestion cache, which keeps no order they made.
    training: RwLock<Option<Arc<crate::morpheme_stats::Training>>>,
    /// Live word-shape counts for open documents (`documentStats`). Never part of `configHash` or `inputsStamp`.
    documents: Mutex<crate::morpheme_stats::Documents>,
    config: EngineConfig,
    opts: ParseOptions,
    report: LoadReport,
    engine: Engine,
    ceilings: Limits,
    inflight: crate::bounds::Inflight,
    /// The language's letters for wrong-script detection, built on the first rejected word.
    script_inventory: OnceLock<crate::script::Inventory>,
    /// The letters `suggest` edits draw from, derived from the grammar on the first suggest and kept: the grammar never changes inside a session, so this is grammar data, not a cache of requests.
    #[cfg(not(test))]
    alphabet: OnceLock<crate::candidates::Alphabet>,
    /// Built on the first `ruleCosts` request, then kept for the life of the session.
    identities: OnceLock<StatsIdentityCatalog>,
    /// Grammar inflectional feature abbreviations mapped onto the standard Leipzig set, built once on open.
    feature_abbreviations: FeatureAbbreviations,
    /// Pre-extracted immutable grammar rows for `lexiconSearch`, built once per session.
    lexicon_search_rows: OnceLock<Vec<crate::ops::lexicon_search::IndexedRow>>,
    grammar_id_parts: GrammarIdParts,
    grammar_id: String,
    config_hash: String,
    static_inputs_hash: String,
    segmentation: Segmentation,
    /// The Hunspell packs this session holds, one per language, none for the grammar's language. See [`Session::with_dictionaries`].
    dictionaries: Vec<DictionaryPack>,
    /// The cascade the `screen` op and `suggest` read, built in the background on first use and kept.
    #[cfg(feature = "screen")]
    screens: Arc<crate::screen::builds::ScreenBuilds>,
}

/// The writing systems a `segment` request may name, each with the profile that decides its word-forming characters.
struct Segmentation {
    /// Vernacular tags then analysis tags, the default first. Empty for a grammar with no writing systems.
    systems: Vec<(String, SegmentationProfile)>,
    /// What a grammar with no writing systems answers with: the Unicode word categories alone.
    baseline: SegmentationProfile,
    /// The default vernacular writing system: the one language this session's grammar checks. `None` for a grammar with no writing systems.
    vernacular: Option<String>,
}

impl Segmentation {
    fn new(metadata: &TraceMetadata) -> Self {
        let baseline = SegmentationProfile::from_word_forming("unicode-14", []);
        let mut systems: Vec<(String, SegmentationProfile)> = Vec::new();
        let tags = metadata
            .vernacular_writing_systems
            .iter()
            .chain(&metadata.analysis_writing_systems);
        for (i, tag) in tags.enumerate() {
            if systems
                .iter()
                .any(|(known, _)| known.eq_ignore_ascii_case(tag))
            {
                continue;
            }
            // Only the default vernacular writing system's LDML exemplars are in the snapshot.
            let profile = if i == 0
                && !metadata.vernacular_writing_systems.is_empty()
                && !metadata.exemplar_characters.is_empty()
            {
                SegmentationProfile::from_word_forming(
                    &format!("writing-system:{tag}"),
                    metadata.exemplar_characters.iter().flat_map(|e| e.chars()),
                )
            } else {
                baseline.clone()
            };
            systems.push((tag.clone(), profile));
        }
        Self {
            systems,
            baseline,
            vernacular: metadata.vernacular_writing_systems.first().cloned(),
        }
    }
}

impl Session {
    /// Opens a session on a compiled grammar. The adapter supplies the grammar, what it was compiled from, the named
    /// engine configuration (with whatever its flags override) and what it saw while loading.
    pub fn open(
        grammar: Arc<Grammar>,
        source: GrammarSource,
        config: EngineConfig,
        report: LoadReport,
    ) -> Self {
        let engine = Engine {
            version: env!("CARGO_PKG_VERSION").to_string(),
            build: crate::ENGINE_BUILD.to_string(),
        };
        let grammar_id_parts = GrammarIdParts::new(&source, &engine);
        let ceilings = Limits::of(&config);
        let guess_roots = config.guess.unwrap_or(grammar.guess_roots);
        let identity = ConfigIdentity {
            limits: &ceilings,
            guess_roots,
            remove_redundant_deletion_unapplications: config.redundant_deletions.unwrap_or(true),
            engine_overrides: config.identity_overrides(),
            dictionaries: Vec::new(),
        };
        let segmentation = Segmentation::new(&report.metadata);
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
        #[cfg(feature = "screen")]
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
            verdicts: Mutex::new(crate::verdict::VerdictCache::default()),
            suggestions: Mutex::new(crate::suggest_cache::SuggestCache::default()),
            word_lists: RwLock::default(),
            training: RwLock::new(None),
            documents: Mutex::new(crate::morpheme_stats::Documents::default()),
            config,
            report,
            engine,
            ceilings,
            inflight: crate::bounds::Inflight::default(),
            script_inventory: OnceLock::new(),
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
            dictionaries: Vec::new(),
            #[cfg(feature = "screen")]
            screens,
        }
    }

    /// The writing system `lang` names (absent means the default) and its segmentation profile. A grammar with no
    /// writing systems takes any tag and answers with the Unicode baseline; one with writing systems refuses a tag it
    /// does not have, naming the ones it does.
    pub(crate) fn segmentation_profile(
        &self,
        lang: Option<&str>,
    ) -> Result<(Option<&str>, &SegmentationProfile), ErrorBody> {
        let seg = &self.segmentation;
        let Some(tag) = lang else {
            return Ok(match seg.systems.first() {
                Some((tag, profile)) => (Some(tag.as_str()), profile),
                None => (None, &seg.baseline),
            });
        };
        if seg.systems.is_empty() {
            return Ok((None, &seg.baseline));
        }
        match seg
            .systems
            .iter()
            .find(|(known, _)| known.eq_ignore_ascii_case(tag))
        {
            Some((known, profile)) => Ok((Some(known.as_str()), profile)),
            None => {
                let known: Vec<&str> = seg.systems.iter().map(|(t, _)| t.as_str()).collect();
                Err(ErrorBody::new(
                    ErrorCode::BadRequest,
                    format!(
                        "unknown writing system {tag:?}; this project has: {}",
                        known.join(", ")
                    ),
                )
                .with_field("writingSystems", known))
            }
        }
    }

    /// The language `check` answers for when a check names none: the default vernacular writing system, absent for a grammar with no writing systems.
    pub(crate) fn check_language(&self) -> Option<&str> {
        self.segmentation.vernacular.as_deref()
    }

    /// The language of this session that `tag` names, as the session writes it, if this session can check it. A session holds one grammar, so one language; a grammar with no writing systems stands for whichever tag the host gives it.
    pub(crate) fn held_language<'a>(&'a self, tag: &'a str) -> Option<&'a str> {
        match self.check_language() {
            None => Some(tag),
            Some(own) => own.eq_ignore_ascii_case(tag).then_some(own),
        }
    }

    /// Gives the session its Hunspell packs. Each language has ONE spelling source (ADR 0020): a second pack for a
    /// language, or a pack for the language the grammar checks, is refused with a `bad_request` that names the language
    /// in its `language` member. A grammar with no writing systems stands for whichever tag the host gives it, so it
    /// holds no language a pack could clash with; a pack's own tag wins over it.
    ///
    /// Thread safety: a pack is `Send + Sync` (asserted at compile time in `pg-analyzer`; Spellbook 0.4.2 has no
    /// interior mutability and `check`/`suggest` take `&self`), so concurrent requests read it without a lock.
    pub fn with_dictionaries(mut self, packs: Vec<DictionaryPack>) -> Result<Self, ErrorBody> {
        for pack in packs {
            let language = pack.identity().language.clone();
            let clash = if self
                .check_language()
                .is_some_and(|own| own.eq_ignore_ascii_case(&language))
            {
                Some("the grammar")
            } else if self
                .dictionaries
                .iter()
                .any(|held| held.identity().language.eq_ignore_ascii_case(&language))
            {
                Some("another dictionary")
            } else {
                None
            };
            if let Some(holder) = clash {
                return Err(ErrorBody::new(
                    ErrorCode::BadRequest,
                    format!(
                        "language {language:?} already has a spelling source ({holder}); a language has one source, a grammar or a dictionary, never both"
                    ),
                )
                .with_field("language", language));
            }
            self.dictionaries.push(pack);
        }
        let identity = ConfigIdentity {
            limits: &self.ceilings,
            guess_roots: self.config.guess.unwrap_or(self.grammar.guess_roots),
            remove_redundant_deletion_unapplications: self
                .config
                .redundant_deletions
                .unwrap_or(true),
            engine_overrides: self.config.identity_overrides(),
            dictionaries: packs_by_language(&self.dictionaries),
        };
        self.config_hash = hash_config(&identity);
        self.static_inputs_hash = compute_static_inputs_hash(
            &self.grammar_id,
            &self.config_hash,
            &self.segmentation,
            &self.report.metadata,
            &self.dictionaries,
        );
        Ok(self)
    }

    /// The language's letters, for telling a wrong-script letter from a right one.
    /// The edit alphabet of this grammar, built once; see [`crate::candidates::Alphabet::with_attested`].
    #[cfg(not(test))]
    pub(crate) fn alphabet(&self) -> &crate::candidates::Alphabet {
        self.alphabet.get_or_init(|| {
            crate::candidates::Alphabet::with_attested(
                crate::script::entries(self),
                crate::script::lexicon_forms(self),
            )
        })
    }

    pub(crate) fn script_inventory(&self) -> &crate::script::Inventory {
        self.script_inventory
            .get_or_init(|| crate::script::Inventory::of(self))
    }

    /// The Hunspell packs this session holds.
    pub fn dictionaries(&self) -> &[DictionaryPack] {
        &self.dictionaries
    }

    /// The word lists held now, one snapshot: a request reads this once.
    pub fn word_lists(&self) -> crate::held_word_lists::HeldWordLists {
        self.word_lists
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Replaces the live document-stats caps for this session (`0` for either cap disables live counting).
    /// Does not change `configHash` or `inputsStamp`.
    pub fn with_document_stats_limits(
        mut self,
        limits: crate::morpheme_stats::DocumentStatsLimits,
    ) -> Self {
        self.documents = Mutex::new(crate::morpheme_stats::Documents::new(limits));
        self
    }

    /// Replaces the cascade screen build byte ceiling for this session.
    /// Call before [`Session::prebuild_screen`] or [`Session::screen`].
    #[cfg(feature = "screen")]
    pub fn with_build_limits(mut self, limits: crate::screen::BuildLimits) -> Self {
        self.screens =
            crate::screen::builds::ScreenBuilds::new(Arc::clone(&self.grammar), limits.bytes);
        self
    }

    /// Configured cascade screen build byte ceiling for this session.
    #[cfg(feature = "screen")]
    pub fn screen_build_bytes(&self) -> u64 {
        self.screens.screen_bytes()
    }

    /// Configured memory and document limits for `documentStats`.
    pub fn document_stats_limits(&self) -> crate::morpheme_stats::DocumentStatsLimits {
        self.documents
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .limits()
    }

    /// Live per-document word-shape counters held by this session.
    pub fn documents(&self) -> &Mutex<crate::morpheme_stats::Documents> {
        &self.documents
    }

    /// The training counts held now, if any: one snapshot, so a request ranks with one set.
    pub fn training(&self) -> Option<Arc<crate::morpheme_stats::Training>> {
        self.training
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Replaces the training counts (`None` clears them); returns whether they changed.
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

    /// Replaces the lists of `language` (an empty document clears them), under one write lock so two replacements never interleave. Returns the hash held for the language before and after, plus the resulting snapshot.
    pub(crate) fn replace_word_lists(
        &self,
        language: &str,
        grammar: bool,
        document: &crate::WordListsDocument,
    ) -> (
        Option<String>,
        Option<String>,
        crate::held_word_lists::HeldWordLists,
    ) {
        let mut held = self
            .word_lists
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let before = held.sha256_of(language).map(str::to_string);
        *held = held.with(language, grammar, document);
        let after = held.sha256_of(language).map(str::to_string);
        (before, after, held.clone())
    }

    /// The one spelling source for `tag`, with the language as the session writes it: a held dictionary, else the grammar when it checks that language.
    pub(crate) fn spelling_source<'a>(
        &'a self,
        tag: &'a str,
    ) -> Option<(&'a str, SpellingSource<'a>)> {
        if let Some(pack) = self
            .dictionaries
            .iter()
            .find(|pack| pack.identity().language.eq_ignore_ascii_case(tag))
        {
            return Some((
                pack.identity().language.as_str(),
                SpellingSource::Dictionary(pack),
            ));
        }
        self.held_language(tag)
            .map(|own| (own, SpellingSource::Grammar))
    }

    /// Opens a session on HermitCrab XML: the loader for hosts that hand over the document's text. The load goes through
    /// `pg_load`, so the session carries the load's diagnostics (`ready.diagnostics`) as the command line's does. A load that
    /// fails returns the loader's refusal.
    pub fn open_hc_xml(xml: &str, config: EngineConfig) -> Result<Self, pg_load::LoadRefusal> {
        let loaded = pg_load::load(
            pg_load::Source::HcXml(xml),
            &pg_load::LoadOptions::default(),
        )?;
        let diagnostics: Vec<_> = loaded
            .diagnostics
            .iter()
            .map(pg_grammar::grammar_health::diagnostic::GrammarHealthDiagnostic::from_import_warning)
            .collect();
        let source = GrammarSource {
            semantic_hash: sha256_hex(xml.as_bytes()),
            writing_system_digest: None,
        };
        Ok(Self::open(
            loaded.grammar,
            source,
            config,
            LoadReport {
                load_ms: (loaded.import_elapsed + loaded.compile_elapsed).as_millis() as u64,
                diagnostics: serde_json::to_value(&diagnostics).expect("diagnostics serialize"),
                ..LoadReport::default()
            },
        ))
    }

    /// The requests this session is running, which a `cancel` names.
    pub fn inflight(&self) -> &crate::bounds::Inflight {
        &self.inflight
    }

    /// The per-word ceilings every request runs under, as `ready.limits` shows them.
    pub fn ceilings(&self) -> &Limits {
        &self.ceilings
    }

    pub fn config(&self) -> &EngineConfig {
        &self.config
    }

    pub fn grammar(&self) -> &Grammar {
        &self.grammar
    }

    /// Pre-extracted immutable grammar sense rows for `lexiconSearch`, built once per session.
    pub(crate) fn lexicon_search_rows(&self) -> &[crate::ops::lexicon_search::IndexedRow] {
        self.lexicon_search_rows
            .get_or_init(|| crate::ops::lexicon_search::extract_grammar_rows(&self.grammar))
    }

    /// The shared grammar, for a host that builds a second engine over it.
    pub fn grammar_arc(&self) -> &Arc<Grammar> {
        &self.grammar
    }

    /// Whether the grammar can build its parser, as an error instead of the panic the first parse would raise. Serve and the C ABI call it before they report the load as done; a host that never parses through the session need not.
    pub fn check_loadable(&self) -> Result<(), String> {
        self.grammar
            .final_template_prune_facts()
            .map_err(|e| format!("grammar cannot build its parser: {e}"))?;
        self.grammar_morpher();
        Ok(())
    }

    /// The parser over the grammar alone, blind to the supplied lexicon: only inventory, match, effects and generate, which read the grammar's own roots, use it. Anything that parses a word goes through [`check_word`](Self::check_word) or `parse_morpher`.
    pub(crate) fn grammar_morpher(&self) -> &Arc<Morpher> {
        self.morpher
            .get_or_init(|| Arc::new(self.config.build(Arc::clone(&self.grammar))))
    }

    /// The supplied-lexicon overlay of this session: the one place a root added through any adapter lives.
    pub fn lexicon(&self) -> Result<&SuppliedLexiconRuntime, StructuredError> {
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

    /// Current supplied-lexicon revision without forcing parser or lexicon construction.
    pub(crate) fn lexicon_revision(&self) -> Revision {
        if let Some(Ok(lexicon)) = self.lexicon.get() {
            return lexicon.snapshot().revision().clone();
        }
        Revision::initial()
    }

    /// The parser for the lexicon's current revision, and that revision. With no supplied root it is the grammar's own
    /// parser, so a session nobody added a root to parses exactly as before.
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

    pub(crate) fn lexicon_content_hash(&self) -> String {
        match self.lexicon.get() {
            Some(Ok(lexicon)) => lexicon.snapshot().active_content_hash().to_string(),
            _ => pg_lexicon::empty_active_content_hash().to_string(),
        }
    }

    /// One opaque content stamp for every session input that a `check` answer depends on.
    pub(crate) fn inputs_stamp(
        &self,
        marks: &crate::SpellingMarks,
        lists: &crate::HeldWordLists,
        lexicon_hash: &str,
    ) -> String {
        compute_inputs_stamp(&self.static_inputs_hash, marks, lists, lexicon_hash)
    }

    /// Whether a supplied root has been added or an official one hidden: the grammar-only screen no longer describes the parse.
    pub(crate) fn lexicon_has_roots(&self) -> bool {
        self.lexicon_snapshot().is_some()
    }

    /// The supplied-lexicon snapshot when the lexicon is initialized and holds active roots or overrides.
    pub(crate) fn lexicon_snapshot(&self) -> Option<Arc<pg_lexicon::LexiconSnapshot>> {
        let Some(Ok(lexicon)) = self.lexicon.get() else {
            return None;
        };
        let snapshot = lexicon.snapshot();
        snapshot.has_roots().then_some(snapshot)
    }

    /// The parser a `parse` request runs on: the grammar's, plus every supplied root added so far.
    pub fn parse_morpher(&self) -> Arc<Morpher> {
        self.parse_view().morpher
    }

    /// The identity of the loaded grammar: `pg1:<semantic>:<writing systems>:<engine build>`.
    pub fn grammar_id(&self) -> &str {
        &self.grammar_id
    }

    /// The effective options that change an answer (limits, guess roots, redundant-deletion pruning), hashed.
    pub fn config_hash(&self) -> &str {
        &self.config_hash
    }

    /// The `ready` record: the first line a server writes.
    pub fn ready(&self) -> Ready {
        let stamp_inputs = ReadyStampInputs {
            static_hash: self.static_inputs_hash.clone(),
            lists: self.word_lists(),
            lexicon_hash: self.lexicon_content_hash(),
        };
        let inputs_stamp = compute_inputs_stamp(
            &stamp_inputs.static_hash,
            &crate::SpellingMarks::default(),
            &stamp_inputs.lists,
            &stamp_inputs.lexicon_hash,
        );
        Ready {
            type_: ReadyType::Ready,
            schema: SCHEMA.to_string(),
            schema_version: SCHEMA_VERSION,
            load_ms: self.report.load_ms,
            diagnostics: self.diagnostics(),
            engine: self.engine.clone(),
            grammar_id: self.grammar_id.clone(),
            grammar_id_parts: self.grammar_id_parts.clone(),
            config_hash: self.config_hash.clone(),
            inputs_stamp,
            capabilities: Op::NAMES
                .iter()
                .copied()
                .chain((!self.dictionaries.is_empty()).then_some("dictionaries"))
                .map(str::to_string)
                .collect(),
            limits: self.ceilings,
            suggest_staging: SuggestStaging::recommended(),
            writing_systems: WritingSystems::from_metadata(&self.report.metadata),
            has_script_inventory: !self.script_inventory().is_empty(),
            dictionaries: self
                .dictionaries
                .iter()
                .map(|pack| {
                    let identity = pack.identity();
                    DictionaryEntry {
                        language: identity.language.clone(),
                        source_id: identity.source_id.clone(),
                        source_sha256: identity.source_sha256.clone(),
                        version: identity.version.clone(),
                        licence: identity.licence.clone(),
                    }
                })
                .collect(),
            spelling_marks: Vec::new(),
            timing: self.report.timing,
            stamp_inputs,
        }
    }

    pub(crate) fn parse_options(&self) -> &ParseOptions {
        &self.opts
    }

    pub(crate) fn trace_metadata(&self) -> &TraceMetadata {
        &self.report.metadata
    }

    /// The load's diagnostics, an empty list when the adapter observed none.
    fn diagnostics(&self) -> Value {
        if self.report.diagnostics.is_null() {
            Value::Array(Vec::new())
        } else {
            self.report.diagnostics.clone()
        }
    }

    /// The cascade the `screen` op and `suggest` read, built in the background on the first call under the build's own byte
    /// ceiling. The session's `GuessRoots` setting does not change it.
    ///
    /// The build runs under the session's limits, not this request's: this call waits for it until `interrupt`
    /// fires and then returns that reason, and the build carries on for the next request. A refused build is the
    /// returned screen's [`refusal`](crate::screen::ScreenSession::refusal), kept and never retried.
    #[cfg(feature = "screen")]
    pub fn screen(
        &self,
        interrupt: &pg_cascade::Interrupt,
    ) -> Result<&crate::screen::ScreenSession, crate::screen::ScreenWaitError> {
        self.screens.get(interrupt)
    }

    /// The screen if it is built, without waiting for a warm-up under way: `None` while that build runs. A host that never
    /// called [`Session::prebuild_screen`] builds here on first use (as a target without threads always does), so its answer is
    /// the screen or its refusal, never "still building".
    #[cfg(feature = "screen")]
    pub fn screen_now(
        &self,
    ) -> Result<Option<&crate::screen::ScreenSession>, crate::screen::ScreenWaitError> {
        self.screens.peek()
    }

    /// Makes the screen's build add the template stage (`screen --template-stage on`). Call it before the first
    /// `screen` or `prebuild_screen`; a build already started stays plain.
    #[cfg(feature = "screen")]
    pub fn use_template_stage(&self) {
        self.screens.use_template_stage();
    }

    /// Starts the screen's background build without waiting for it, so a long-lived host (`pangloss serve`) has it built
    /// or building before the first `screen` or `suggest` request. The same build as [`Session::screen`]'s, in the
    /// same slot; a refusal is reported by the first request that needs the screen. No-op if a build has started, and
    /// on targets without threads.
    #[cfg(feature = "screen")]
    pub fn prebuild_screen(&self) {
        self.screens.prebuild();
    }

    #[cfg(all(feature = "screen", test))]
    pub(crate) fn screen_builds(&self) -> &Arc<crate::screen::builds::ScreenBuilds> {
        &self.screens
    }

    pub(crate) fn guess(&self) -> bool {
        self.config.guess == Some(true)
    }

    pub(crate) fn timing_enabled(&self) -> bool {
        self.report.timing.is_some()
    }

    pub(crate) fn identities(&self) -> &StatsIdentityCatalog {
        self.identities
            .get_or_init(|| StatsIdentityCatalog::new(&self.grammar))
    }

    pub(crate) fn feature_abbreviations(&self) -> &FeatureAbbreviations {
        &self.feature_abbreviations
    }
}

#[cfg(feature = "screen")]
impl Drop for Session {
    /// Closing the session stops a screen build still running.
    fn drop(&mut self) {
        self.screens.close();
    }
}

#[derive(Debug, Clone, Copy, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum ReadyType {
    Ready,
}

/// The first line of a session. Hosts gate on `capabilities`, and check `schema` and `schemaVersion` before anything else.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct Ready {
    #[serde(rename = "type")]
    pub type_: ReadyType,
    pub schema: String,
    pub schema_version: u32,
    pub load_ms: u64,
    /// The load's diagnostics, `pangloss.diagnostics`.
    pub diagnostics: Value,
    pub engine: Engine,
    /// The loaded grammar's identity, `pg1:<semantic>:<writing systems>:<engine build>`: a hash of the data the
    /// parser uses (the semantic grammar and its writing-system definitions) and the engine build. A touch of the
    /// `.fwdata` file that changes no semantic field leaves it unchanged. Key caches on it, never on file bytes.
    pub grammar_id: String,
    /// The three parts of `grammarId`, so a host can tell which one changed.
    pub grammar_id_parts: GrammarIdParts,
    /// A hash of the effective session options that change an answer: the limits, guess roots and
    /// redundant-deletion pruning. The same value is echoed on every result.
    pub config_hash: String,
    /// Opaque content stamp of every session input that `check` answers depend on (grammar, config, dictionaries, spelling marks, word lists and supplied lexicon).
    pub inputs_stamp: String,
    #[serde(skip)]
    #[cfg_attr(feature = "schema", schemars(skip))]
    stamp_inputs: ReadyStampInputs,
    /// The ops this server answers. One entry per `op` the contract defines and this adapter serves.
    pub capabilities: Vec<String>,
    /// The per-word ceilings every request runs under.
    pub limits: Limits,
    /// The `suggest` staging PanGloss recommends an app asks for, as `firstAnswerMs` and `timeoutMs`. Apps send these and hold no numbers of their own.
    pub suggest_staging: SuggestStaging,
    /// The project's current vernacular and analysis writing systems, for display. Not part of `grammarId`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub writing_systems: Option<WritingSystems>,
    /// Whether the grammar's script inventory (character-table segments and `exemplarCharacters`) holds at least one letter, so `check` can report `wrong-script` and `other-script`.
    #[serde(rename = "hasScriptInventory")]
    pub has_script_inventory: bool,
    /// The Hunspell packs this session holds, one per language, in load order; absent when it holds none. A language here has no grammar: each language has one spelling source.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dictionaries: Vec<DictionaryEntry>,
    /// The spelling-marks documents the service holds, one per language, in the order given; absent when it holds none. They are no part of `grammarId` or `configHash`, so a host that caches final `check` answers keys on each `sourceSha256`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub spelling_marks: Vec<crate::SpellingMarksEntry>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timing: Option<LoadTiming>,
}

/// The staging of a `suggest` request that PanGloss recommends: the first answer at `firstAnswerMs`, the final one by `timeoutMs`.
#[derive(Debug, Clone, Copy, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct SuggestStaging {
    pub first_answer_ms: u64,
    pub timeout_ms: u64,
}

impl SuggestStaging {
    fn recommended() -> Self {
        use crate::ops::suggest::stage::{RECOMMENDED_FIRST_ANSWER_MS, RECOMMENDED_TIMEOUT_MS};
        Self {
            first_answer_ms: RECOMMENDED_FIRST_ANSWER_MS,
            timeout_ms: RECOMMENDED_TIMEOUT_MS,
        }
    }
}

#[derive(Debug, Clone, Default)]
struct ReadyStampInputs {
    static_hash: String,
    lists: crate::HeldWordLists,
    lexicon_hash: String,
}

impl Ready {
    /// This record for a service that holds `marks`: it lists them, adds the `spellingMarks` capability and updates `inputsStamp`.
    pub fn with_spelling_marks(mut self, marks: &crate::SpellingMarks) -> Self {
        if !marks.is_empty() {
            self.capabilities.push("spellingMarks".to_string());
            self.spelling_marks = marks.entries();
            self.inputs_stamp = compute_inputs_stamp(
                &self.stamp_inputs.static_hash,
                marks,
                &self.stamp_inputs.lists,
                &self.stamp_inputs.lexicon_hash,
            );
        }
        self
    }
}

/// One Hunspell pack a session holds, as its manifest names it.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct DictionaryEntry {
    /// The language tag the pack answers for.
    pub language: String,
    /// Where the pack was loaded from (the `--dictionary` prefix).
    pub source_id: String,
    /// SHA-256 hex of the pack's bytes (`.aff`, `.dic` and the word list).
    pub source_sha256: String,
    /// The pack's version, from its manifest.
    pub version: String,
    /// The pack's licence, from its manifest, for a host to show.
    pub licence: String,
}

/// What decides whether a word is spelled correctly in one language.
#[derive(Clone, Copy)]
pub(crate) enum SpellingSource<'a> {
    Grammar,
    Dictionary(&'a DictionaryPack),
}

/// Which kind of resource answered a check: the language's one spelling source.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum Source {
    /// The loaded grammar.
    Grammar,
    /// A Hunspell dictionary pack.
    Dictionary,
    /// A person's FieldWorks `SpellingStatus` on the wordform, which outranks the grammar.
    Fieldworks,
    /// A person's accepted or ignored word (`wordLists`), which outranks the grammar.
    Wordlist,
}

/// The project's writing systems in project order, the first of each list marked `default`.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct WritingSystems {
    pub vernacular: Vec<WritingSystemEntry>,
    pub analysis: Vec<WritingSystemEntry>,
}

/// Script direction of a writing system.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum Direction {
    Ltr,
    Rtl,
}

/// One writing system; `direction` and `defaultFont` are absent for a tag with no LDML.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct WritingSystemEntry {
    pub tag: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub direction: Option<Direction>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_font: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default: Option<bool>,
}

impl WritingSystems {
    /// `None` when the grammar has no project writing systems (a HermitCrab XML grammar).
    fn from_metadata(metadata: &TraceMetadata) -> Option<Self> {
        if metadata.vernacular_writing_systems.is_empty()
            && metadata.analysis_writing_systems.is_empty()
        {
            return None;
        }
        let list = |tags: &[String]| -> Vec<WritingSystemEntry> {
            tags.iter()
                .enumerate()
                .map(|(index, tag)| {
                    let ldml = metadata.writing_systems.iter().find(|ws| ws.tag == *tag);
                    WritingSystemEntry {
                        tag: tag.clone(),
                        direction: ldml.and_then(|ws| ws.direction).map(|d| match d {
                            pg_snapshot::Direction::Ltr => Direction::Ltr,
                            pg_snapshot::Direction::Rtl => Direction::Rtl,
                        }),
                        default_font: ldml.and_then(|ws| ws.default_font.clone()),
                        default: (index == 0).then_some(true),
                    }
                })
                .collect()
        };
        Some(Self {
            vernacular: list(&metadata.vernacular_writing_systems),
            analysis: list(&metadata.analysis_writing_systems),
        })
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}
