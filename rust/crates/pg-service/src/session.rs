//! What the core holds between requests, and the `ready` record it announces.

use std::sync::{Arc, Mutex};

use pg_analyzer::{DictionaryPack, SegmentationProfile};
use pg_grammar::model::Grammar;
use pg_grammar::stats_identity::StatsIdentityCatalog;
use pg_lexicon::{Revision, StructuredError, SuppliedLexiconRuntime};
use pg_parse::{EngineConfig, Morpher, ParseOptions};
use serde::Serialize;
use serde_json::Value;

use crate::cost_table::{CostTable, CostTableWire};
use crate::envelope::{ErrorBody, ErrorCode, Limits, Op, SCHEMA, SCHEMA_VERSION};
use crate::feature_abbr::FeatureAbbreviations;
use crate::grammar_runtime::GrammarRuntime;
use crate::rich_trace::TraceMetadata;
use crate::session_slot::{
    compute_multi_inputs_stamp, compute_session_static_inputs_hash, compute_slot_inputs_stamp,
    hash_session_config, validate_grammar_bindings, ReadyStampInputs,
};
use crate::workspace_overlay::WorkspaceOverlay;

pub use crate::session_slot::{
    check_grammar_loadable, compute_bound_languages, FailedGrammarEntry, GrammarEntry, GrammarInput,
};

fn spelling_source_clash(language: &str, holder: &str) -> ErrorBody {
    ErrorBody::new(
        ErrorCode::BadRequest,
        format!(
            "language {language:?} already has a spelling source ({holder}); a language has one source, a grammar or a dictionary, never both"
        ),
    )
    .with_field("language", language)
}

/// Refuses when a dictionary pack claims a language already bound by the grammar (ASCII case-insensitive).
pub fn check_dictionary_clash(
    dictionaries: &[DictionaryPack],
    bound_languages: &[String],
) -> Result<(), ErrorBody> {
    for pack in dictionaries {
        let language = pack.identity().language.as_str();
        if bound_languages
            .iter()
            .any(|bound| bound.eq_ignore_ascii_case(language))
        {
            return Err(spelling_source_clash(language, "the grammar"));
        }
    }
    Ok(())
}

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

/// Snapshot of a grammar slot's parser view at one point in time, pairing one lexicon revision/content hash with its morpher and overridden official entry ids.
pub(crate) struct ParseView {
    pub(crate) revision: Revision,
    pub(crate) morpher: Arc<Morpher>,
    pub(crate) overridden: Vec<String>,
    pub(crate) lexicon_hash: String,
    /// The language of the supplied roots' glosses.
    pub(crate) gloss_language: Option<String>,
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

/// One or more loaded grammars, optional Hunspell dictionaries, shared session caches, and identity.
/// Owns everything it answers from, so it is shared as `Arc<Session>` and outlives whatever opened it.
pub struct Session {
    /// Immutable compiled-grammar runtimes in load order; index `0` is the primary grammar.
    pub(crate) grammars: Vec<GrammarRuntime>,
    /// Mutable per-workspace overlay state (lexicons, training, word lists, text policy, documents, caches).
    pub(crate) overlay: WorkspaceOverlay,
    engine: Engine,
    ceilings: Limits,
    inflight: crate::bounds::Inflight,
    config_hash: String,
    static_inputs_hash: String,
    /// The Hunspell packs this session holds, one per language, none for any grammar's language. See [`Session::with_dictionaries`].
    dictionaries: Vec<DictionaryPack>,
    /// False for a host that offers no screen. See [`Session::without_screen`].
    screen_enabled: bool,
}

impl Session {
    /// Opens a session on a single compiled grammar. Backward-compatible wrapper around [`Session::open_multi`].
    pub fn open(
        grammar: Arc<Grammar>,
        source: GrammarSource,
        config: EngineConfig,
        report: LoadReport,
    ) -> Self {
        Self::open_multi(vec![GrammarInput {
            grammar,
            source,
            config,
            report,
            language_override: None,
        }])
        .expect("a single grammar always satisfies multi-grammar invariants")
    }

    /// Opens a session holding one or more grammars (index `0` is primary).
    /// Enforces ADR 0020 uniqueness across all grammars' bound languages, and refuses an unlabelled
    /// grammar (e.g. HC XML with no writing systems) when `inputs.len() > 1`.
    pub fn open_multi(inputs: Vec<GrammarInput>) -> Result<Self, ErrorBody> {
        let Some(first) = inputs.first() else {
            return Err(ErrorBody::new(
                ErrorCode::BadRequest,
                "at least one grammar is required",
            ));
        };
        let engine = Engine::current();
        let ceilings = Limits::of(&first.config);
        let grammars: Vec<GrammarRuntime> = inputs
            .into_iter()
            .map(|input| GrammarRuntime::new(input, &engine, &ceilings))
            .collect();
        validate_grammar_bindings(&grammars)?;
        let config_hash = hash_session_config(&ceilings, &grammars, &[]);
        let static_inputs_hash = compute_session_static_inputs_hash(&config_hash, &grammars, &[]);
        let overlay = WorkspaceOverlay::new(grammars.len());
        Ok(Self {
            grammars,
            overlay,
            engine,
            ceilings,
            inflight: crate::bounds::Inflight::default(),
            config_hash,
            static_inputs_hash,
            dictionaries: Vec::new(),
            screen_enabled: true,
        })
    }

    /// Number of resident grammars in this session.
    pub fn grammar_count(&self) -> usize {
        self.grammars.len()
    }

    /// Whether this session holds more than one grammar.
    pub fn is_multi_grammar(&self) -> bool {
        self.grammars.len() > 1
    }

    /// Resolves a grammar-scoped op's optional `(language, grammarId)` selector to a slot index.
    ///
    /// - Both set -> `bad_request` (`reason: "bad_combination"`).
    /// - Empty/whitespace -> `bad_request`.
    /// - `grammarId` set -> exact match or `bad_request` (`reason: "grammar_unknown"`).
    /// - `language` set -> grammar slot match (ASCII case-insensitive), else `not_grammar_language` if held by a dictionary, else `language_unknown`.
    /// - Neither set -> slot `0` when `N == 1`, else `bad_request` (`reason: "grammar_required"`).
    pub(crate) fn resolve_grammar(
        &self,
        language: Option<&str>,
        grammar_id: Option<&str>,
    ) -> Result<usize, ErrorBody> {
        match (language, grammar_id) {
            (Some(_), Some(_)) => Err(ErrorBody::new(
                ErrorCode::BadRequest,
                "send at most one of \"language\" and \"grammarId\", not both",
            )
            .with_field("reason", "bad_combination")),
            (Some(lang), None) => {
                if lang.trim().is_empty() {
                    return Err(ErrorBody::new(
                        ErrorCode::BadRequest,
                        "\"language\" must not be empty",
                    ));
                }
                if let Some(idx) = self.grammars.iter().position(|g| g.matches_language(lang)) {
                    return Ok(idx);
                }
                if self
                    .dictionaries
                    .iter()
                    .any(|p| p.identity().language.eq_ignore_ascii_case(lang))
                {
                    return Err(ErrorBody::new(
                        ErrorCode::BadRequest,
                        format!(
                            "language {lang:?} is a dictionary pack, not a grammar; grammar-scoped ops require a grammar language"
                        ),
                    )
                    .with_field("reason", "not_grammar_language")
                    .with_field("language", lang));
                }
                Err(ErrorBody::new(
                    ErrorCode::BadRequest,
                    format!("unknown grammar language {lang:?}"),
                )
                .with_field("reason", "language_unknown")
                .with_field("language", lang))
            }
            (None, Some(id)) => {
                if id.trim().is_empty() {
                    return Err(ErrorBody::new(
                        ErrorCode::BadRequest,
                        "\"grammarId\" must not be empty",
                    ));
                }
                self.grammars
                    .iter()
                    .position(|g| g.grammar_id == id)
                    .ok_or_else(|| {
                        ErrorBody::new(ErrorCode::BadRequest, format!("unknown grammarId {id:?}"))
                            .with_field("reason", "grammar_unknown")
                            .with_field("grammarId", id)
                    })
            }
            (None, None) => {
                if self.grammars.len() == 1 {
                    Ok(0)
                } else {
                    Err(ErrorBody::new(
                        ErrorCode::BadRequest,
                        "this session holds multiple grammars; pass \"language\" or \"grammarId\"",
                    )
                    .with_field("reason", "grammar_required"))
                }
            }
        }
    }

    /// Resolves `documentStats`'s target slot: when `N > 1` and neither selector is set,
    /// an already-open session-unique `documentId` resolves to its owning slot.
    pub(crate) fn resolve_document_grammar(
        &self,
        document_id: &str,
        language: Option<&str>,
        grammar_id: Option<&str>,
    ) -> Result<usize, ErrorBody> {
        if language.is_some() || grammar_id.is_some() || self.grammars.len() == 1 {
            return self.resolve_grammar(language, grammar_id);
        }
        if let Some(owner) = self.document_owner(document_id) {
            return Ok(owner);
        }
        Err(ErrorBody::new(
            ErrorCode::BadRequest,
            "this session holds multiple grammars; pass \"language\" or \"grammarId\" when opening a document",
        )
        .with_field("reason", "grammar_required"))
    }

    /// Slot index owning an open `documentId`, if any.
    pub(crate) fn document_owner(&self, document_id: &str) -> Option<usize> {
        self.overlay.document_owner(document_id)
    }

    /// The writing system `lang` names (absent means the default) and its segmentation profile.
    /// Searches all grammar slots in load order (ASCII case-insensitive). When `grammars.len() > 1`,
    /// omitting `lang` is refused with `bad_request` (`reason: "language_required"`).
    pub(crate) fn segmentation_profile(
        &self,
        lang: Option<&str>,
    ) -> Result<(Option<&str>, &SegmentationProfile), ErrorBody> {
        let Some(tag) = lang else {
            if self.grammars.len() > 1 {
                return Err(ErrorBody::new(
                    ErrorCode::BadRequest,
                    "this session holds multiple grammars; \"lang\" is required",
                )
                .with_field("reason", "language_required"));
            }
            let seg = &self.grammars[0].segmentation;
            return Ok(match seg.systems.first() {
                Some((tag, profile)) => (Some(tag.as_str()), profile),
                None => (None, &seg.baseline),
            });
        };
        if self.grammars.len() == 1 && self.grammars[0].segmentation.systems.is_empty() {
            return Ok((None, &self.grammars[0].segmentation.baseline));
        }
        // Prefer any grammar slot's bound vernacular tag before falling back to analysis writing systems.
        for slot in &self.grammars {
            if slot.matches_language(tag) {
                if let Some((known, profile)) = slot
                    .segmentation
                    .systems
                    .iter()
                    .find(|(known, _)| known.eq_ignore_ascii_case(tag))
                {
                    return Ok((Some(known.as_str()), profile));
                }
            }
        }
        for slot in &self.grammars {
            if let Some((known, profile)) = slot
                .segmentation
                .systems
                .iter()
                .find(|(known, _)| known.eq_ignore_ascii_case(tag))
            {
                return Ok((Some(known.as_str()), profile));
            }
        }
        let known: Vec<&str> = self
            .grammars
            .iter()
            .flat_map(|s| s.segmentation.systems.iter().map(|(t, _)| t.as_str()))
            .collect();
        Err(ErrorBody::new(
            ErrorCode::BadRequest,
            format!(
                "unknown writing system {tag:?}; this project has: {}",
                known.join(", ")
            ),
        )
        .with_field("writingSystems", known))
    }

    /// Segmentation profile for a specific grammar slot (used by `documentStats`).
    pub(crate) fn segmentation_profile_of(
        &self,
        slot_idx: usize,
        lang: Option<&str>,
    ) -> Result<(Option<&str>, &SegmentationProfile), ErrorBody> {
        let seg = &self.grammars[slot_idx].segmentation;
        let Some(tag) = lang else {
            return Ok(match seg.systems.first() {
                Some((tag, profile)) => (Some(tag.as_str()), profile),
                None => (None, &seg.baseline),
            });
        };
        if seg.systems.is_empty() {
            return Ok((None, &seg.baseline));
        }
        seg.systems
            .iter()
            .find(|(known, _)| known.eq_ignore_ascii_case(tag))
            .map(|(known, profile)| (Some(known.as_str()), profile))
            .ok_or_else(|| {
                let known: Vec<&str> = seg.systems.iter().map(|(t, _)| t.as_str()).collect();
                ErrorBody::new(
                    ErrorCode::BadRequest,
                    format!(
                        "unknown writing system {tag:?}; this project has: {}",
                        known.join(", ")
                    ),
                )
                .with_field("writingSystems", known)
            })
    }

    /// The language `check` answers for when a single-grammar session names none.
    pub(crate) fn check_language(&self) -> Option<&str> {
        self.check_language_of(0)
    }

    pub(crate) fn check_language_of(&self, slot_idx: usize) -> Option<&str> {
        self.grammars[slot_idx].segmentation.vernacular.as_deref()
    }

    /// Human-readable description of the languages this session holds spelling sources for.
    pub(crate) fn spelling_sources_description(&self) -> String {
        if !self.is_multi_grammar() {
            return format!(
                "the grammar checks {:?}",
                self.check_language().unwrap_or("any language")
            );
        }
        let mut langs: Vec<&str> = self
            .grammars
            .iter()
            .flat_map(|g| g.bound_languages.iter().map(String::as_str))
            .chain(
                self.dictionaries
                    .iter()
                    .map(|p| p.identity().language.as_str()),
            )
            .collect();
        if langs.is_empty() {
            return "no bound languages".to_string();
        }
        langs.sort_by_key(|a| a.to_ascii_lowercase());
        format!("bound languages: {}", langs.join(", "))
    }

    /// Gives the session its Hunspell packs. Each language has ONE spelling source (ADR 0020): a second pack for a
    /// language, or a pack for any grammar's bound language, is refused with a `bad_request` that names the language
    /// in its `language` member.
    ///
    /// Thread safety: a pack is `Send + Sync` (asserted at compile time in `pg-analyzer`; Spellbook 0.4.2 has no
    /// interior mutability and `check`/`suggest` take `&self`), so concurrent requests read it without a lock.
    pub fn with_dictionaries(mut self, packs: Vec<DictionaryPack>) -> Result<Self, ErrorBody> {
        for pack in packs {
            let language = pack.identity().language.clone();
            let clash = if self.grammars.iter().any(|g| g.matches_language(&language)) {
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
                return Err(spelling_source_clash(&language, holder));
            }
            self.dictionaries.push(pack);
        }
        self.config_hash = hash_session_config(&self.ceilings, &self.grammars, &self.dictionaries);
        self.static_inputs_hash = compute_session_static_inputs_hash(
            &self.config_hash,
            &self.grammars,
            &self.dictionaries,
        );
        Ok(self)
    }

    /// The edit alphabet of slot `slot_idx`, built once.
    pub(crate) fn alphabet_of(&self, slot_idx: usize) -> &crate::candidates::Alphabet {
        let slot = &self.grammars[slot_idx];
        slot.alphabet.get_or_init(|| {
            crate::candidates::Alphabet::cased(
                self.check_language_of(slot_idx),
                crate::script::entries_of(self, slot_idx),
                crate::script::lexicon_forms_of(self, slot_idx),
            )
        })
    }

    pub(crate) fn script_inventory_of(&self, slot_idx: usize) -> &crate::script::Inventory {
        self.grammars[slot_idx]
            .script_inventory
            .get_or_init(|| crate::script::Inventory::of_slot(self, slot_idx))
    }

    /// Static grammar lexicon trigram profile (cached lazily; never includes live `SuppliedRoots`).
    pub(crate) fn static_ngrams_of(&self, slot_idx: usize) -> &pg_analyzer::NgramProfile {
        self.grammars[slot_idx].static_ngrams.get_or_init(|| {
            use unicode_normalization::UnicodeNormalization;
            let mut profile = pg_analyzer::NgramProfile::default();
            for form in crate::script::lexicon_forms_of(self, slot_idx) {
                let nfc: String = form.nfc().collect();
                profile.add(&nfc);
            }
            profile
        })
    }

    /// Unicode-only baseline segmentation profile (used when checking dictionary-only languages in `text` mode).
    pub(crate) fn baseline_segmentation_profile(&self) -> &SegmentationProfile {
        &self.grammars[0].segmentation.baseline
    }

    /// The Hunspell packs this session holds.
    pub fn dictionaries(&self) -> &[DictionaryPack] {
        &self.dictionaries
    }

    /// The word lists held now, one snapshot: a request reads this once.
    pub fn word_lists(&self) -> crate::held_word_lists::HeldWordLists {
        self.overlay.word_lists()
    }

    /// The effective text-policy snapshot held now for the primary grammar (slot `0`).
    pub fn text_policy(&self) -> Arc<crate::text_policy::TextPolicySnapshot> {
        self.text_policy_of(0)
    }

    /// The effective text-policy snapshot held now for grammar slot `slot_idx`.
    pub fn text_policy_of(&self, slot_idx: usize) -> Arc<crate::text_policy::TextPolicySnapshot> {
        self.overlay.text_policy_of(slot_idx)
    }

    pub(crate) fn text_policies(&self) -> Vec<Arc<crate::text_policy::TextPolicySnapshot>> {
        self.overlay.text_policies()
    }

    pub(crate) fn text_policy_stamps(&self) -> Vec<Option<String>> {
        self.overlay.text_policy_stamps()
    }

    pub(crate) fn validate_text_policy_language_of(
        &self,
        slot_idx: usize,
        delta: &crate::text_policy::TextPolicyDelta,
    ) -> Result<(), ErrorBody> {
        crate::session_slot::validate_slot_text_policy_language(self, slot_idx, delta)
    }

    /// Loads an optional `pangloss-text-policy/v1` document from a `.pgpack` manifest as Layer 2 on slot `0`.
    pub fn with_pgpack_text_policy(self, raw_toml: Option<&str>) -> Result<Self, ErrorBody> {
        self.with_slot_pgpack_text_policy(0, raw_toml)
    }

    /// Loads an optional `pangloss-text-policy/v1` document from a `.pgpack` manifest as Layer 2 on `slot_idx`.
    pub fn with_slot_pgpack_text_policy(
        self,
        slot_idx: usize,
        raw_toml: Option<&str>,
    ) -> Result<Self, ErrorBody> {
        let baseline = match raw_toml {
            Some(text) => {
                let delta = crate::text_policy::TextPolicyDelta::from_text(text)?;
                self.validate_text_policy_language_of(slot_idx, &delta)?;
                Some(delta)
            }
            None => None,
        };
        self.overlay.set_pgpack_text_policy_of(slot_idx, baseline)?;
        Ok(self)
    }

    /// Loads `manifest.text_policy` (when present) as Layer 2 (`pgpack` baseline) on this session.
    pub fn with_pack_manifest(self, manifest: &pg_pack::PackManifest) -> Result<Self, ErrorBody> {
        self.with_pgpack_text_policy(manifest.text_policy.as_deref())
    }

    /// Loads a `pangloss-text-policy/v1` TOML document as Layer 3 (`workspace` override) on the matching slot (or all slots when unlabelled in a multi-grammar session).
    pub fn with_workspace_text_policy(self, raw_toml: &str) -> Result<Self, ErrorBody> {
        let delta = crate::text_policy::TextPolicyDelta::from_text(raw_toml)?;
        let slots = crate::session_slot::resolve_workspace_policy_slots(&self, &delta)?;
        for slot_idx in slots {
            self.overlay
                .set_workspace_text_policy_of(slot_idx, delta.clone())?;
        }
        Ok(self)
    }

    pub(crate) fn set_workspace_text_policy_of(
        &self,
        slot_idx: usize,
        delta: crate::text_policy::TextPolicyDelta,
    ) -> Result<
        (
            Arc<crate::text_policy::TextPolicySnapshot>,
            Arc<crate::text_policy::TextPolicySnapshot>,
        ),
        ErrorBody,
    > {
        self.validate_text_policy_language_of(slot_idx, &delta)?;
        self.overlay.set_workspace_text_policy_of(slot_idx, delta)
    }

    pub(crate) fn clear_workspace_text_policy_of(
        &self,
        slot_idx: usize,
    ) -> Result<
        (
            Arc<crate::text_policy::TextPolicySnapshot>,
            Arc<crate::text_policy::TextPolicySnapshot>,
        ),
        ErrorBody,
    > {
        self.overlay.clear_workspace_text_policy_of(slot_idx)
    }

    /// Replaces the live document-stats caps for this session (`0` for either cap disables live counting).
    /// Does not change `configHash` or `inputsStamp`.
    pub fn with_document_stats_limits(
        mut self,
        limits: crate::morpheme_stats::DocumentStatsLimits,
    ) -> Self {
        self.overlay.set_document_stats_limits(limits);
        self
    }

    /// Applies `profile`'s verdict and suggest cache caps to this session without changing `configHash` or `inputsStamp`.
    pub fn with_cache_profile(self, profile: crate::ResourceProfile) -> Self {
        self.overlay.set_cache_profile(profile);
        self
    }

    /// For a host that must never build a screen inside a call, where no request deadline or cancel reaches the build:
    /// the `screen` op is unknown, and `suggest` and `classify` answer as with no screen.
    pub fn without_screen(mut self) -> Self {
        self.screen_enabled = false;
        self
    }

    pub(crate) fn screen_enabled(&self) -> bool {
        self.screen_enabled
    }

    /// Replaces the cascade screen build byte ceiling for every grammar slot in this session.
    /// Call before `Session::prebuild_screen` or `Session::screen`.
    pub fn with_build_limits(mut self, limits: crate::screen::BuildLimits) -> Self {
        for slot in &mut self.grammars {
            slot.screens = slot
                .screens
                .with_bytes(Arc::clone(&slot.grammar), limits.bytes);
        }
        self
    }

    /// Loads precompiled cascade `layers` into the primary grammar slot so `screen` and `suggest` run without `pg-foma`.
    pub fn with_screen_layers(self, layers: pg_cascade::CascadeLayers) -> Self {
        self.with_slot_screen_layers(0, layers)
    }

    /// Loads precompiled cascade `layers` into grammar slot `slot_idx`.
    pub fn with_slot_screen_layers(
        self,
        slot_idx: usize,
        layers: pg_cascade::CascadeLayers,
    ) -> Self {
        self.with_slot_precompiled_screen(slot_idx, layers, None)
    }

    /// [`Self::with_slot_screen_layers`] with the finished screen tables of `layers`, when there are any.
    pub(crate) fn with_slot_precompiled_screen(
        mut self,
        slot_idx: usize,
        layers: pg_cascade::CascadeLayers,
        screen: Option<pg_cascade::screen::Screen>,
    ) -> Self {
        let slot = &mut self.grammars[slot_idx];
        slot.screens = crate::screen::builds::ScreenBuilds::from_layers(
            Arc::clone(&slot.grammar),
            layers,
            screen,
            slot.screens.screen_bytes(),
        );
        slot.screens.use_guess(slot.config.guess);
        self
    }

    /// Configured cascade screen build byte ceiling for this session.
    pub fn screen_build_bytes(&self) -> u64 {
        self.grammars[0].screens.screen_bytes()
    }

    /// Configured memory and document limits for `documentStats`.
    pub fn document_stats_limits(&self) -> crate::morpheme_stats::DocumentStatsLimits {
        self.overlay.document_stats_limits()
    }

    /// Live per-document word-shape counters held by this session (session-wide limits across all grammars).
    pub fn documents(&self) -> &Mutex<crate::morpheme_stats::Documents> {
        self.overlay.documents()
    }

    /// The training counts held now for slot `0`, if any.
    pub fn training(&self) -> Option<Arc<crate::morpheme_stats::Training>> {
        self.training_of(0)
    }

    pub(crate) fn training_of(
        &self,
        slot_idx: usize,
    ) -> Option<Arc<crate::morpheme_stats::Training>> {
        self.overlay.training_of(slot_idx)
    }

    /// Replaces the training counts of slot `slot_idx` (`None` clears them); returns whether they changed.
    pub(crate) fn replace_training_of(
        &self,
        slot_idx: usize,
        training: Option<crate::morpheme_stats::Training>,
    ) -> bool {
        self.overlay.replace_training_of(slot_idx, training)
    }

    pub(crate) fn training_report_of(
        &self,
        slot_idx: usize,
    ) -> Option<crate::morpheme_stats::TrainingCountsReport> {
        self.overlay.training_report_of(slot_idx)
    }

    pub(crate) fn set_training_report_of(
        &self,
        slot_idx: usize,
        report: Option<crate::morpheme_stats::TrainingCountsReport>,
    ) {
        self.overlay.set_training_report_of(slot_idx, report);
    }

    /// Replaces the lists of `language` (an empty document clears them), under one write lock so two replacements never interleave.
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
        self.overlay.replace_word_lists(language, grammar, document)
    }

    /// The one spelling source for `tag` (exact ASCII case-insensitive), with the language as the session writes it:
    /// a held dictionary, else the grammar slot that binds that language, else (only for a single unlabelled HC XML grammar) slot `0`.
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
        for (idx, slot) in self.grammars.iter().enumerate() {
            if let Some(own) = slot.matched_language(tag) {
                return Some((own, SpellingSource::Grammar(idx)));
            }
        }
        if self.grammars.len() == 1 && self.grammars[0].bound_languages.is_empty() {
            return Some((tag, SpellingSource::Grammar(0)));
        }
        None
    }

    /// Opens a session on HermitCrab XML: the loader for hosts that hand over the document's text.
    pub fn open_hc_xml(xml: &str, config: EngineConfig) -> Result<Self, pg_load::LoadRefusal> {
        let input = GrammarInput::from_hc_xml(xml, config, None)?;
        Ok(Self::open(
            input.grammar,
            input.source,
            input.config,
            input.report,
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
        &self.grammars[0].config
    }

    pub fn grammar(&self) -> &Grammar {
        &self.grammars[0].grammar
    }

    pub(crate) fn grammar_of(&self, slot_idx: usize) -> &Grammar {
        &self.grammars[slot_idx].grammar
    }

    pub(crate) fn grammar_arc_of(&self, slot_idx: usize) -> &Arc<Grammar> {
        &self.grammars[slot_idx].grammar
    }

    /// Pre-extracted immutable grammar sense rows for `lexiconSearch`, built once per grammar slot.
    pub(crate) fn lexicon_search_rows_of(
        &self,
        slot_idx: usize,
    ) -> &[crate::ops::lexicon_search::IndexedRow] {
        let slot = &self.grammars[slot_idx];
        slot.lexicon_search_rows
            .get_or_init(|| crate::ops::lexicon_search::extract_grammar_rows(&slot.grammar))
    }

    /// Pre-indexed case-insensitive entry lookup tables for `lexiconEntry`, built once per grammar slot.
    pub(crate) fn lexicon_entry_index_of(
        &self,
        slot_idx: usize,
    ) -> &crate::ops::lexicon_entry::LexiconEntryIndex {
        let slot = &self.grammars[slot_idx];
        slot.lexicon_entry_index
            .get_or_init(|| crate::ops::lexicon_entry::build_index(&slot.grammar))
    }

    /// The shared primary grammar, for a host that builds a second engine over it.
    pub fn grammar_arc(&self) -> &Arc<Grammar> {
        &self.grammars[0].grammar
    }

    /// Whether every grammar can build its parser, as an error instead of the panic the first parse would raise.
    pub fn check_loadable(&self) -> Result<(), String> {
        for slot in &self.grammars {
            check_grammar_loadable(&slot.grammar, &slot.grammar_id)?;
            slot.grammar_morpher();
        }
        Ok(())
    }

    pub(crate) fn grammar_morpher_of(&self, slot_idx: usize) -> &Arc<Morpher> {
        self.grammars[slot_idx].grammar_morpher()
    }

    pub(crate) fn cost_table_of(
        &self,
        slot_idx: usize,
        wire: &CostTableWire,
    ) -> Result<Arc<CostTable>, String> {
        self.grammars[slot_idx].cost_table(wire)
    }

    /// The supplied-lexicon overlay of the primary grammar.
    pub fn lexicon(&self) -> Result<&SuppliedLexiconRuntime, StructuredError> {
        self.lexicon_of(0)
    }

    pub(crate) fn lexicon_of(
        &self,
        slot_idx: usize,
    ) -> Result<&SuppliedLexiconRuntime, StructuredError> {
        self.overlay.lexicon_of(slot_idx, &self.grammars[slot_idx])
    }

    pub(crate) fn lexicon_revision_of(&self, slot_idx: usize) -> Revision {
        self.overlay.lexicon_revision_of(slot_idx)
    }

    pub(crate) fn parse_view(&self) -> ParseView {
        self.parse_view_of(0)
    }

    pub(crate) fn parse_view_of(&self, slot_idx: usize) -> ParseView {
        self.overlay
            .parse_view_of(slot_idx, &self.grammars[slot_idx])
    }

    pub(crate) fn lexicon_content_hash_of(&self, slot_idx: usize) -> String {
        self.overlay.lexicon_content_hash_of(slot_idx)
    }

    /// Session-wide opaque content stamp for every session input that a `check` answer depends on.
    pub(crate) fn inputs_stamp_with_policies(
        &self,
        marks: &crate::SpellingMarks,
        lists: &crate::HeldWordLists,
        lexicon_hashes: &[&str],
        text_policy_sha256s: &[Option<&str>],
    ) -> String {
        compute_multi_inputs_stamp(
            &self.static_inputs_hash,
            marks,
            lists,
            lexicon_hashes,
            text_policy_sha256s,
        )
    }

    /// Per-grammar `inputsStamp` for `slot_idx`.
    pub(crate) fn grammar_stamp(
        &self,
        slot_idx: usize,
        marks: &crate::SpellingMarks,
        lists: &crate::HeldWordLists,
        lexicon_hash: &str,
        text_policy_sha256: Option<&str>,
    ) -> String {
        let slot = &self.grammars[slot_idx];
        compute_slot_inputs_stamp(
            &slot.static_inputs_hash,
            &slot.bound_languages,
            marks,
            lists,
            lexicon_hash,
            text_policy_sha256,
        )
    }

    pub(crate) fn lexicon_snapshot_of(
        &self,
        slot_idx: usize,
    ) -> Option<Arc<pg_lexicon::LexiconSnapshot>> {
        self.overlay.lexicon_snapshot_of(slot_idx)
    }

    /// The parser a `parse` request runs on: the primary grammar's, plus every supplied root added so far.
    pub fn parse_morpher(&self) -> Arc<Morpher> {
        self.parse_view_of(0).morpher
    }

    /// The identity of the primary grammar: `pg1:<semantic>:<writing systems>:<engine build>`.
    pub fn grammar_id(&self) -> &str {
        &self.grammars[0].grammar_id
    }

    pub(crate) fn grammar_id_of(&self, slot_idx: usize) -> &str {
        &self.grammars[slot_idx].grammar_id
    }

    /// The effective options that change an answer (limits, guess roots, redundant-deletion pruning, grammars, dictionaries), hashed.
    pub fn config_hash(&self) -> &str {
        &self.config_hash
    }

    /// The `ready` record: the first line a server writes.
    pub fn ready(&self) -> Ready {
        let lists = self.word_lists();
        let lexicon_hashes: Vec<String> = (0..self.grammars.len())
            .map(|i| self.overlay.lexicon_content_hash_of(i))
            .collect();
        let hash_refs: Vec<&str> = lexicon_hashes.iter().map(String::as_str).collect();
        let empty_marks = crate::SpellingMarks::default();
        let policy_stamps = self.overlay.text_policy_stamps();
        let policy_refs: Vec<Option<&str>> = policy_stamps.iter().map(Option::as_deref).collect();
        let inputs_stamp = compute_multi_inputs_stamp(
            &self.static_inputs_hash,
            &empty_marks,
            &lists,
            &hash_refs,
            &policy_refs,
        );
        let grammars = if self.grammars.len() > 1 {
            self.grammars
                .iter()
                .enumerate()
                .map(|(i, slot)| {
                    let mut entry = slot.entry(
                        i == 0,
                        &empty_marks,
                        &lists,
                        &lexicon_hashes[i],
                        !self.script_inventory_of(i).is_empty(),
                        policy_refs[i],
                    );
                    entry.training_counts = self.training_report_of(i);
                    entry
                })
                .collect()
        } else {
            Vec::new()
        };
        let slot_stamps = if self.grammars.len() > 1 {
            self.grammars
                .iter()
                .zip(&lexicon_hashes)
                .map(|(slot, hash)| {
                    (
                        slot.static_inputs_hash.clone(),
                        slot.bound_languages.clone(),
                        hash.clone(),
                    )
                })
                .collect()
        } else {
            Vec::new()
        };
        let stamp_inputs = ReadyStampInputs {
            static_hash: self.static_inputs_hash.clone(),
            lists,
            lexicon_hashes,
            slot_stamps,
            text_policy_sha256s: policy_stamps,
        };
        let primary = &self.grammars[0];
        let capabilities: Vec<String> = Op::NAMES
            .iter()
            .copied()
            .filter(|name| self.screen_enabled || *name != "screen")
            .chain((!self.dictionaries.is_empty()).then_some("dictionaries"))
            .chain((self.grammars.len() > 1).then_some("multiGrammar"))
            .chain([pg_parse::COMPOUND_SPLIT_CAPABILITY])
            .map(str::to_string)
            .collect();
        Ready {
            type_: ReadyType::Ready,
            schema: SCHEMA.to_string(),
            schema_version: SCHEMA_VERSION,
            load_ms: self.grammars.iter().map(|g| g.report.load_ms).sum(),
            diagnostics: primary.diagnostics(),
            engine: self.engine.clone(),
            grammar_id: primary.grammar_id.clone(),
            grammar_id_parts: primary.grammar_id_parts.clone(),
            language_name: pg_lexicon::lexicon_grammar_name(&primary.grammar),
            config_hash: self.config_hash.clone(),
            inputs_stamp,
            capabilities,
            limits: self.ceilings,
            suggest_staging: SuggestStaging::recommended(),
            writing_systems: WritingSystems::from_metadata(&primary.report.metadata),
            has_script_inventory: !self.script_inventory_of(0).is_empty(),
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
            grammars,
            failed_grammars: Vec::new(),
            spelling_marks: Vec::new(),
            timing: primary.report.timing,
            training_counts: self.training_report_of(0),
            stamp_inputs,
        }
    }

    /// Stores a `.pgpack` `T0AC` tier-0 accepted list on slot `slot_idx`.
    pub(crate) fn set_tier0_of(&self, slot_idx: usize, list: Arc<pg_pack::Tier0AcceptedList>) {
        let _ = self.grammars[slot_idx].tier0.set(list);
    }

    /// Returns the `.pgpack` `T0AC` tier-0 accepted list loaded on slot `slot_idx`, if any.
    pub fn tier0_of(&self, slot_idx: usize) -> Option<&Arc<pg_pack::Tier0AcceptedList>> {
        self.grammars[slot_idx].tier0.get()
    }

    /// Stores validated `.pgpack` `SWGT` speller weights on slot `slot_idx` at most once.
    pub(crate) fn set_speller_weights_of(
        &self,
        slot_idx: usize,
        weights: Arc<crate::suggest_weights::SuggestWeights>,
    ) -> Result<(), String> {
        let Some(slot) = self.grammars.get(slot_idx) else {
            return Err(format!(
                "grammar slot {slot_idx} out of range (count {})",
                self.grammars.len()
            ));
        };
        slot.speller_weights
            .set(weights)
            .map_err(|_| format!("SWGT speller weights already set on grammar slot {slot_idx}"))
    }

    /// Returns the `.pgpack` `SWGT` speller weights loaded on slot `slot_idx`, if any.
    pub fn speller_weights_of(
        &self,
        slot_idx: usize,
    ) -> Option<&Arc<crate::suggest_weights::SuggestWeights>> {
        self.grammars[slot_idx].speller_weights.get()
    }

    /// Returns the `.pgpack` `SWGT` speller weights loaded on slot `0`, if any.
    pub fn speller_weights(&self) -> Option<&Arc<crate::suggest_weights::SuggestWeights>> {
        self.speller_weights_of(0)
    }

    pub(crate) fn parse_options_of(&self, slot_idx: usize) -> &ParseOptions {
        &self.grammars[slot_idx].opts
    }

    pub(crate) fn trace_metadata_of(&self, slot_idx: usize) -> &TraceMetadata {
        self.grammars[slot_idx].trace_metadata()
    }

    pub fn screen(
        &self,
        interrupt: &pg_cascade::Interrupt,
    ) -> Result<&crate::screen::ScreenSession, crate::screen::ScreenWaitError> {
        self.screen_of(0, interrupt)
    }

    pub(crate) fn screen_of(
        &self,
        slot_idx: usize,
        interrupt: &pg_cascade::Interrupt,
    ) -> Result<&crate::screen::ScreenSession, crate::screen::ScreenWaitError> {
        self.grammars[slot_idx].screens.get(interrupt)
    }

    /// The screen for a list of `words` words, with the template stage when that pays, and how the stage stands.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn screen_for_words(
        &self,
        slot_idx: usize,
        words: usize,
        interrupt: &pg_cascade::Interrupt,
    ) -> Result<
        (&crate::screen::ScreenSession, crate::screen::StageStatus),
        crate::screen::ScreenWaitError,
    > {
        self.grammars[slot_idx]
            .screens
            .get_for_words(words, interrupt)
    }

    pub(crate) fn screen_now_of(
        &self,
        slot_idx: usize,
    ) -> Result<Option<&crate::screen::ScreenSession>, crate::screen::ScreenWaitError> {
        self.grammars[slot_idx].screens.peek()
    }

    pub(crate) fn has_screen_source_of(&self, slot_idx: usize) -> bool {
        self.screen_enabled && self.grammars[slot_idx].screens.has_source()
    }

    /// Builds every grammar's screen from its loaded layers now, waiting for it, so that no later request builds one. A
    /// host with no threads (the browser) builds a screen inside the first `suggest` that needs it, where a cancel cannot
    /// reach the build; calling this at load time moves that cost to where the host expects to wait. A grammar with no
    /// screen source, or whose build is refused, is left as it is: its requests answer `Absent` or `Refused` as before.
    pub fn build_screens(&self) {
        for slot in &self.grammars {
            let _ = slot.screens.get(&pg_cascade::Interrupt::never());
        }
    }

    /// Tells every grammar's screen build whether to add the template stage. Call before the first `screen`.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn use_template_stage(&self, choice: crate::screen::StageChoice) {
        for slot in &self.grammars {
            slot.screens.use_template_stage(choice);
        }
    }

    /// Enables explicit opt-in disk caching of compiled `CascadeLayers` (`screen --cache-dir`).
    /// Call before the first `screen` or `prebuild_screen`; when omitted, no disk cache is read or written.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn use_cascade_cache(&self, cache: crate::screen::CascadeCacheConfig) {
        self.grammars[0].screens.use_cascade_cache(cache);
    }

    /// Starts background screen warm-up sequentially across all grammars on one nice-10 worker thread.
    pub fn prebuild_screen(&self) {
        let builds: Vec<_> = self
            .grammars
            .iter()
            .map(|slot| Arc::clone(&slot.screens))
            .collect();
        crate::screen::builds::ScreenBuilds::prebuild_sequential(builds);
    }

    #[cfg(test)]
    pub(crate) fn screen_builds(&self) -> &Arc<crate::screen::builds::ScreenBuilds> {
        &self.grammars[0].screens
    }

    pub(crate) fn guess_of(&self, slot_idx: usize) -> bool {
        self.grammars[slot_idx].config.guess == Some(true)
    }

    pub(crate) fn timing_enabled_of(&self, slot_idx: usize) -> bool {
        self.grammars[slot_idx].report.timing.is_some()
    }

    pub(crate) fn identities_of(&self, slot_idx: usize) -> &StatsIdentityCatalog {
        let slot = &self.grammars[slot_idx];
        slot.identities
            .get_or_init(|| StatsIdentityCatalog::new(&slot.grammar))
    }

    pub(crate) fn rule_identities_of(
        &self,
        slot_idx: usize,
    ) -> &crate::grammar_runtime::RuleIdentities {
        self.grammars[slot_idx].rule_identities()
    }

    pub(crate) fn feature_abbreviations_of(&self, slot_idx: usize) -> &FeatureAbbreviations {
        &self.grammars[slot_idx].feature_abbreviations
    }
}

impl Drop for Session {
    /// Closing the session stops any screen builds still running.
    fn drop(&mut self) {
        for slot in &self.grammars {
            slot.screens.close();
        }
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
    /// The loaded primary grammar's identity, `pg1:<semantic>:<writing systems>:<engine build>`.
    pub grammar_id: String,
    /// The three parts of `grammarId`, so a host can tell which one changed.
    pub grammar_id_parts: GrammarIdParts,
    /// The canonical `Language.Name` that `lexicon` validates `grammarName` against; omitted when the grammar has no name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language_name: Option<String>,
    /// A hash of the effective session options that change an answer. The same value is echoed on every result.
    pub config_hash: String,
    /// Opaque content stamp of every session input that `check` answers depend on.
    pub inputs_stamp: String,
    #[serde(skip)]
    #[cfg_attr(feature = "schema", schemars(skip))]
    pub(crate) stamp_inputs: ReadyStampInputs,
    /// The ops this server answers. One entry per `op` the contract defines and this adapter serves.
    pub capabilities: Vec<String>,
    /// The per-word ceilings every request runs under.
    pub limits: Limits,
    /// The `suggest` staging PanGloss recommends an app asks for, as `firstAnswerMs` and `timeoutMs`.
    pub suggest_staging: SuggestStaging,
    /// The primary project's current vernacular and analysis writing systems, for display. Not part of `grammarId`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub writing_systems: Option<WritingSystems>,
    /// Whether the primary grammar's script inventory holds at least one letter.
    #[serde(rename = "hasScriptInventory")]
    pub has_script_inventory: bool,
    /// The Hunspell packs this session holds, one per language, in load order; absent when it holds none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dictionaries: Vec<DictionaryEntry>,
    /// All grammars held by this session in load order (`grammars[0]` is primary). Omitted when the session holds only one grammar.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub grammars: Vec<GrammarEntry>,
    /// Grammars that failed to load during startup; omitted when every grammar loaded.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub failed_grammars: Vec<FailedGrammarEntry>,
    /// The spelling-marks documents the service holds, one per language, in the order given; absent when it holds none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub spelling_marks: Vec<crate::SpellingMarksEntry>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timing: Option<LoadTiming>,
    /// Training-text morpheme counts status for the primary grammar; omitted when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub training_counts: Option<crate::morpheme_stats::TrainingCountsReport>,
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
    Grammar(usize),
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
    /// A text policy's `[non_word_rules]` match.
    Policy,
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

/// One writing system; `direction`, `defaultFont`, `exemplar`, `auxiliary` and `punctuation` are absent for a tag with no LDML (or absent LDML elements).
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
    pub exemplar: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auxiliary: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub punctuation: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default: Option<bool>,
}

impl WritingSystems {
    /// `None` when the grammar has no project writing systems (a HermitCrab XML grammar).
    pub(crate) fn from_metadata(metadata: &TraceMetadata) -> Option<Self> {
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
                        exemplar: ldml.and_then(|ws| ws.exemplar.clone()),
                        auxiliary: ldml.and_then(|ws| ws.auxiliary.clone()),
                        punctuation: ldml.and_then(|ws| ws.punctuation.clone()),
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

#[cfg(test)]
mod writing_system_tests {
    use super::*;

    #[test]
    fn writing_systems_emit_exemplars_when_present_and_omit_when_absent() {
        let metadata = TraceMetadata {
            vernacular_writing_systems: vec!["fx".into()],
            analysis_writing_systems: vec!["en".into()],
            writing_systems: vec![
                pg_snapshot::WritingSystem {
                    tag: "fx".into(),
                    direction: Some(pg_snapshot::Direction::Ltr),
                    default_font: Some("Charis".into()),
                    exemplar: Some(vec!["a".into(), "b".into(), "ch".into()]),
                    auxiliary: Some(vec!["q".into()]),
                    punctuation: Some(vec![",".into(), ".".into()]),
                },
                pg_snapshot::WritingSystem {
                    tag: "en".into(),
                    direction: Some(pg_snapshot::Direction::Ltr),
                    default_font: None,
                    exemplar: None,
                    auxiliary: None,
                    punctuation: None,
                },
            ],
            ..Default::default()
        };

        let json = serde_json::to_value(WritingSystems::from_metadata(&metadata).unwrap()).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "vernacular": [
                    {
                        "tag": "fx",
                        "direction": "ltr",
                        "defaultFont": "Charis",
                        "exemplar": ["a", "b", "ch"],
                        "auxiliary": ["q"],
                        "punctuation": [",", "."],
                        "default": true
                    }
                ],
                "analysis": [
                    {
                        "tag": "en",
                        "direction": "ltr",
                        "default": true
                    }
                ]
            })
        );
    }
}
