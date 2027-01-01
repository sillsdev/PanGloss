//! Mutable per-workspace overlay state separated from immutable [`crate::grammar_runtime::GrammarRuntime`].

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};

use pg_lexicon::{Revision, StructuredError, SuppliedLexiconRuntime};

use crate::envelope::ErrorBody;
use crate::grammar_runtime::GrammarRuntime;
use crate::session::ParseView;

/// Cached `SuppliedTop` keyed by `(lexicon_revision, universe)`; inner `None` caches fallback.
type CachedSuppliedTop = Option<(Revision, u32, Option<Arc<crate::screen::SuppliedTop>>)>;
/// Cached `OverlayRootNgrams` keyed by `(lexicon_revision, is_turkic)`; inner `None` caches no delta.
type CachedOverlayRootNgrams = Option<(
    Revision,
    bool,
    Option<Arc<crate::ops::suggest::root_ngram::OverlayRootNgrams>>,
)>;

/// Mutable overlay state scoped to one grammar slot (lexicon overlay and training counts).
#[derive(Default)]
pub(crate) struct SlotOverlay {
    lexicon: OnceLock<Result<SuppliedLexiconRuntime, StructuredError>>,
    supplied_top: Mutex<CachedSuppliedTop>,
    overlay_root_ngrams: Mutex<CachedOverlayRootNgrams>,
    #[cfg(not(target_arch = "wasm32"))]
    query_cache: Mutex<crate::screen::PreparedQuerySlot>,
    training: RwLock<Option<Arc<crate::morpheme_stats::Training>>>,
    training_report: RwLock<Option<crate::morpheme_stats::TrainingCountsReport>>,
    /// Three-layer effective text policy (`default` -> `pgpack` -> `workspace`) for this grammar slot.
    text_policy: RwLock<crate::text_policy::TextPolicyState>,
}

impl SlotOverlay {
    fn lexicon(
        &self,
        runtime: &GrammarRuntime,
    ) -> Result<&SuppliedLexiconRuntime, StructuredError> {
        self.lexicon
            .get_or_init(|| {
                SuppliedLexiconRuntime::with_policy(
                    Arc::clone(&runtime.grammar),
                    &runtime.lexicon_source,
                    runtime.config,
                )
                .map(|rt| rt.sharing_rule_cache_with(Arc::clone(runtime.grammar_morpher())))
            })
            .as_ref()
            .map_err(Clone::clone)
    }

    fn lexicon_revision(&self) -> Revision {
        if let Some(Ok(lexicon)) = self.lexicon.get() {
            return lexicon.snapshot().revision().clone();
        }
        Revision::initial()
    }

    fn lexicon_content_hash(&self) -> String {
        match self.lexicon.get() {
            Some(Ok(lexicon)) => lexicon.snapshot().active_content_hash().to_string(),
            _ => pg_lexicon::empty_active_content_hash().to_string(),
        }
    }

    fn lexicon_snapshot(&self) -> Option<Arc<pg_lexicon::LexiconSnapshot>> {
        let Some(Ok(lexicon)) = self.lexicon.get() else {
            return None;
        };
        let snapshot = lexicon.snapshot();
        snapshot.has_roots().then_some(snapshot)
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn lexicon_entries_snapshot(&self) -> Option<Arc<pg_lexicon::LexiconSnapshot>> {
        let Some(Ok(lexicon)) = self.lexicon.get() else {
            return None;
        };
        let snapshot = lexicon.snapshot();
        (snapshot.has_roots() || !snapshot.entries().is_empty()).then_some(snapshot)
    }

    fn supplied_overlay<'a>(
        &self,
        grammar: &pg_grammar::model::Grammar,
        universe: u32,
        snapshot: Option<&pg_lexicon::LexiconSnapshot>,
        load_analyzer: impl FnOnce() -> Result<
            &'a pg_cascade::CascadeLayers,
            crate::screen::CompileSuppliedErr,
        >,
        interrupt: &pg_cascade::Interrupt,
    ) -> Result<crate::screen::SuppliedOverlay, crate::screen::CompileSuppliedErr> {
        let Some(snapshot) = snapshot else {
            return Ok(crate::screen::SuppliedOverlay::None);
        };
        if snapshot.overlay().has_wildcards() {
            return Ok(crate::screen::SuppliedOverlay::Fallback);
        }
        if snapshot.active_roots().is_empty() {
            // Suppressions only: official roots remain in `Lex`, which only over-accepts.
            return Ok(crate::screen::SuppliedOverlay::None);
        }
        let rev = snapshot.revision();
        let mut cache = self
            .supplied_top
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some((cached_rev, cached_uni, entry)) = cache.as_ref() {
            if cached_rev == rev && *cached_uni == universe {
                return Ok(match entry {
                    Some(top) => crate::screen::SuppliedOverlay::Ready(Arc::clone(top)),
                    None => crate::screen::SuppliedOverlay::Fallback,
                });
            }
        }
        let compiled = crate::screen::compile_snapshot_top_with_witness(
            grammar,
            universe,
            snapshot,
            load_analyzer,
            interrupt,
        );
        match compiled {
            Ok(Some(top)) => {
                *cache = Some((rev.clone(), universe, Some(Arc::clone(&top))));
                Ok(crate::screen::SuppliedOverlay::Ready(top))
            }
            Ok(None) => {
                *cache = None;
                Ok(crate::screen::SuppliedOverlay::None)
            }
            Err(crate::screen::CompileSuppliedErr::Fallback) => {
                *cache = Some((rev.clone(), universe, None));
                Ok(crate::screen::SuppliedOverlay::Fallback)
            }
            Err(crate::screen::CompileSuppliedErr::Transient) => {
                Err(crate::screen::CompileSuppliedErr::Transient)
            }
        }
    }

    fn overlay_root_ngrams(
        &self,
        runtime: &GrammarRuntime,
        base: &crate::ops::suggest::root_ngram::RootNgramIndex,
        locale: Option<&str>,
    ) -> Option<Arc<crate::ops::suggest::root_ngram::OverlayRootNgrams>> {
        let snapshot = self.lexicon_snapshot()?;
        let turkic = pg_analyzer::rewrite::is_turkic_locale(locale);
        let rev = snapshot.revision();
        let mut cache = self
            .overlay_root_ngrams
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some((cached_rev, cached_turkic, entry)) = cache.as_ref() {
            if cached_rev == rev && *cached_turkic == turkic {
                return entry.clone();
            }
        }
        let built = crate::ops::suggest::root_ngram::OverlayRootNgrams::build(
            &runtime.grammar,
            base,
            &snapshot,
            turkic.then_some("tr"),
        )
        .map(Arc::new);
        *cache = Some((rev.clone(), turkic, built.clone()));
        built
    }

    fn parse_view(&self, runtime: &GrammarRuntime) -> ParseView {
        if let Some(Ok(lexicon)) = self.lexicon.get() {
            let snapshot = lexicon.snapshot();
            let morpher = if snapshot.has_roots() {
                lexicon.morpher(&snapshot)
            } else {
                Arc::clone(runtime.grammar_morpher())
            };
            let overridden = pg_lexicon::active_override_ids(snapshot.entries());
            return ParseView {
                revision: snapshot.revision().clone(),
                morpher,
                overridden,
                lexicon_hash: snapshot.active_content_hash().to_string(),
                gloss_language: snapshot.gloss_language().map(str::to_string),
            };
        }
        ParseView {
            revision: Revision::initial(),
            morpher: Arc::clone(runtime.grammar_morpher()),
            overridden: Vec::new(),
            lexicon_hash: pg_lexicon::empty_active_content_hash().to_string(),
            gloss_language: None,
        }
    }

    fn training(&self) -> Option<Arc<crate::morpheme_stats::Training>> {
        self.training
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    fn replace_training(&self, training: Option<crate::morpheme_stats::Training>) -> bool {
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

    fn training_report(&self) -> Option<crate::morpheme_stats::TrainingCountsReport> {
        self.training_report
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    fn set_training_report(&self, report: Option<crate::morpheme_stats::TrainingCountsReport>) {
        *self
            .training_report
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = report;
    }

    fn text_policy(&self) -> Arc<crate::text_policy::TextPolicySnapshot> {
        self.text_policy
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .snapshot()
    }

    fn set_pgpack_text_policy(
        &self,
        baseline: Option<crate::text_policy::TextPolicyDelta>,
    ) -> Result<bool, ErrorBody> {
        let mut state = self
            .text_policy
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let before = state.snapshot();
        state.set_pgpack_baseline(baseline)?;
        let after = state.snapshot();
        Ok(before.effective != after.effective)
    }

    fn set_workspace_text_policy(
        &self,
        delta: crate::text_policy::TextPolicyDelta,
    ) -> Result<
        (
            Arc<crate::text_policy::TextPolicySnapshot>,
            Arc<crate::text_policy::TextPolicySnapshot>,
        ),
        ErrorBody,
    > {
        self.text_policy
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .set_workspace_override(delta)
    }

    fn preview_workspace_text_policy(
        &self,
        delta: &crate::text_policy::TextPolicyDelta,
    ) -> Result<crate::text_policy::TextPolicySnapshot, ErrorBody> {
        self.text_policy
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .preview_workspace_override(delta)
    }

    fn clear_workspace_text_policy(
        &self,
    ) -> Result<
        (
            Arc<crate::text_policy::TextPolicySnapshot>,
            Arc<crate::text_policy::TextPolicySnapshot>,
        ),
        ErrorBody,
    > {
        self.text_policy
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clear_workspace_override()
    }
}

/// Mutable workspace state layered over one or more immutable [`GrammarRuntime`]s; per-request [`crate::ranking::SignalStore`] views borrow snapshots from here.
pub(crate) struct WorkspaceOverlay {
    slots: Vec<SlotOverlay>,
    /// Session-wide word-verdict cache keyed by `(grammar_slot, nfd_word)`.
    pub(crate) verdicts: Mutex<crate::verdict::VerdictCache>,
    /// Session-wide finished `suggest` answers cache.
    pub(crate) suggestions: Mutex<crate::suggest_cache::SuggestCache>,
    /// Session-wide finished (`complete: true`) `predict` answers cache.
    pub(crate) predictions: Mutex<crate::predict_cache::PredictCache>,
    /// Session-wide `templates` answers cache.
    pub(crate) templates: Mutex<crate::response_cache::TemplatesCache>,
    /// Session-wide finished `parse { traceDetails: true }` replies cache.
    pub(crate) trace_details: Mutex<crate::response_cache::TraceDetailsCache>,
    /// A person's accepted and ignored words, replaced by `wordLists`. Never part of a verdict cache key: read after it.
    word_lists: RwLock<crate::held_word_lists::HeldWordLists>,
    /// Session-wide live word-shape counts for open documents (`documentStats`), enforcing `maxDocs`/`maxBytes` across all grammars.
    documents: Mutex<crate::morpheme_stats::Documents>,
    /// Monotonic revision bumped whenever workspace-level overlay state (`word_lists`, `text_policy`, or `training`) changes.
    revision: AtomicU64,
    /// Number of underlying `parse_word_run` calls made through `check` and `parse_readings`, for tests.
    #[cfg(test)]
    parse_runs: std::sync::atomic::AtomicUsize,
}

impl WorkspaceOverlay {
    pub(crate) fn new(slot_count: usize) -> Self {
        let slots = (0..slot_count).map(|_| SlotOverlay::default()).collect();
        Self {
            slots,
            verdicts: Mutex::new(crate::verdict::VerdictCache::default()),
            suggestions: Mutex::new(crate::suggest_cache::SuggestCache::default()),
            predictions: Mutex::new(crate::predict_cache::PredictCache::default()),
            templates: Mutex::new(crate::response_cache::TemplatesCache::default()),
            trace_details: Mutex::new(crate::response_cache::TraceDetailsCache::default()),
            word_lists: RwLock::default(),
            documents: Mutex::new(crate::morpheme_stats::Documents::default()),
            revision: AtomicU64::new(0),
            #[cfg(test)]
            parse_runs: std::sync::atomic::AtomicUsize::new(0),
        }
    }

    #[cfg(test)]
    pub(crate) fn record_parse_run(&self) {
        self.parse_runs.fetch_add(1, Ordering::Relaxed);
    }

    #[cfg(test)]
    pub(crate) fn parse_runs(&self) -> usize {
        self.parse_runs.load(Ordering::Relaxed)
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn revision(&self) -> u64 {
        let lexicon_revs: u64 = self
            .slots
            .iter()
            .map(|slot| slot.lexicon_revision().number())
            .sum();
        self.revision
            .load(Ordering::Acquire)
            .saturating_add(lexicon_revs)
    }

    pub(crate) fn bump_revision(&self) {
        self.revision.fetch_add(1, Ordering::Release);
    }

    pub(crate) fn set_cache_profile(&self, profile: crate::ResourceProfile) {
        self.verdicts
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .set_limits(profile.verdict_cache_limits());
        self.suggestions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .set_limits(profile.suggest_cache_limits());
        self.predictions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .set_limits(profile.predict_cache_limits());
        self.templates
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .set_limits(profile.templates_cache_limits());
        self.trace_details
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .set_limits(profile.trace_details_cache_limits());
        #[cfg(not(target_arch = "wasm32"))]
        for slot in &self.slots {
            slot.query_cache
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clear();
        }
    }

    pub(crate) fn set_document_stats_limits(
        &mut self,
        limits: crate::morpheme_stats::DocumentStatsLimits,
    ) {
        self.documents = Mutex::new(crate::morpheme_stats::Documents::new(limits));
    }

    pub(crate) fn document_stats_limits(&self) -> crate::morpheme_stats::DocumentStatsLimits {
        self.documents
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .limits()
    }

    pub(crate) fn documents(&self) -> &Mutex<crate::morpheme_stats::Documents> {
        &self.documents
    }

    pub(crate) fn document_owner(&self, document_id: &str) -> Option<usize> {
        self.documents
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .owner_of(document_id)
    }

    pub(crate) fn lexicon_of<'a>(
        &'a self,
        slot_idx: usize,
        runtime: &GrammarRuntime,
    ) -> Result<&'a SuppliedLexiconRuntime, StructuredError> {
        self.slots[slot_idx].lexicon(runtime)
    }

    pub(crate) fn lexicon_revision_of(&self, slot_idx: usize) -> Revision {
        self.slots[slot_idx].lexicon_revision()
    }

    pub(crate) fn lexicon_content_hash_of(&self, slot_idx: usize) -> String {
        self.slots[slot_idx].lexicon_content_hash()
    }

    pub(crate) fn lexicon_snapshot_of(
        &self,
        slot_idx: usize,
    ) -> Option<Arc<pg_lexicon::LexiconSnapshot>> {
        self.slots[slot_idx].lexicon_snapshot()
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn lexicon_entries_snapshot_of(
        &self,
        slot_idx: usize,
    ) -> Option<Arc<pg_lexicon::LexiconSnapshot>> {
        self.slots[slot_idx].lexicon_entries_snapshot()
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn query_cache_of(
        &self,
        slot_idx: usize,
    ) -> &Mutex<crate::screen::PreparedQuerySlot> {
        &self.slots[slot_idx].query_cache
    }

    pub(crate) fn supplied_overlay_of<'a>(
        &self,
        slot_idx: usize,
        grammar: &pg_grammar::model::Grammar,
        universe: u32,
        snapshot: Option<&pg_lexicon::LexiconSnapshot>,
        load_analyzer: impl FnOnce() -> Result<
            &'a pg_cascade::CascadeLayers,
            crate::screen::CompileSuppliedErr,
        >,
        interrupt: &pg_cascade::Interrupt,
    ) -> Result<crate::screen::SuppliedOverlay, crate::screen::CompileSuppliedErr> {
        self.slots[slot_idx].supplied_overlay(grammar, universe, snapshot, load_analyzer, interrupt)
    }

    pub(crate) fn overlay_root_ngrams_of(
        &self,
        slot_idx: usize,
        runtime: &GrammarRuntime,
        base: &crate::ops::suggest::root_ngram::RootNgramIndex,
        locale: Option<&str>,
    ) -> Option<Arc<crate::ops::suggest::root_ngram::OverlayRootNgrams>> {
        self.slots[slot_idx].overlay_root_ngrams(runtime, base, locale)
    }

    pub(crate) fn parse_view_of(&self, slot_idx: usize, runtime: &GrammarRuntime) -> ParseView {
        self.slots[slot_idx].parse_view(runtime)
    }

    pub(crate) fn training_of(
        &self,
        slot_idx: usize,
    ) -> Option<Arc<crate::morpheme_stats::Training>> {
        self.slots[slot_idx].training()
    }

    pub(crate) fn replace_training_of(
        &self,
        slot_idx: usize,
        training: Option<crate::morpheme_stats::Training>,
    ) -> bool {
        let changed = self.slots[slot_idx].replace_training(training);
        if changed {
            self.bump_revision();
        }
        changed
    }

    pub(crate) fn training_report_of(
        &self,
        slot_idx: usize,
    ) -> Option<crate::morpheme_stats::TrainingCountsReport> {
        self.slots[slot_idx].training_report()
    }

    pub(crate) fn set_training_report_of(
        &self,
        slot_idx: usize,
        report: Option<crate::morpheme_stats::TrainingCountsReport>,
    ) {
        self.slots[slot_idx].set_training_report(report);
    }

    pub(crate) fn word_lists(&self) -> crate::held_word_lists::HeldWordLists {
        self.word_lists
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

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
        if before != after {
            self.bump_revision();
        }
        (before, after, held.clone())
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn text_policy(&self) -> Arc<crate::text_policy::TextPolicySnapshot> {
        self.text_policy_of(0)
    }

    pub(crate) fn text_policy_of(
        &self,
        slot_idx: usize,
    ) -> Arc<crate::text_policy::TextPolicySnapshot> {
        self.slots[slot_idx].text_policy()
    }

    pub(crate) fn text_policies(&self) -> Vec<Arc<crate::text_policy::TextPolicySnapshot>> {
        self.slots.iter().map(SlotOverlay::text_policy).collect()
    }

    pub(crate) fn text_policy_stamps(&self) -> Vec<Option<String>> {
        self.slots
            .iter()
            .map(|slot| slot.text_policy().stamp_sha256.clone())
            .collect()
    }

    pub(crate) fn set_pgpack_text_policy_of(
        &self,
        slot_idx: usize,
        baseline: Option<crate::text_policy::TextPolicyDelta>,
    ) -> Result<(), ErrorBody> {
        if self.slots[slot_idx].set_pgpack_text_policy(baseline)? {
            self.bump_revision();
        }
        Ok(())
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
        let (before, after) = self.slots[slot_idx].set_workspace_text_policy(delta)?;
        if before.effective != after.effective {
            self.bump_revision();
        }
        Ok((before, after))
    }

    pub(crate) fn preview_workspace_text_policy_of(
        &self,
        slot_idx: usize,
        delta: &crate::text_policy::TextPolicyDelta,
    ) -> Result<crate::text_policy::TextPolicySnapshot, ErrorBody> {
        self.slots[slot_idx].preview_workspace_text_policy(delta)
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
        let (before, after) = self.slots[slot_idx].clear_workspace_text_policy()?;
        if before.effective != after.effective {
            self.bump_revision();
        }
        Ok((before, after))
    }
}

#[cfg(test)]
mod tests {
    use pg_lexicon::{AddRequest, PreviewCandidate};
    use pg_parse::EngineConfig;
    use serde_json::json;

    use crate::cost_table::CostTableWire;
    use crate::Session;

    const XML: &str = r#"<HermitCrabInput><Language><Name>T</Name><PartsOfSpeech><PartOfSpeech id="n"><Name>n</Name></PartOfSpeech></PartsOfSpeech><CharacterDefinitionTable id="t"><Name>T</Name><SegmentDefinitions><SegmentDefinition id="a"><Representations><Representation>a</Representation></Representations></SegmentDefinition><SegmentDefinition id="b"><Representations><Representation>b</Representation></Representations></SegmentDefinition></SegmentDefinitions></CharacterDefinitionTable><Strata><Stratum characterDefinitionTable="t"><Name>S</Name><LexicalEntries><LexicalEntry id="official-a" partOfSpeech="n"><Gloss>official</Gloss><Allomorphs><Allomorph id="ao"><PhoneticShape>a</PhoneticShape></Allomorph></Allomorphs></LexicalEntry></LexicalEntries></Stratum></Strata></Language></HermitCrabInput>"#;

    #[test]
    fn lexicon_overlay_shares_base_rule_cache_and_cost_table_stays_warm() {
        let session = Session::open_hc_xml(XML, EngineConfig::cli()).unwrap();
        let base = std::sync::Arc::clone(session.grammar_morpher_of(0));
        let lexicon = session.lexicon().unwrap();
        let sig = lexicon.catalog().signatures()[0].id.clone();

        // Revision 0 overlay, preview, and wildcard parsers all share the base RuleCache.
        let snap0 = lexicon.snapshot();
        assert!(lexicon.morpher(&snap0).shares_rule_cache_with(&base));
        assert!(lexicon
            .wildcard_morpher(8)
            .unwrap()
            .shares_rule_cache_with(&base));
        let preview = lexicon
            .preview_morpher(&[PreviewCandidate {
                stem: "b",
                signatures: std::slice::from_ref(&sig),
            }])
            .unwrap();
        assert!(preview.shares_rule_cache_with(&base));

        // Adding a supplied root bumps the lexicon revision while still reusing the base RuleCache.
        lexicon
            .add(AddRequest {
                stem: "b".into(),
                gloss: String::new(),
                signatures: vec![sig],
                expected_revision: Some(snap0.revision().clone()),
            })
            .unwrap();
        assert!(session.parse_morpher().shares_rule_cache_with(&base));
        assert!(!session
            .parse_morpher()
            .parse_word("b")
            .structured
            .is_empty());

        // Cost table is cached on GrammarRuntime and returns the same Arc on repeat lookup.
        let wire: CostTableWire = serde_json::from_value(json!({
            "schema": "pangloss.costTable",
            "schemaVersion": 1,
            "id": "flat",
            "version": "1",
            "source": "user"
        }))
        .unwrap();
        let first = session.cost_table_of(0, &wire).unwrap();
        let second = session.cost_table_of(0, &wire).unwrap();
        assert!(std::sync::Arc::ptr_eq(&first, &second));
    }

    #[test]
    fn overlay_revision_tracks_all_mutators_and_skips_noops() {
        let session = Session::open_hc_xml(XML, EngineConfig::cli()).unwrap();
        assert_eq!(session.overlay.revision(), 0);

        // No-op word list keeps revision at 0; real change bumps it.
        let empty = crate::WordListsDocument::from_lists("en", [], []).unwrap();
        session.replace_word_lists("en", true, &empty);
        assert_eq!(session.overlay.revision(), 0);
        let accepted = crate::WordListsDocument::from_lists("en", ["ab"], []).unwrap();
        session.replace_word_lists("en", true, &accepted);
        let r_lists = session.overlay.revision();
        assert!(r_lists > 0);
        session.replace_word_lists("en", true, &accepted);
        assert_eq!(session.overlay.revision(), r_lists);

        // Effective text policy change bumps revision; repeating the same effective policy does not.
        let delta = crate::text_policy::TextPolicyDelta::from_text(
            "format = \"pangloss-text-policy/v1\"\n[normalization]\nunicode = \"none\"\n",
        )
        .unwrap();
        session
            .set_workspace_text_policy_of(0, delta.clone())
            .unwrap();
        let r_policy = session.overlay.revision();
        assert!(r_policy > r_lists);
        session.set_workspace_text_policy_of(0, delta).unwrap();
        assert_eq!(session.overlay.revision(), r_policy);
        session.clear_workspace_text_policy_of(0).unwrap();
        let r_policy_clear = session.overlay.revision();
        assert!(r_policy_clear > r_policy);
        session.clear_workspace_text_policy_of(0).unwrap();
        assert_eq!(session.overlay.revision(), r_policy_clear);

        // Lexicon mutation advances revision automatically; no-op remove keeps it stable.
        let lex = session.lexicon().unwrap();
        let sig = lex.catalog().signatures()[0].id.clone();
        let added = lex
            .add(AddRequest {
                stem: "b".into(),
                gloss: String::new(),
                signatures: vec![sig],
                expected_revision: None,
            })
            .unwrap();
        let r_lex = session.overlay.revision();
        assert!(r_lex > r_policy_clear);
        let mut without = lex.export_document();
        without.entries.retain(|entry| entry.id != added.value.id);
        lex.import_document(without).unwrap();
        let r_lex_rm = session.overlay.revision();
        assert!(r_lex_rm > r_lex);

        // Training mutation bumps revision; clearing empty training does not.
        assert!(!session.replace_training_of(0, None));
        assert_eq!(session.overlay.revision(), r_lex_rm);
        let stats =
            crate::morpheme_stats::count_texts(&session, [std::io::Cursor::new("a\n")], 1).unwrap();
        let training = crate::morpheme_stats::Training::load(&session, &stats).unwrap();
        assert!(session.replace_training_of(0, Some(training)));
        let r_train = session.overlay.revision();
        assert!(r_train > r_lex_rm);

        // Document open/replace/close bumps revision via documentStats op; closing missing doc does not.
        let cancel = crate::CancelToken::new();
        let ctx = crate::CallCtx {
            cancel: &cancel,
            marks: None,
        };
        let open_req = crate::Request::from_value(json!({
            "id": "d1",
            "op": "documentStats",
            "documentId": "doc1",
            "replace": "a b"
        }))
        .unwrap();
        assert!(matches!(
            crate::handle(&session, open_req, &ctx),
            crate::Response::Result(_)
        ));
        let r_doc = session.overlay.revision();
        assert!(r_doc > r_train);
        let close_req = crate::Request::from_value(json!({
            "id": "d2",
            "op": "documentStats",
            "documentId": "doc1",
            "close": true
        }))
        .unwrap();
        assert!(matches!(
            crate::handle(&session, close_req, &ctx),
            crate::Response::Result(_)
        ));
        let r_close = session.overlay.revision();
        assert!(r_close > r_doc);
        let close_again = crate::Request::from_value(json!({
            "id": "d3",
            "op": "documentStats",
            "documentId": "doc1",
            "close": true
        }))
        .unwrap();
        assert!(matches!(
            crate::handle(&session, close_again, &ctx),
            crate::Response::Result(_)
        ));
        assert_eq!(session.overlay.revision(), r_close);
    }
}
