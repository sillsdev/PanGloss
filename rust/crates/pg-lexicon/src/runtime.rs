use crate::{
    AddRequest, ClassCatalog, ClassInfo, ClassSignature, Clock, EntryAuthority, EntryId, IdSource,
    MutationResult, OsIdSource, Revision, SignatureId, StemShape, StructuredError, SuppliedEntry,
    UtcClock, ValidationState,
};
use pg_grammar::model::Grammar;
use pg_parse::{Morpher, ParseOutcome, RootAuthority, SuppliedRoot, SuppliedRootOverlay};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
#[cfg(any(test, feature = "test-hooks"))]
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};

pub const LEXICON_SCHEMA_VERSION: u32 = 2;

/// The entry id of every root a preview adds ([`SuppliedLexiconRuntime::preview_morpher`]); no stored entry has it.
pub const PREVIEW_ENTRY_ID: &str = "pgl_AAAAAAAAAAAAAAAAAAAAAA";

/// The stem and signature a preview root was added with, or `None` for any other root.
pub fn preview_root(root: &SuppliedRoot) -> Option<(String, SignatureId)> {
    if root.entry_id != PREVIEW_ENTRY_ID {
        return None;
    }
    let (_, signature) = root.realization_id.rsplit_once(':')?;
    Some((
        root.lexical_spelling.clone(),
        SignatureId::parse(signature).ok()?,
    ))
}

/// One stem a preview adds, and the classes it is stored under.
#[derive(Debug, Clone, Copy)]
pub struct PreviewCandidate<'a> {
    pub stem: &'a str,
    pub signatures: &'a [SignatureId],
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct LexiconDocument {
    pub schema_version: u32,
    pub grammar_name: String,
    pub source_grammar_fingerprint: String,
    pub gloss_language: Option<String>,
    pub signatures: Vec<ClassSignature>,
    pub entries: Vec<SuppliedEntry>,
}

/// A supplied entry's missing class signature moved automatically to its unique successor class.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReboundStem {
    pub id: EntryId,
    pub old_signature: SignatureId,
    pub new_signature: SignatureId,
}

/// A missing class signature on an inactive entry and any classes in the updated grammar sharing its POS and inflection class.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UnresolvedSignature {
    pub id: EntryId,
    pub old_signature: SignatureId,
    pub candidates: Vec<SignatureId>,
}

/// An active supplied entry whose normalized form matches one or more official grammar entries under a different id.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LikelyDuplicate {
    pub id: EntryId,
    pub form: String,
    pub official_entry_ids: Vec<String>,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReconciliationReport {
    pub exact_match: bool,
    pub compatible_migration: bool,
    pub inactive_entries: Vec<EntryId>,
    pub superseded_entries: Vec<EntryId>,
    pub revision: Revision,
    pub changed: bool,
    /// Missing class signatures automatically rebound to their unique successor class.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rebound_stems: Vec<ReboundStem>,
    /// Missing class signatures kept inactive alongside their matching successor candidates.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unresolved_signatures: Vec<UnresolvedSignature>,
    /// Active supplied entries sharing a normalized form with an official entry under a different id.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub likely_duplicates: Vec<LikelyDuplicate>,
}

#[derive(Debug)]
pub struct LexiconSnapshot {
    revision: Revision,
    entries: Vec<SuppliedEntry>,
    mappings: BTreeMap<crate::SignatureId, ClassSignature>,
    gloss_language: Option<String>,
    overlay: Arc<SuppliedRootOverlay>,
    roots: BTreeMap<String, SuppliedRoot>,
    active_content_hash: String,
}

impl LexiconSnapshot {
    pub fn revision(&self) -> &Revision {
        &self.revision
    }
    pub fn entries(&self) -> &[SuppliedEntry] {
        &self.entries
    }
    /// Whether the overlay adds or hides a root; an empty one parses exactly as the grammar alone.
    pub fn has_roots(&self) -> bool {
        !self.overlay.is_empty()
    }
    pub fn overlay(&self) -> &Arc<SuppliedRootOverlay> {
        &self.overlay
    }
    /// Active supplied root realizations in this snapshot, keyed by realization ID.
    pub fn active_roots(&self) -> &BTreeMap<String, SuppliedRoot> {
        &self.roots
    }
    /// Signature mappings stored in this snapshot.
    pub fn mappings(&self) -> &BTreeMap<crate::SignatureId, ClassSignature> {
        &self.mappings
    }
    /// Gloss language configured for this snapshot, if any.
    pub fn gloss_language(&self) -> Option<&str> {
        self.gloss_language.as_deref()
    }
    /// Canonical SHA-256 hex digest of the active supplied roots and overrides in this snapshot (independent of revision counters, entry IDs, glosses, and timestamps).
    pub fn active_content_hash(&self) -> &str {
        &self.active_content_hash
    }

    /// Active roots of `entry_id`, one per realization (one per class signature), in realization-id order. Empty for an unknown, inactive, or superseded entry.
    pub fn roots_of(&self, entry_id: &str) -> Vec<&SuppliedRoot> {
        self.roots
            .values()
            .filter(|root| root.entry_id == entry_id)
            .collect()
    }

    pub(crate) fn canonical_root(&self, root: &SuppliedRoot) -> Option<&SuppliedRoot> {
        self.roots
            .get(&root.realization_id)
            .filter(|canonical| *canonical == root)
    }
}

/// Canonical SHA-256 hex digest of an empty active supplied lexicon (no active roots or overrides).
pub fn empty_active_content_hash() -> &'static str {
    static EMPTY: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    EMPTY.get_or_init(|| active_entries_content_hash(&[]))
}

fn active_entries_content_hash(entries: &[SuppliedEntry]) -> String {
    use unicode_normalization::UnicodeNormalization;
    // Only Active entries affect parsing/checking; sort and deduplicate canonically without entry IDs, glosses, or dates.
    let mut active: Vec<(String, Vec<&str>, Option<String>)> = entries
        .iter()
        .filter(|entry| matches!(entry.state, ValidationState::Active))
        .map(|entry| {
            let stem: String = entry.stem.nfd().collect();
            let mut signatures: Vec<&str> =
                entry.signatures.iter().map(SignatureId::as_str).collect();
            signatures.sort_unstable();
            let override_id = match &entry.authority {
                EntryAuthority::Supplied => None,
                EntryAuthority::SuppliedOverride {
                    official_entry_id, ..
                } => Some(official_entry_id.to_ascii_lowercase()),
            };
            (stem, signatures, override_id)
        })
        .collect();
    active.sort();
    active.dedup();
    let bytes = serde_json::to_vec(&active).expect("active lexicon entries serialize");
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write;
        write!(&mut out, "{byte:02x}").expect("writing to String cannot fail");
    }
    out
}

/// The class infos of one revision, shared.
pub type ClassInfos = Arc<BTreeMap<SignatureId, ClassInfo>>;

pub struct SuppliedLexiconRuntime {
    pub(crate) grammar: Arc<Grammar>,
    catalog: ClassCatalog,
    grammar_name: String,
    source_fingerprint: String,
    engine_config: pg_parse::EngineConfig,
    /// Optional base parser compiled from the same grammar and config whose `Arc<RuleCache>` every overlay parser reuses.
    shared_base: Option<Arc<Morpher>>,
    mutation: Mutex<()>,
    ids: Mutex<Box<dyn IdSource + Send>>,
    clock: Mutex<Box<dyn Clock + Send>>,
    state: RwLock<Arc<LexiconSnapshot>>,
    /// The parser over the overlay of one revision, built on first use and replaced when the revision moves.
    engine: Mutex<Option<(Revision, Arc<Morpher>)>>,
    /// The wildcard parser: a compiled artifact, one per open grammar and revision, not a memo (#1256).
    wildcard_engine: Mutex<Option<(Revision, Arc<Morpher>)>>,
    /// The class infos of one revision: a table built from the catalog and the active added stems when the revision first asks, replaced when it moves. A per-revision artifact, not a memo; bounded by three roots per class.
    class_infos: Mutex<Option<(Revision, ClassInfos)>>,
    /// How root-like a stem looks: a model of the grammar's roots and the active added stems, built when a revision first asks and replaced when it moves; size-bounded.
    stem_shape: Mutex<Option<(Revision, Arc<StemShape>)>>,
    /// How many wildcard parsers were built, for the test that one serves many requests.
    #[cfg(any(test, feature = "test-hooks"))]
    wildcard_builds: std::sync::atomic::AtomicUsize,
    #[cfg(any(test, feature = "test-hooks"))]
    force_next_mutation_panic: AtomicBool,
}

/// The `grammarName` a LexiconDocument for `grammar` carries: the grammar's name, trimmed; `None` when it has none.
pub fn lexicon_grammar_name(grammar: &Grammar) -> Option<String> {
    let name = grammar.name.as_deref()?.trim();
    (!name.is_empty()).then(|| name.to_string())
}

fn check_stem(stem: &str) -> Result<(), StructuredError> {
    if stem.trim().is_empty() {
        return Err(error("invalid_stem", "stem cannot be empty"));
    }
    Ok(())
}

/// The rules one entry must meet whatever the grammar says of its shape and classes.
fn check_entry(
    stem: &str,
    gloss: &str,
    signatures: &[crate::SignatureId],
    gloss_language: Option<&str>,
) -> Result<(), StructuredError> {
    check_stem(stem)?;
    if !gloss.is_empty() && gloss_language.is_none() {
        return Err(error(
            "gloss_language_required",
            "a nonblank gloss requires a gloss language",
        ));
    }
    if signatures.is_empty() {
        return Err(error(
            "invalid_signatures",
            "at least one signature is required",
        ));
    }
    Ok(())
}

/// A stem that keeps a segment a deletion rule may reinsert is tried only when it ends in a character at least this share of the grammar's roots end in.
const HIDDEN_FINAL_SHARE: f64 = 0.05;

impl SuppliedLexiconRuntime {
    pub fn new(grammar: Arc<Grammar>, grammar_source: &str) -> Result<Self, StructuredError> {
        Self::with_policy(grammar, grammar_source, pg_parse::EngineConfig::browser())
    }

    pub fn with_policy(
        grammar: Arc<Grammar>,
        grammar_source: &str,
        engine_config: pg_parse::EngineConfig,
    ) -> Result<Self, StructuredError> {
        Self::with_sources_and_policy(grammar, grammar_source, OsIdSource, UtcClock, engine_config)
    }

    pub fn with_sources<I, C>(
        grammar: Arc<Grammar>,
        grammar_source: &str,
        ids: I,
        clock: C,
    ) -> Result<Self, StructuredError>
    where
        I: IdSource + Send + 'static,
        C: Clock + Send + 'static,
    {
        Self::with_sources_and_policy(
            grammar,
            grammar_source,
            ids,
            clock,
            pg_parse::EngineConfig::browser(),
        )
    }

    pub fn with_sources_and_policy<I, C>(
        grammar: Arc<Grammar>,
        grammar_source: &str,
        ids: I,
        clock: C,
        engine_config: pg_parse::EngineConfig,
    ) -> Result<Self, StructuredError>
    where
        I: IdSource + Send + 'static,
        C: Clock + Send + 'static,
    {
        let catalog = ClassCatalog::from_grammar(&grammar)
            .map_err(|message| error("invalid_catalog", message))?;
        let grammar_name = lexicon_grammar_name(&grammar).ok_or_else(|| {
            error(
                "missing_grammar_name",
                "grammar has no name, or a blank one",
            )
        })?;
        let snapshot = LexiconSnapshot {
            revision: Revision::new(0),
            entries: Vec::new(),
            mappings: BTreeMap::new(),
            gloss_language: None,
            overlay: Arc::new(SuppliedRootOverlay::empty(&grammar)),
            roots: BTreeMap::new(),
            active_content_hash: empty_active_content_hash().to_string(),
        };
        Ok(Self {
            grammar,
            catalog,
            grammar_name,
            source_fingerprint: grammar_source_fingerprint(grammar_source),
            engine_config,
            shared_base: None,
            mutation: Mutex::new(()),
            ids: Mutex::new(Box::new(ids)),
            clock: Mutex::new(Box::new(clock)),
            state: RwLock::new(Arc::new(snapshot)),
            engine: Mutex::new(None),
            wildcard_engine: Mutex::new(None),
            class_infos: Mutex::new(None),
            stem_shape: Mutex::new(None),
            #[cfg(any(test, feature = "test-hooks"))]
            wildcard_builds: std::sync::atomic::AtomicUsize::new(0),
            #[cfg(any(test, feature = "test-hooks"))]
            force_next_mutation_panic: AtomicBool::new(false),
        })
    }

    pub fn catalog(&self) -> &ClassCatalog {
        &self.catalog
    }

    pub fn source_fingerprint(&self) -> &str {
        &self.source_fingerprint
    }

    pub fn engine_config(&self) -> pg_parse::EngineConfig {
        self.engine_config
    }

    /// Reuses `base`'s compiled rule cache when building overlay, preview, and wildcard parsers if `base`
    /// was compiled from this same grammar with matching cache switches; otherwise ignores `base` and builds its own.
    pub fn sharing_rule_cache_with(mut self, base: Arc<Morpher>) -> Self {
        if std::ptr::eq(base.grammar(), self.grammar.as_ref())
            && base.matches_rule_cache_switches(&self.engine_config.switches)
        {
            self.shared_base = Some(base);
        }
        self
    }

    /// The parser that sees `snapshot`'s overlay. One is built per revision, so a run of lookups pays for the build once.
    pub fn morpher(&self, snapshot: &LexiconSnapshot) -> Arc<Morpher> {
        let mut engine = self
            .engine
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some((revision, morpher)) = engine.as_ref() {
            if revision == snapshot.revision() {
                return Arc::clone(morpher);
            }
        }
        let morpher = Arc::new(match &self.shared_base {
            Some(base) => self
                .engine_config
                .build_with_overlay_sharing(base, Arc::clone(snapshot.overlay())),
            None => self
                .engine_config
                .build_with_overlay(Arc::clone(&self.grammar), Arc::clone(snapshot.overlay())),
        });
        *engine = Some((snapshot.revision().clone(), Arc::clone(&morpher)));
        morpher
    }

    /// One parser that sees the lexicon as it is now plus every candidate stem under each of its signatures, for "what
    /// if this stem were added" questions. The lexicon, its revision and every cached verdict are untouched; the preview
    /// roots carry [`PREVIEW_ENTRY_ID`], and [`preview_root`] names the stem and signature a reading used.
    pub fn preview_morpher(
        &self,
        candidates: &[PreviewCandidate<'_>],
    ) -> Result<Morpher, StructuredError> {
        Ok(self
            .preview_morpher_bounded(candidates, |_| None::<std::convert::Infallible>)?
            .expect("infallible stop callback never fires"))
    }

    /// Bounded variant of `Self::preview_morpher` that layers only `candidates` over the snapshot's overlay.
    pub fn preview_morpher_bounded<S>(
        &self,
        candidates: &[PreviewCandidate<'_>],
        mut check_stop: impl FnMut(usize) -> Option<S>,
    ) -> Result<Result<Morpher, S>, StructuredError> {
        let snapshot = self.snapshot();
        let mut extra = Vec::new();
        let mut steps: usize = 0;
        for (index, candidate) in candidates.iter().enumerate() {
            steps = steps.saturating_add(1);
            if let Some(stopped) = check_stop(steps) {
                return Ok(Err(stopped));
            }
            check_stem(candidate.stem)?;
            crate::validate_shape(&self.grammar, candidate.stem)
                .map_err(|message| error("invalid_shape", message))?;
            if candidate.signatures.is_empty() {
                return Err(error(
                    "invalid_signatures",
                    "at least one signature is required",
                ));
            }
            for signature in candidate.signatures {
                steps = steps.saturating_add(1);
                if let Some(stopped) = check_stop(steps) {
                    return Ok(Err(stopped));
                }
                let resolved = self
                    .catalog
                    .resolved(signature)
                    .ok_or_else(|| error("unknown_signature", "unknown signature ID"))?;
                extra.push(SuppliedRoot {
                    entry_id: PREVIEW_ENTRY_ID.to_string(),
                    realization_id: format!("{PREVIEW_ENTRY_ID}:{index}:{}", signature.as_str()),
                    lexical_spelling: candidate.stem.to_string(),
                    gloss: String::new(),
                    syn_fs: self.grammar.fs_interner.get(resolved.syn_fs).clone(),
                    mpr: resolved.mpr.clone(),
                    stratum: resolved.stratum,
                    authority: RootAuthority::Supplied,
                });
            }
        }
        let overlay = match SuppliedRootOverlay::with_extra_roots_bounded(
            Arc::clone(snapshot.overlay()),
            &self.grammar,
            extra,
            |_| {
                steps = steps.saturating_add(1);
                check_stop(steps)
            },
        )
        .map_err(|message| error("invalid_overlay", message))?
        {
            Ok(overlay) => overlay,
            Err(stopped) => return Ok(Err(stopped)),
        };
        if let Some(stopped) = check_stop(steps) {
            return Ok(Err(stopped));
        }
        let base = match &self.shared_base {
            Some(base) => Arc::clone(base),
            None => self.morpher(&snapshot),
        };
        Ok(Ok(self
            .engine_config
            .build_with_overlay_sharing(&base, Arc::new(overlay))))
    }

    /// A parser that sees the lexicon as it is now plus one wildcard root per class of the catalog, for "what stems could
    /// this word have" questions: a guessing parse reads each analysis word's whole shape as an unknown stem of every
    /// class. Wildcards live only on the returned parser's overlay, so the lexicon, its revision, `configHash` and every
    /// cached verdict are untouched. Classes are ordered most entries first, then by id, and at most `max_synthesis`
    /// (analysis word, class) syntheses are tried per parse. The parse stops early once `settle` stems that `offers` accepts
    /// can no longer be outranked (`ParseRun::settle`, set per parse) and an unwritable stem never counts toward that
    /// stop. Each reading's root carries [`PREVIEW_ENTRY_ID`], and [`preview_root`] names its class.
    ///
    /// The parser is built once per lexicon revision and shared: a later call at the same revision gets the same
    /// parser, and a call after the revision moved builds a new one and drops the old.
    pub fn wildcard_morpher(&self, max_synthesis: usize) -> Result<Arc<Morpher>, StructuredError> {
        let snapshot = self.snapshot();
        let mut cached = self
            .wildcard_engine
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some((revision, morpher)) = cached.as_ref() {
            if revision == snapshot.revision() {
                return Ok(Arc::clone(morpher));
            }
        }
        let roots: Vec<SuppliedRoot> = snapshot.roots.values().cloned().collect();
        let mut classes: Vec<&crate::signature::ResolvedSignature> =
            self.catalog.resolved_all().iter().collect();
        classes.sort_by(|a, b| {
            b.signature
                .entry_count
                .cmp(&a.signature.entry_count)
                .then_with(|| a.signature.id.cmp(&b.signature.id))
        });
        let wildcards = classes
            .into_iter()
            .map(|resolved| SuppliedRoot {
                entry_id: PREVIEW_ENTRY_ID.to_string(),
                realization_id: format!("{PREVIEW_ENTRY_ID}:{}", resolved.signature.id.as_str()),
                lexical_spelling: String::new(),
                gloss: String::new(),
                syn_fs: self.grammar.fs_interner.get(resolved.syn_fs).clone(),
                mpr: resolved.mpr.clone(),
                stratum: resolved.stratum,
                authority: RootAuthority::Supplied,
            })
            .collect();
        let overlay = SuppliedRootOverlay::build(&self.grammar, roots)
            .and_then(|overlay| overlay.with_wildcards(&self.grammar, wildcards, max_synthesis))
            .map(|overlay| {
                let grammar = Arc::clone(&self.grammar);
                let shape = self.stem_shape();
                // A reading's stem is the engine's own segments, already NFD.
                overlay
                    .offering(move |stem| crate::validate_shape(&grammar, stem).is_ok())
                    .keeping_hidden_when(move |stem| {
                        use unicode_normalization::UnicodeNormalization;
                        stem.nfc()
                            .last()
                            .is_some_and(|last| shape.ends_roots(last, HIDDEN_FINAL_SHARE))
                    })
            })
            .map_err(|message| error("invalid_overlay", message))?;
        // Reuse the runtime's shared base rule cache when present; otherwise share the current revision parser's cache.
        let base = match &self.shared_base {
            Some(base) => Arc::clone(base),
            None => self.morpher(&snapshot),
        };
        let morpher = Arc::new(
            self.engine_config
                .build_with_overlay_sharing(&base, Arc::new(overlay)),
        );
        #[cfg(any(test, feature = "test-hooks"))]
        self.wildcard_builds
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        *cached = Some((snapshot.revision().clone(), Arc::clone(&morpher)));
        Ok(morpher)
    }

    /// The info of every class of the catalog at the current lexicon revision: the sample roots are the grammar's own, then the added stems of the class. Built once per revision and shared.
    pub fn class_infos(&self) -> ClassInfos {
        let snapshot = self.snapshot();
        let mut cached = self
            .class_infos
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some((revision, infos)) = cached.as_ref() {
            if revision == snapshot.revision() {
                return Arc::clone(infos);
            }
        }
        let added: Vec<(SignatureId, &str)> = snapshot
            .roots
            .values()
            .filter_map(|root| {
                let (_, signature) = root.realization_id.rsplit_once(':')?;
                Some((
                    SignatureId::parse(signature).ok()?,
                    root.lexical_spelling.as_str(),
                ))
            })
            .collect();
        let infos: ClassInfos = Arc::new(
            self.catalog
                .infos_with(added.iter().map(|(id, stem)| (id, *stem)))
                .into_iter()
                .collect(),
        );
        *cached = Some((snapshot.revision().clone(), Arc::clone(&infos)));
        infos
    }

    /// The model of how root-like a stem is at the current lexicon revision: the grammar's roots, then the active added stems. Built once per revision and shared.
    pub fn stem_shape(&self) -> Arc<StemShape> {
        let snapshot = self.snapshot();
        let mut cached = self
            .stem_shape
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some((revision, shape)) = cached.as_ref() {
            if revision == snapshot.revision() {
                return Arc::clone(shape);
            }
        }
        let shape = Arc::new(StemShape::of_grammar(
            &self.grammar,
            snapshot
                .roots
                .values()
                .map(|root| root.lexical_spelling.as_str()),
        ));
        *cached = Some((snapshot.revision().clone(), Arc::clone(&shape)));
        shape
    }

    /// How many wildcard parsers this runtime has built.
    #[cfg(any(test, feature = "test-hooks"))]
    pub fn wildcard_builds(&self) -> usize {
        self.wildcard_builds
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    pub fn snapshot(&self) -> Arc<LexiconSnapshot> {
        self.state
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    fn begin_mutation(&self) -> std::sync::MutexGuard<'_, ()> {
        let guard = self
            .mutation
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        #[cfg(any(test, feature = "test-hooks"))]
        self.panic_if_mutation_requested();
        guard
    }

    #[cfg(any(test, feature = "test-hooks"))]
    fn panic_if_mutation_requested(&self) {
        if self.force_next_mutation_panic.swap(false, Ordering::SeqCst) {
            panic!("forced supplied lexicon mutation panic");
        }
    }

    #[cfg(any(test, feature = "test-hooks"))]
    #[doc(hidden)]
    pub fn force_next_mutation_panic_for_test(&self) {
        self.force_next_mutation_panic.store(true, Ordering::SeqCst);
    }

    #[cfg(test)]
    #[doc(hidden)]
    pub fn force_state_lock_panic_for_test(&self) {
        let _state = self
            .state
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        panic!("forced supplied lexicon state-lock panic");
    }

    pub fn parse_word(&self, word: &str) -> ParseOutcome {
        let snapshot = self.snapshot();
        self.morpher(&snapshot).parse_word(word)
    }

    pub fn export_document(&self) -> LexiconDocument {
        let snapshot = self.snapshot();
        let referenced: BTreeSet<_> = snapshot
            .entries
            .iter()
            .flat_map(|entry| entry.signatures.iter().cloned())
            .collect();
        LexiconDocument {
            schema_version: LEXICON_SCHEMA_VERSION,
            grammar_name: self.grammar_name.clone(),
            source_grammar_fingerprint: self.source_fingerprint.clone(),
            gloss_language: snapshot.gloss_language.clone(),
            signatures: referenced
                .iter()
                .filter_map(|id| snapshot.mappings.get(id).cloned())
                .collect(),
            entries: snapshot.entries.clone(),
        }
    }

    pub fn add(
        &self,
        request: AddRequest,
    ) -> Result<MutationResult<SuppliedEntry>, StructuredError> {
        let _mutation = self.begin_mutation();
        self.check_revision(&request.expected_revision)?;
        let mut signatures = request.signatures;
        self.validate_active_entry(&request.stem, &request.gloss, &mut signatures)?;
        let id = EntryId::from_bytes(
            self.ids
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .next_128()?,
        );
        let mut document = self.export_document();
        if document.entries.iter().any(|entry| entry.id == id) {
            return Err(error("duplicate_entry_id", "generated duplicate entry ID"));
        }
        let now = self
            .clock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .now();
        let entry = SuppliedEntry {
            id,
            stem: request.stem,
            gloss: request.gloss,
            signatures,
            date_created: now.clone(),
            date_modified: now,
            authority: EntryAuthority::Supplied,
            state: ValidationState::Active,
        };
        document.entries.push(entry.clone());
        self.ensure_current_mappings(&mut document);
        self.import_document_locked(document)?;
        let snapshot = self.snapshot();
        let value = snapshot
            .entries()
            .iter()
            .find(|candidate| candidate.id == entry.id)
            .expect("published entry is present")
            .clone();
        Ok(MutationResult {
            value,
            revision: snapshot.revision().clone(),
            changed: true,
        })
    }

    fn check_revision(&self, expected: &Option<Revision>) -> Result<(), StructuredError> {
        let current = self.snapshot();
        match expected {
            Some(revision) if revision != current.revision() => Err(StructuredError {
                details: serde_json::json!({ "current": current.revision() }),
                ..error("revision_conflict", "expected revision does not match")
            }),
            _ => Ok(()),
        }
    }

    /// What `add` would have refused is refused by the whole-document import too: the same function, not a copy.
    fn validate_active_entry(
        &self,
        stem: &str,
        gloss: &str,
        signatures: &mut Vec<crate::SignatureId>,
    ) -> Result<(), StructuredError> {
        check_entry(
            stem,
            gloss,
            signatures,
            self.snapshot().gloss_language.as_deref(),
        )?;
        crate::validate_shape(&self.grammar, stem)
            .map_err(|message| error("invalid_shape", message))?;
        signatures.sort();
        signatures.dedup();
        if signatures
            .iter()
            .any(|signature| self.catalog.resolved(signature).is_none())
        {
            return Err(error("unknown_signature", "unknown signature ID"));
        }
        Ok(())
    }

    fn ensure_current_mappings(&self, document: &mut LexiconDocument) {
        let retained: BTreeMap<_, _> = document
            .signatures
            .iter()
            .map(|mapping| (mapping.id.clone(), mapping.clone()))
            .collect();
        let referenced: BTreeSet<_> = document
            .entries
            .iter()
            .flat_map(|entry| entry.signatures.iter().cloned())
            .collect();
        document.signatures = referenced
            .iter()
            .filter_map(|id| {
                self.catalog
                    .resolved(id)
                    .map(|resolved| resolved.signature.clone())
                    .or_else(|| retained.get(id).cloned())
            })
            .collect();
    }

    /// Replaces the whole lexicon with `document`.
    pub fn import_document(
        &self,
        document: LexiconDocument,
    ) -> Result<ReconciliationReport, StructuredError> {
        self.import_document_expecting(document, None)
    }

    /// [`Self::import_document`], refused with `revision_conflict` when `expected` is sent and is not the lexicon's revision.
    pub fn import_document_expecting(
        &self,
        document: LexiconDocument,
        expected: Option<Revision>,
    ) -> Result<ReconciliationReport, StructuredError> {
        self.import_document_expecting_with_hook(document, expected, |_, _, _| {})
    }

    /// [`Self::import_document_expecting`], calling `on_committed(old, new, report)` after publishing the snapshot while holding the mutation lock.
    pub fn import_document_expecting_with_hook<F>(
        &self,
        document: LexiconDocument,
        expected: Option<Revision>,
        on_committed: F,
    ) -> Result<ReconciliationReport, StructuredError>
    where
        F: FnOnce(&Arc<LexiconSnapshot>, &Arc<LexiconSnapshot>, &ReconciliationReport),
    {
        let _mutation = self.begin_mutation();
        self.check_revision(&expected)?;
        let (old, new, report) = self.import_document_locked(document)?;
        on_committed(&old, &new, &report);
        Ok(report)
    }

    fn import_document_locked(
        &self,
        document: LexiconDocument,
    ) -> Result<
        (
            Arc<LexiconSnapshot>,
            Arc<LexiconSnapshot>,
            ReconciliationReport,
        ),
        StructuredError,
    > {
        if document.schema_version != LEXICON_SCHEMA_VERSION {
            return Err(error(
                "unsupported_schema",
                "unsupported lexicon schema version",
            ));
        }
        if document.grammar_name != self.grammar_name {
            return Err(error(
                "grammar_name_mismatch",
                "lexicon belongs to another grammar",
            ));
        }
        let mut mappings = BTreeMap::new();
        for mapping in document.signatures {
            if let Some(previous) = mappings.insert(mapping.id.clone(), mapping.clone()) {
                if previous != mapping {
                    return Err(error(
                        "conflicting_signature_mapping",
                        "signature ID has conflicting mappings",
                    ));
                }
                return Err(error(
                    "duplicate_signature_mapping",
                    "duplicate signature mapping",
                ));
            }
        }
        let mut ids = BTreeSet::new();
        for entry in &document.entries {
            if !ids.insert(entry.id.clone()) {
                return Err(error("duplicate_entry_id", "duplicate supplied entry ID"));
            }
            check_entry(
                &entry.stem,
                &entry.gloss,
                &entry.signatures,
                document.gloss_language.as_deref(),
            )?;
            let unique_signatures: BTreeSet<_> = entry.signatures.iter().collect();
            if unique_signatures.len() != entry.signatures.len() {
                return Err(error(
                    "duplicate_signature_reference",
                    "entry contains a duplicate signature reference",
                ));
            }
            if entry.signatures.iter().any(|id| !mappings.contains_key(id)) {
                return Err(error(
                    "missing_signature_mapping",
                    "entry references an unmapped signature",
                ));
            }
            if let EntryAuthority::SuppliedOverride {
                official_entry_id, ..
            } = &entry.authority
            {
                let promoted_id = entry.id.to_dotnet_guid_string()?;
                if !official_entry_id.eq_ignore_ascii_case(&promoted_id)
                    || !self.grammar.entries.iter().any(|official| {
                        official.authored_id.eq_ignore_ascii_case(official_entry_id)
                    })
                {
                    return Err(error(
                        "invalid_override",
                        "override must identify the official entry with the same 128-bit identity",
                    ));
                }
            }
        }

        let exact_match = document.source_grammar_fingerprint == self.source_fingerprint;
        let mut entries = document.entries;
        for entry in &mut entries {
            entry.signatures.sort();
        }
        entries.sort_by(|left, right| left.id.cmp(&right.id));
        let official_by_form = if entries.is_empty() {
            BTreeMap::new()
        } else {
            official_entries_by_form(&self.grammar)
        };
        let mut inactive_entries = Vec::new();
        let mut superseded_entries = Vec::new();
        let mut rebound_stems = Vec::new();
        let mut unresolved_signatures = Vec::new();
        let mut likely_duplicates = Vec::new();
        let mut roots = Vec::new();
        for entry in &mut entries {
            let mut diagnostics = Vec::new();
            if crate::validate_shape(&self.grammar, &entry.stem).is_err() {
                diagnostics.push("invalidShape".to_string());
            }
            let mut pending_rebinds = Vec::new();
            let mut resolved_sigs = Vec::with_capacity(entry.signatures.len());
            for signature in &entry.signatures {
                if self.catalog.resolved(signature).is_some() {
                    resolved_sigs.push(signature.clone());
                    continue;
                }
                let candidates = mappings
                    .get(signature)
                    .map(|old_sig| self.catalog.successor_candidates(old_sig))
                    .unwrap_or_default();
                if let [successor] = candidates.as_slice() {
                    pending_rebinds.push(ReboundStem {
                        id: entry.id.clone(),
                        old_signature: signature.clone(),
                        new_signature: successor.id.clone(),
                    });
                    resolved_sigs.push(successor.id.clone());
                } else {
                    diagnostics.push(format!("missingSignature:{}", signature.as_str()));
                    unresolved_signatures.push(UnresolvedSignature {
                        id: entry.id.clone(),
                        old_signature: signature.clone(),
                        candidates: candidates.into_iter().map(|c| c.id.clone()).collect(),
                    });
                    resolved_sigs.push(signature.clone());
                }
            }
            let promoted_official = entry.id.to_dotnet_guid_string().ok().and_then(|guid| {
                self.grammar
                    .entries
                    .iter()
                    .find(|official| official.authored_id.eq_ignore_ascii_case(&guid))
                    .map(|official| official.authored_id.clone())
            });
            let is_override = matches!(entry.authority, EntryAuthority::SuppliedOverride { .. });
            if let (true, Some(official_entry_id), false) =
                (diagnostics.is_empty(), promoted_official, is_override)
            {
                // Leave original signatures and mappings intact so a superseded entry stays round-trippable without reporting a rebind.
                entry.state = ValidationState::Superseded { official_entry_id };
                superseded_entries.push(entry.id.clone());
                for signature in &entry.signatures {
                    if let Some(resolved) = self.catalog.resolved(signature) {
                        mappings.insert(signature.clone(), resolved.signature.clone());
                    }
                }
            } else if diagnostics.is_empty() {
                if !pending_rebinds.is_empty() {
                    resolved_sigs.sort();
                    resolved_sigs.dedup();
                    entry.signatures = resolved_sigs;
                    rebound_stems.extend(pending_rebinds);
                }
                entry.state = ValidationState::Active;
                let stem_form = crate::signature::nfc(&entry.stem);
                let own_guid = entry.id.to_dotnet_guid_string().ok();
                let override_id = match &entry.authority {
                    EntryAuthority::SuppliedOverride {
                        official_entry_id, ..
                    } => Some(official_entry_id.as_str()),
                    EntryAuthority::Supplied => None,
                };
                if let Some(candidates) = official_by_form.get(&stem_form) {
                    let official_entry_ids: Vec<String> = candidates
                        .iter()
                        .filter(|official_id| {
                            !own_guid
                                .as_deref()
                                .is_some_and(|guid| official_id.eq_ignore_ascii_case(guid))
                                && !override_id
                                    .is_some_and(|oid| official_id.eq_ignore_ascii_case(oid))
                        })
                        .cloned()
                        .collect();
                    if !official_entry_ids.is_empty() {
                        likely_duplicates.push(LikelyDuplicate {
                            id: entry.id.clone(),
                            form: stem_form,
                            official_entry_ids,
                        });
                    }
                }
                for signature in &entry.signatures {
                    let resolved = self.catalog.resolved(signature).expect("checked above");
                    mappings.insert(signature.clone(), resolved.signature.clone());
                    let authority = match &entry.authority {
                        EntryAuthority::Supplied => RootAuthority::Supplied,
                        EntryAuthority::SuppliedOverride {
                            official_entry_id, ..
                        } => RootAuthority::SuppliedOverride {
                            official_entry_id: official_entry_id.clone(),
                        },
                    };
                    roots.push(SuppliedRoot {
                        entry_id: entry.id.as_str().to_string(),
                        realization_id: format!("{}:{}", entry.id.as_str(), signature.as_str()),
                        lexical_spelling: entry.stem.clone(),
                        gloss: entry.gloss.clone(),
                        syn_fs: self.grammar.fs_interner.get(resolved.syn_fs).clone(),
                        mpr: resolved.mpr.clone(),
                        stratum: resolved.stratum,
                        authority,
                    });
                }
            } else {
                entry.state = ValidationState::Inactive { diagnostics };
                inactive_entries.push(entry.id.clone());
            }
        }
        let old = self.snapshot();
        let referenced: BTreeSet<_> = entries
            .iter()
            .flat_map(|entry| entry.signatures.iter().cloned())
            .collect();
        mappings.retain(|id, _| referenced.contains(id));
        let compatible_migration = !exact_match && inactive_entries.is_empty();
        if old.entries == entries
            && old.mappings == mappings
            && old.gloss_language == document.gloss_language
        {
            let report = ReconciliationReport {
                exact_match,
                compatible_migration,
                inactive_entries,
                superseded_entries,
                revision: old.revision().clone(),
                changed: false,
                rebound_stems,
                unresolved_signatures,
                likely_duplicates,
            };
            let same = Arc::clone(&old);
            return Ok((old, same, report));
        }
        let canonical_roots = roots
            .iter()
            .map(|root| (root.realization_id.clone(), root.clone()))
            .collect();
        let overlay = SuppliedRootOverlay::build(&self.grammar, roots)
            .map_err(|message| error("invalid_overlay", message))?;
        let active_content_hash = active_entries_content_hash(&entries);
        let snapshot = Arc::new(LexiconSnapshot {
            revision: Revision::new(old.revision().number() + 1),
            entries,
            mappings,
            gloss_language: document.gloss_language,
            overlay: Arc::new(overlay),
            roots: canonical_roots,
            active_content_hash,
        });
        let revision = snapshot.revision().clone();
        *self
            .state
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Arc::clone(&snapshot);
        let report = ReconciliationReport {
            exact_match,
            compatible_migration,
            inactive_entries,
            superseded_entries,
            revision,
            changed: true,
            rebound_stems,
            unresolved_signatures,
            likely_duplicates,
        };
        Ok((old, snapshot, report))
    }
}

fn official_entries_by_form(grammar: &Grammar) -> BTreeMap<String, Vec<String>> {
    let mut by_form: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for official in &grammar.entries {
        for allomorph in &official.allomorphs {
            if allomorph.is_pattern {
                continue;
            }
            let form = crate::signature::nfc(&allomorph.shape.text);
            if !form.is_empty() {
                by_form
                    .entry(form)
                    .or_default()
                    .push(official.authored_id.clone());
            }
        }
    }
    for ids in by_form.values_mut() {
        ids.sort();
        ids.dedup();
    }
    by_form
}

pub fn grammar_source_fingerprint(source: &str) -> String {
    let normalized = source.replace("\r\n", "\n").replace('\r', "\n");
    let digest = Sha256::digest(normalized.as_bytes());
    let mut out = String::from("sha256_");
    for byte in digest {
        use std::fmt::Write;
        write!(&mut out, "{byte:02x}").expect("writing to String cannot fail");
    }
    out
}

fn error(code: &str, message: impl Into<String>) -> StructuredError {
    StructuredError {
        code: code.into(),
        message: message.into(),
        details: serde_json::Value::Null,
    }
}

#[cfg(test)]
mod poison_tests;
