//! `predict`: read-only live prefix and single-root paradigm prediction (`#1545` Slices C & D).
//!
//! Pure-Rust, `wasm32`-clean 4-stage engine:
//! 1. Attested-word warm seed (`TRNG` `word_counts` + open-doc `SurfaceWordCounts`, Turkish-aware folding, optional edit-1).
//! 2. Cached edge-affix prefix-chain index with precomputed 1–2 prefix-pair coalescence table (`twa-`, `kwe-`).
//! 3. Forward root prefix-trie walk (official `RootAllomorphIndex` + `SuppliedRootOverlay`, exact or edit-1 with reserved quota).
//! 4. `preferredFrames` / `Shape`-guided bounded `Morpher` synthesis + `costTable`-weighted edit verification + `score_predict`.

mod coalesce;
mod fuzzy;
mod prefix_index;
mod synthesize;
mod types;

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use pg_grammar::model::{LexEntryId, StratumId};
use pg_lexicon::ClassCatalog;
use pg_parse::SynthesisBudget;
use pg_rules::shape_feat::segment_with_features;
use unicode_normalization::UnicodeNormalization;
use web_time::Duration;

use crate::bounds::Bounds;
use crate::cost_table::UNIT;
use crate::envelope::{ErrorBody, ErrorCode};
use crate::morpheme_stats::LiveShape;
use crate::predict_cache::PredictKey;
use crate::ranking::{
    fold_nfc, CandidateScorer, ContextSignals, PredictFeatures, SignalStore, SurfaceWordCounts,
    WeightedLinearScorer,
};
use crate::session::Session;
use crate::suggest_weights::SuggestWeights;
use crate::verdict::Status;
use crate::StopReason;

use fuzzy::{best_prefix_edit, segment_cds_of, segment_spellings_from_cds, trie_edit_cost_units};
use prefix_index::match_prefix_chains;
pub(crate) use prefix_index::EdgePrefixIndex;
use synthesize::{
    affix_meta_for_seq, build_synth_analysis, merge_stems_with_quota, official_root_meta,
    plan_affix_sequences, reading_meta_from_analysis, supplied_root_meta, supplied_to_data,
    synthesize_sequence, MatchedStem, PlanContext,
};

pub use types::{
    describe, PredictAffixMeta, PredictAltReading, PredictAnswer, PredictBranchMorpheme,
    PredictCandidate, PredictCounts, PredictKind, PredictPrefixBranch, PredictRequest,
    PredictRootMeta, PredictRootRef, PredictSource, PredictSources, PredictStats, PreferredFrame,
    SuggestWeightsOverride, CAP_MAX_CANDIDATES, CAP_MAX_STEMS, CAP_MAX_SYNTHESIZED,
    DEFAULT_MAX_CANDIDATES, DEFAULT_MAX_STEMS, DEFAULT_MAX_SYNTHESIZED,
};

/// Model cost offset separating bare/attested/grammar candidates before Layer-1 frequency terms.
const BASE_MODEL_COST_UNITS: u64 = 10 * UNIT;
/// Base penalty added to edit-1 candidates so exact/prefix (`edits == 0`) candidates always rank first.
const EDIT_1_PENALTY_UNITS: u64 = 5 * UNIT;
/// Tie-breaker boost for unseen `preferredFrames` candidates; combined with `preferredClasses`, smaller than a count-1 open-doc bonus (`~0.022 * UNIT`).
const PREFERRED_FRAME_DISCOUNT_UNITS: u64 = UNIT / 100;
/// Tie-breaker boost for unseen `preferredClasses` candidates (`0.005 * UNIT`).
const PREFERRED_CLASS_DISCOUNT_UNITS: u64 = UNIT / 200;
/// Slight cost discount for exact prefix matches vs strict extensions.
const EXACT_MATCH_DISCOUNT_UNITS: u64 = UNIT / 2;

/// True when the active grammar/request language tag selects Turkish `İ -> i` / `I -> ı` folding.
fn is_turkish_locale(request_lang: Option<&str>, session_lang: Option<&str>) -> bool {
    for tag in [request_lang, session_lang].into_iter().flatten() {
        let lower = tag.trim().to_ascii_lowercase();
        let primary = lower.split(['-', '_']).next().unwrap_or("");
        if primary == "tr" || primary == "tur" {
            return true;
        }
    }
    false
}

/// Resolves an explicit `PredictRequest::root` selector against the grammar (all non-pattern allomorphs) or active supplied lexicon.
fn resolve_explicit_root(
    session: &Session,
    slot_idx: usize,
    catalog: Option<&ClassCatalog>,
    mapper: Option<&crate::morpheme_stats::ShapeMapper>,
    root_ref: &PredictRootRef,
    include_supplied: bool,
    preferred_map: &HashMap<&str, usize>,
) -> Result<Vec<MatchedStem>, ErrorBody> {
    let grammar = session.grammar_of(slot_idx);
    if let Some(supplied_id) = root_ref.supplied_entry.as_deref() {
        if !include_supplied {
            return Err(ErrorBody::new(
                ErrorCode::BadRequest,
                format!("supplied root {supplied_id:?} is excluded by includeSupplied: false"),
            )
            .with_field("reason", "unknown_supplied_root"));
        }
        let snapshot = session.lexicon_snapshot_of(slot_idx).ok_or_else(|| {
            ErrorBody::new(
                ErrorCode::BadRequest,
                format!("unknown supplied root {supplied_id:?}"),
            )
            .with_field("reason", "unknown_supplied_root")
        })?;
        let found = snapshot
            .active_roots()
            .values()
            .find(|r| r.entry_id == supplied_id)
            .cloned()
            .ok_or_else(|| {
                ErrorBody::new(
                    ErrorCode::BadRequest,
                    format!("unknown supplied root {supplied_id:?}"),
                )
                .with_field("reason", "unknown_supplied_root")
            })?;
        let data = supplied_to_data(&found);
        let (meta, stem_class) = supplied_root_meta(grammar, catalog, &data);
        let dense_class = stem_class
            .as_deref()
            .and_then(|sc| mapper.and_then(|m| m.class_id(sc)));
        let preferred_rank = stem_class
            .as_deref()
            .and_then(|sc| preferred_map.get(sc).copied())
            .unwrap_or(usize::MAX);
        return Ok(vec![MatchedStem::Supplied {
            data,
            stem_class,
            dense_class,
            preferred_rank,
            edits: 0,
            edit_cost_units: 0,
            meta,
        }]);
    }

    let wanted_entry = root_ref.entry_guid.as_deref();
    let wanted_msa = root_ref.msa_guid.as_deref();
    let mut entry_matched = false;
    let mut msa_matched = false;
    let mut chosen: Option<LexEntryId> = None;

    for (idx, entry) in grammar.entries.iter().enumerate() {
        let info = grammar.morphemes.get(entry.morpheme.0 as usize);
        let e_match = wanted_entry.is_none_or(|w| {
            entry.source_guid.as_deref() == Some(w)
                || info.is_some_and(|m| m.xml_key == w)
                || entry.entry_id_matches(w)
        });
        if e_match {
            entry_matched = true;
        }
        let m_match = wanted_msa
            .is_none_or(|w| info.is_some_and(|m| m.source_msa_guid.as_deref() == Some(w)));
        if m_match {
            msa_matched = true;
        }
        if e_match && m_match && !entry.allomorphs.is_empty() {
            chosen = Some(LexEntryId(idx as u32));
            break;
        }
    }

    let Some(entry_id) = chosen else {
        if wanted_entry.is_some() && !entry_matched {
            return Err(ErrorBody::new(
                ErrorCode::BadRequest,
                format!("unknown entry {:?}", wanted_entry.unwrap_or_default()),
            )
            .with_field("reason", "unknown_entry"));
        }
        if wanted_msa.is_some() && !msa_matched {
            return Err(ErrorBody::new(
                ErrorCode::BadRequest,
                format!("unknown msa {:?}", wanted_msa.unwrap_or_default()),
            )
            .with_field("reason", "unknown_msa"));
        }
        return Err(ErrorBody::new(
            ErrorCode::BadRequest,
            "entryGuid and msaGuid do not match the same lexical entry",
        )
        .with_field("reason", "unknown_msa"));
    };

    let entry = &grammar.entries[entry_id.0 as usize];
    let (meta, stem_class) = official_root_meta(grammar, catalog, entry_id);
    let dense_root = mapper.and_then(|m| m.root_id_for_morpheme(entry.morpheme.0 as usize));
    let dense_class = stem_class
        .as_deref()
        .and_then(|sc| mapper.and_then(|m| m.class_id(sc)));
    let preferred_rank = stem_class
        .as_deref()
        .and_then(|sc| preferred_map.get(sc).copied())
        .unwrap_or(usize::MAX);
    let mut out = Vec::new();
    for (allo_idx, allo) in entry.allomorphs.iter().enumerate() {
        if allo.is_pattern {
            continue;
        }
        out.push(MatchedStem::Official {
            entry: entry_id,
            allo_idx,
            stem_class: stem_class.clone(),
            dense_root,
            dense_class,
            root_freq: 0,
            preferred_rank,
            edits: 0,
            edit_cost_units: 0,
            meta: meta.clone(),
        });
    }
    if out.is_empty() {
        out.push(MatchedStem::Official {
            entry: entry_id,
            allo_idx: 0,
            stem_class,
            dense_root,
            dense_class,
            root_freq: 0,
            preferred_rank,
            edits: 0,
            edit_cost_units: 0,
            meta,
        });
    }
    Ok(out)
}

trait EntryIdMatch {
    fn entry_id_matches(&self, _wanted: &str) -> bool {
        false
    }
}

impl EntryIdMatch for pg_grammar::model::LexEntryDef {
    fn entry_id_matches(&self, wanted: &str) -> bool {
        self.allomorphs.iter().any(|a| a.xml_key == wanted)
    }
}

struct MergedCandidate {
    word: String,
    source: PredictSource,
    kind: PredictKind,
    edits: u8,
    base_cost_units: u64,
    cost_units: u64,
    verified: bool,
    enriched_from_verdict: bool,
    is_preferred: bool,
    primary_root: Option<PredictRootMeta>,
    primary_affixes: Vec<PredictAffixMeta>,
    alt_readings: Vec<PredictAltReading>,
    training_count: u32,
    doc_count: u32,
    doc_root_count: Option<u32>,
}

impl MergedCandidate {
    fn is_seen(&self) -> bool {
        self.source == PredictSource::Attested || self.training_count > 0 || self.doc_count > 0
    }

    fn rank_bucket(&self) -> u8 {
        if self.is_seen() {
            0
        } else if self.is_preferred {
            1
        } else {
            2
        }
    }

    fn push_reading(
        &mut self,
        root: Option<PredictRootMeta>,
        affixes: Vec<PredictAffixMeta>,
        prefer: bool,
    ) {
        if self.primary_root.is_none() && self.primary_affixes.is_empty() {
            self.primary_root = root;
            self.primary_affixes = affixes;
            return;
        }
        let same_as_primary = self.primary_root == root && self.primary_affixes == affixes;
        if same_as_primary {
            return;
        }
        let reading = PredictAltReading {
            root: root.clone(),
            affixes: affixes.clone(),
        };
        if self.alt_readings.contains(&reading) {
            return;
        }
        if prefer {
            let old = PredictAltReading {
                root: self.primary_root.replace(root.unwrap_or_default()),
                affixes: std::mem::replace(&mut self.primary_affixes, affixes),
            };
            if self.primary_root.as_ref() == Some(&PredictRootMeta::default()) {
                self.primary_root = None;
            }
            if !self.alt_readings.contains(&old) {
                self.alt_readings.push(old);
            }
        } else {
            self.alt_readings.push(reading);
        }
    }
}

/// Selects up to `max_candidates` entries, reserving up to `min(max_candidates / 4, 4)` tail slots for unseen `preferredFrames` candidates when `reserve_preferred` is true (`max_candidates >= 4`).
fn select_candidates(
    mut ranked: Vec<MergedCandidate>,
    max_candidates: usize,
    reserve_preferred: bool,
) -> Vec<MergedCandidate> {
    let cmp_cand = |a: &MergedCandidate, b: &MergedCandidate| {
        a.edits
            .cmp(&b.edits)
            .then_with(|| a.cost_units.cmp(&b.cost_units))
            .then_with(|| a.word.cmp(&b.word))
    };
    if !reserve_preferred {
        ranked.sort_by(cmp_cand);
        ranked.truncate(max_candidates);
        return ranked;
    }

    let mut exact_seen = Vec::new();
    let mut exact_pref = Vec::new();
    let mut exact_other = Vec::new();
    let mut edit_seen = Vec::new();
    let mut edit_pref = Vec::new();
    let mut edit_other = Vec::new();
    for c in ranked {
        if c.edits == 0 {
            if c.is_seen() {
                exact_seen.push(c);
            } else if c.is_preferred {
                exact_pref.push(c);
            } else {
                exact_other.push(c);
            }
        } else if c.is_seen() {
            edit_seen.push(c);
        } else if c.is_preferred {
            edit_pref.push(c);
        } else {
            edit_other.push(c);
        }
    }
    for pool in [
        &mut exact_seen,
        &mut exact_pref,
        &mut exact_other,
        &mut edit_seen,
        &mut edit_pref,
        &mut edit_other,
    ] {
        pool.sort_by(cmp_cand);
    }

    let total = exact_seen.len()
        + exact_pref.len()
        + exact_other.len()
        + edit_seen.len()
        + edit_pref.len()
        + edit_other.len();
    let mut out = Vec::with_capacity(max_candidates.min(total));
    let tail_cap = if max_candidates >= 4 {
        (max_candidates / 4).min(4)
    } else {
        0
    };
    let fill_tier = |out: &mut Vec<MergedCandidate>,
                     mut seen: Vec<MergedCandidate>,
                     mut pref: Vec<MergedCandidate>,
                     mut other: Vec<MergedCandidate>,
                     cap: usize| {
        let budget = cap.saturating_sub(out.len());
        if budget == 0 {
            return;
        }
        let tier_tail = if out.is_empty() {
            tail_cap.min(budget)
        } else {
            0
        };
        let reserved_pref = pref.len().min(tier_tail);
        let take_seen = seen.len().min(budget.saturating_sub(reserved_pref));
        let take_pref = pref.len().min(budget.saturating_sub(take_seen));
        out.extend(seen.drain(..take_seen));
        out.extend(pref.drain(..take_pref));
        for pool in [&mut seen, &mut pref, &mut other] {
            let rem = cap.saturating_sub(out.len());
            if rem == 0 {
                break;
            }
            let take = pool.len().min(rem);
            out.extend(pool.drain(..take));
        }
    };
    fill_tier(
        &mut out,
        exact_seen,
        exact_pref,
        exact_other,
        max_candidates,
    );
    fill_tier(&mut out, edit_seen, edit_pref, edit_other, max_candidates);
    out
}

/// Runs `predict` on `slot_idx`.
pub(crate) fn run_slot(
    session: &Session,
    slot_idx: usize,
    request: &PredictRequest,
    bounds: &Bounds,
) -> Result<PredictAnswer, ErrorBody> {
    if request.max_edits > 1 {
        return Err(ErrorBody::new(
            ErrorCode::BadRequest,
            "predict maxEdits > 1 is not supported (supports maxEdits: 0 or 1)",
        )
        .with_field("reason", "unsupported_max_edits"));
    }

    let max_candidates = request.max_candidates.unwrap_or(DEFAULT_MAX_CANDIDATES);
    let max_stems = request.max_stems.unwrap_or(DEFAULT_MAX_STEMS);
    let max_synthesized = request.max_synthesized.unwrap_or(DEFAULT_MAX_SYNTHESIZED);

    let grammar = session.grammar_of(slot_idx);
    let view = session.parse_view_of(slot_idx);
    let morpher = &view.morpher;
    let cost_table_hash = request.cost_table.as_ref().map(|w| w.content_hash());
    let cost_table = match &request.cost_table {
        Some(wire) => Some(
            session
                .cost_table_of(slot_idx, wire)
                .map_err(|m| ErrorBody::new(ErrorCode::BadRequest, m))?,
        ),
        None => None,
    };
    let cost_table_ref = cost_table.as_deref();

    let turkish = is_turkish_locale(
        request.language.as_deref(),
        session.check_language_of(slot_idx),
    );
    let prefix_nfc: Option<String> = request
        .prefix
        .as_deref()
        .filter(|p| !p.is_empty())
        .map(|p| p.nfc().collect());
    let prefix_nfd: String = prefix_nfc
        .as_deref()
        .map(|p| p.nfd().collect())
        .unwrap_or_default();
    let prefix_folded: String = fold_nfc(&prefix_nfd, turkish);

    // Load Layer-1 identity metadata and check PredictCache before materializing snapshots.
    let training = session.training_of(slot_idx);
    let training_key = training.as_deref().map_or(0, |t| t.id());
    let base_weights = SuggestWeights::default_weights();
    let weights = match &request.suggest_weights {
        Some(ov) => Arc::new(
            base_weights
                .with_frequency_override(
                    ov.units_per_nat,
                    ov.document_weight,
                    ov.attested_word_weight,
                    ov.doc_word_weight,
                )
                .map_err(|m| ErrorBody::new(ErrorCode::BadRequest, m))?,
        ),
        None => Arc::clone(base_weights),
    };
    let weights_sha = weights.id().to_string();

    let doc_state: Option<(String, u64, u64, u64)> =
        if let Some(doc_id) = request.document_id.as_deref() {
            let docs = session.documents().lock().expect("documents lock poisoned");
            let (owner, gen, wv, sv) = docs.doc_state(doc_id).ok_or_else(|| {
                ErrorBody::new(
                    ErrorCode::BadRequest,
                    format!("unknown document {doc_id:?}"),
                )
                .with_field("reason", "unknown_document")
            })?;
            if owner != slot_idx {
                return Err(ErrorBody::new(
                    ErrorCode::BadRequest,
                    format!("document {doc_id:?} belongs to a different grammar slot"),
                ));
            }
            Some((doc_id.to_string(), gen, wv, sv))
        } else {
            None
        };

    let mut cache_key = PredictKey {
        grammar_slot: slot_idx,
        slot_revision: view.revision.clone(),
        training_key,
        doc_state,
        weights_sha,
        cost_table_hash,
        turkish,
        prefix: prefix_nfc.clone(),
        root: request.root.clone(),
        max_edits: request.max_edits,
        max_candidates,
        max_stems,
        max_synthesized,
        include_supplied: request.include_supplied,
        include_metadata: request.include_metadata,
        include_prefix_branches: request.include_prefix_branches,
        preferred_frames: request.preferred_frames.clone(),
        preferred_classes: request.preferred_classes.clone(),
        max_work: bounds.requested_work(),
        word_timeout_ms: bounds.requested_time().map(|d| d.as_millis() as u64),
        max_mem_mib: bounds.mem_bytes(),
    };
    if let Some(hit) = session
        .overlay
        .predictions
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get(&cache_key)
    {
        return Ok((*hit).clone());
    }

    let prefix_index = session.grammars[slot_idx]
        .predict_prefix_index
        .get_or_init(|| EdgePrefixIndex::build(grammar, morpher));
    let catalog = prefix_index.class_catalog();
    let rule_meta = &prefix_index.rule_meta;
    let affix_lookup = &prefix_index.affix_lookup;
    let morph_to_rule = &prefix_index.morph_to_rule;

    // Load Layer-1 signals (TRNG + open-doc SurfaceWordCounts / optional LiveShape when parsed).
    let attested_wc: Option<&SurfaceWordCounts> = training.as_deref().and_then(|t| t.word_counts());

    let mut doc_wc: Option<Arc<SurfaceWordCounts>> = None;
    let mut doc_live_shape: Option<LiveShape> = None;
    let mut doc_has_parsed = false;
    if let Some(doc_id) = request.document_id.as_deref() {
        let mut docs = session.documents().lock().expect("documents lock poisoned");
        let owner = docs.owner_of(doc_id).ok_or_else(|| {
            ErrorBody::new(
                ErrorCode::BadRequest,
                format!("unknown document {doc_id:?}"),
            )
            .with_field("reason", "unknown_document")
        })?;
        if owner != slot_idx {
            return Err(ErrorBody::new(
                ErrorCode::BadRequest,
                format!("document {doc_id:?} belongs to a different grammar slot"),
            ));
        }
        let snap = docs
            .rank_snapshot(doc_id, session, true, true)
            .map_err(|e| ErrorBody::new(ErrorCode::BadRequest, e.to_string()))?;
        cache_key.doc_state = Some((
            doc_id.to_string(),
            snap.generation,
            snap.word_version,
            snap.shape_version,
        ));
        doc_wc = snap.word_counts;
        doc_live_shape = snap.live_shape;
        doc_has_parsed = snap.has_parsed;
    }

    let scorer = WeightedLinearScorer::new(weights);
    let shape = training.as_deref().map(|t| t.shape());
    let mapper = training
        .as_deref()
        .map(|t| t.mapper())
        .or_else(|| doc_live_shape.as_ref().map(LiveShape::mapper));
    let added_roots = mapper.map_or_else(Vec::new, |m| m.added_roots_of(session, slot_idx));

    let signals = SignalStore::empty()
        .with_training(training.as_deref())
        .with_live_document(doc_live_shape.as_ref())
        .with_attested_word_counts(attested_wc)
        .with_doc_word_counts(doc_wc.as_deref())
        .with_turkish_surface_folding(turkish)
        .with_added_roots(added_roots)
        .with_context(ContextSignals {
            prefix: prefix_nfc.as_deref(),
            ..ContextSignals::default()
        });

    let sources = PredictSources {
        training_shape: shape.is_some(),
        word_counts: attested_wc.is_some_and(|w| !w.is_empty()),
        document_words: doc_wc.as_deref().is_some_and(|w| !w.is_empty()),
    };

    let preferred_map: HashMap<&str, usize> = request
        .preferred_classes
        .as_deref()
        .unwrap_or(&[])
        .iter()
        .enumerate()
        .map(|(i, s)| (s.as_str(), i))
        .collect();
    let preferred_frames = request.preferred_frames.as_deref().unwrap_or(&[]);

    // Resolve explicit single-root constraint before doing trie work.
    let explicit_root = match request.root.as_ref() {
        Some(root_ref) => Some(resolve_explicit_root(
            session,
            slot_idx,
            catalog,
            mapper,
            root_ref,
            request.include_supplied,
            &preferred_map,
        )?),
        None => None,
    };
    let is_single_root = explicit_root.is_some();

    let mut merged: BTreeMap<String, MergedCandidate> = BTreeMap::new();
    let mut complete = true;
    let mut stop_reason: Option<StopReason> = None;
    let mut attested_hits = 0usize;

    let doc_root_of = |dense_root: Option<u32>| -> Option<u32> {
        if !doc_has_parsed {
            return None;
        }
        let live = doc_live_shape.as_ref()?;
        dense_root.map(|r| live.doc_root_count(r))
    };

    let kind_of = |word_nfc: &str| -> PredictKind {
        match prefix_nfc.as_deref() {
            Some(p) if fold_nfc(word_nfc, turkish) == fold_nfc(p, turkish) => PredictKind::Exact,
            None => PredictKind::Exact,
            _ => PredictKind::Prefix,
        }
    };

    // Attested-word warm seed (skipped in single-root paradigm mode).
    if explicit_root.is_none() {
        if let Some(p) = prefix_nfc.as_deref() {
            let mut seed_map: HashMap<String, (u32, u32, u8)> = HashMap::new();
            let seed_limit = max_candidates * 2;
            if request.max_edits == 0 {
                for (w, c) in signals.attested_prefix_matches(p, turkish, seed_limit) {
                    seed_map.entry(w).or_insert((0, 0, 0)).0 = c;
                }
                for (w, c) in signals.doc_prefix_matches(p, turkish, seed_limit) {
                    seed_map.entry(w).or_insert((0, 0, 0)).1 = c;
                }
            } else {
                for (w, c, e) in signals.attested_prefix_matches_edit1(p, turkish, seed_limit) {
                    let slot = seed_map.entry(w).or_insert((0, 0, e));
                    slot.0 = c;
                    slot.2 = slot.2.min(e);
                }
                for (w, c, e) in signals.doc_prefix_matches_edit1(p, turkish, seed_limit) {
                    let slot = seed_map.entry(w).or_insert((0, 0, e));
                    slot.1 = c;
                    slot.2 = slot.2.min(e);
                }
            }
            // Parse exact hits before edit-1 hits, highest frequency first.
            let mut seed_words: Vec<(String, (u32, u32, u8))> = seed_map.into_iter().collect();
            seed_words.sort_by(|a, b| {
                let total_a = u64::from(a.1 .0) + u64::from(a.1 .1);
                let total_b = u64::from(b.1 .0) + u64::from(b.1 .1);
                a.1 .2
                    .cmp(&b.1 .2)
                    .then_with(|| total_b.cmp(&total_a))
                    .then_with(|| b.1 .0.cmp(&a.1 .0))
                    .then_with(|| a.0.cmp(&b.0))
            });
            for (word, (tr_cnt, doc_cnt, _seed_edits)) in seed_words {
                if let Some(reason) = bounds.stop_now(0) {
                    complete = false;
                    stop_reason = Some(reason);
                    break;
                }
                let word_folded = fold_nfc(&word, turkish);
                let (edits, kind, edit_cost_units) = if request.max_edits == 0 {
                    (0u8, kind_of(&word), 0u64)
                } else {
                    match best_prefix_edit(&prefix_folded, &word_folded, cost_table_ref) {
                        Some(hit) => hit,
                        None => continue,
                    }
                };
                attested_hits += 1;
                let mut verified = false;
                let mut enriched_from_verdict = false;
                let mut readings: Vec<(Option<PredictRootMeta>, Vec<PredictAffixMeta>)> =
                    Vec::new();
                let mut first_dense_root = None;
                let mut structured_for_score: &[pg_parse::WordAnalysis] = &[];
                let cached_verdict;
                if request.include_metadata {
                    // Read VerdictCache only during seed collection; live parses wait until winning candidates are chosen.
                    let nfd_exact: String = word.nfd().collect();
                    let exact_hit = session.cached_verdict_of(slot_idx, &view.revision, &nfd_exact);
                    let chosen_hit = match exact_hit {
                        Some(v) if v.status == Status::Accepted => Some(v),
                        _ => {
                            let nfd_lower: String = word_folded.nfd().collect();
                            if nfd_lower != nfd_exact {
                                session.cached_verdict_of(slot_idx, &view.revision, &nfd_lower)
                            } else {
                                None
                            }
                        }
                    };
                    if let Some(v) = chosen_hit {
                        if v.status == Status::Accepted {
                            cached_verdict = v;
                            verified = true;
                            enriched_from_verdict = true;
                            structured_for_score = cached_verdict.structured.as_slice();
                            for analysis in &cached_verdict.structured {
                                if first_dense_root.is_none() {
                                    first_dense_root = analysis
                                        .morpheme_ids
                                        .iter()
                                        .filter(|&&id| id != u32::MAX)
                                        .find_map(|&id| {
                                            mapper.and_then(|m| m.root_id_for_morpheme(id as usize))
                                        });
                                }
                                readings.push(reading_meta_from_analysis(
                                    grammar,
                                    catalog,
                                    rule_meta,
                                    morph_to_rule,
                                    analysis,
                                ));
                            }
                        }
                    }
                }
                let base_cost = BASE_MODEL_COST_UNITS
                    .saturating_add(if edits > 0 {
                        EDIT_1_PENALTY_UNITS.saturating_add(edit_cost_units)
                    } else {
                        0
                    })
                    .saturating_sub(if kind == PredictKind::Exact {
                        EXACT_MATCH_DISCOUNT_UNITS
                    } else {
                        0
                    });
                let cost_units = scorer.score_predict(
                    &PredictFeatures {
                        word: &word,
                        prefix: prefix_nfc.as_deref().unwrap_or(""),
                        model_cost_units: base_cost,
                        readings: structured_for_score,
                    },
                    &signals,
                );
                let entry = MergedCandidate {
                    word,
                    source: PredictSource::Attested,
                    kind,
                    edits,
                    base_cost_units: base_cost,
                    cost_units,
                    verified,
                    enriched_from_verdict,
                    is_preferred: false,
                    primary_root: None,
                    primary_affixes: Vec::new(),
                    alt_readings: Vec::new(),
                    training_count: tr_cnt,
                    doc_count: doc_cnt,
                    doc_root_count: doc_root_of(first_dense_root),
                };
                let word_key = entry.word.clone();
                let slot = merged.entry(word_key).or_insert(entry);
                for (r_meta, a_meta) in readings {
                    slot.push_reading(r_meta, a_meta, false);
                }
            }
        }
    }

    // Cached edge-affix prefix index (empty chain `ε` always included; coalesced 2-prefix pairs match at `maxEdits: 0`).
    let chains = match_prefix_chains(
        grammar,
        &prefix_index.edge_prefixes,
        &prefix_index.coalesced_pairs,
        &prefix_nfd,
        turkish,
    );
    let prefix_branches: Option<Vec<PredictPrefixBranch>> = if request.include_prefix_branches {
        Some(
            chains
                .iter()
                .filter(|c| !c.rules.is_empty())
                .map(|c| PredictPrefixBranch {
                    morphemes: c.morphemes.clone(),
                    surface_prefix: c.surface_prefix.clone(),
                    next_zones: c.next_zones.clone(),
                })
                .collect(),
        )
    } else {
        None
    };

    // Forward root prefix-trie walk (wider scan when `costTable` weights edit-1 stems).
    let collect_limit = if request.max_edits == 1 && cost_table_ref.is_some() {
        max_stems.saturating_mul(64).max(1_024)
    } else {
        max_stems.saturating_mul(16).max(256)
    };
    let mut stem_chain_pairs: Vec<(MatchedStem, usize)> = Vec::new();
    let mut stems_matched = 0usize;

    if let Some(root_stems) = explicit_root {
        stems_matched = 1;
        for root_stem in root_stems {
            let mut matched_any = false;
            for (c_idx, chain) in chains.iter().enumerate() {
                if !chain.ready_for_stem {
                    continue;
                }
                let compatible = match &root_stem {
                    MatchedStem::Official { entry, .. } => {
                        let lex = &grammar.entries[entry.0 as usize];
                        chain.accepts_root(grammar.fs_interner.get(lex.syn_fs), &lex.mpr)
                    }
                    MatchedStem::Supplied { data, .. } => {
                        chain.accepts_root(&data.syn_fs, &data.mpr)
                    }
                };
                if compatible {
                    matched_any = true;
                    stem_chain_pairs.push((root_stem.clone(), c_idx));
                }
            }
            if !matched_any {
                stem_chain_pairs.push((root_stem, 0));
            }
        }
    } else {
        let trie_budget = pg_fst::work::WorkBudget::new(bounds.work_or(200_000))
            .with_timeout(bounds.remaining_time())
            .with_cancel(Some(bounds.cancel_flag()));
        let _trie_scope = trie_budget.enter();
        let mut seen_stems: HashMap<(bool, String), usize> = HashMap::new();
        'chains: for (c_idx, chain) in chains.iter().enumerate() {
            if !chain.ready_for_stem {
                continue;
            }
            if let Some(reason) = bounds.stop_now(trie_budget.used()) {
                complete = false;
                stop_reason = Some(reason);
                break;
            }
            let mut official_matches = Vec::new();
            let mut supplied_matches = Vec::new();
            let strata: Vec<StratumId> = match chain.stratum {
                Some(s) => vec![s],
                None => (0..grammar.strata.len())
                    .map(|i| StratumId(i as u8))
                    .collect(),
            };
            let residual_folded: String = fold_nfc(&chain.residual_nfd, turkish).nfd().collect();
            for stratum in strata {
                let table =
                    &grammar.char_tables[grammar.strata[stratum.0 as usize].table.0 as usize];
                let seg_res = segment_with_features(grammar, table, &residual_folded)
                    .or_else(|_| segment_with_features(grammar, table, &chain.residual_nfd));
                let Ok(prefix_shape) = seg_res else {
                    continue;
                };
                let query_segs = if request.max_edits == 1 {
                    segment_spellings_from_cds(
                        grammar,
                        stratum,
                        &segment_cds_of(&prefix_shape),
                        turkish,
                    )
                } else {
                    Vec::new()
                };
                // Search the small supplied overlay first so official fuzzy walks cannot exhaust `trie_budget` ahead of user roots.
                if request.include_supplied {
                    if let Some(ov) = morpher.supplied_overlay() {
                        let (sup_hits, sup_ok) = if request.max_edits == 0 {
                            let (h, ok) = ov.subtree_at_prefix(
                                grammar,
                                stratum,
                                &prefix_shape,
                                |data| chain.accepts_root(&data.syn_fs, &data.mpr),
                                collect_limit,
                            );
                            (
                                h.into_iter()
                                    .map(|d| (d, 0u8, pg_parse::root_trie::TrieEdit::None))
                                    .collect(),
                                ok,
                            )
                        } else {
                            ov.subtree_at_prefix_fuzzy(
                                grammar,
                                stratum,
                                &prefix_shape,
                                |data| chain.accepts_root(&data.syn_fs, &data.mpr),
                                collect_limit,
                            )
                        };
                        if !sup_ok {
                            if trie_budget.cancelled() {
                                complete = false;
                                stop_reason = stop_reason.or(Some(StopReason::Cancelled));
                                break 'chains;
                            } else if trie_budget.timed_out() {
                                complete = false;
                                stop_reason = stop_reason.or(Some(StopReason::Deadline));
                                break 'chains;
                            } else if trie_budget.capped() {
                                complete = false;
                                stop_reason = stop_reason.or(Some(StopReason::WorkLimit));
                                break 'chains;
                            }
                        }
                        for (data, edits, trie_edit) in sup_hits {
                            let (meta, stem_class) = supplied_root_meta(grammar, catalog, &data);
                            let dense_class = stem_class
                                .as_deref()
                                .and_then(|sc| mapper.and_then(|m| m.class_id(sc)));
                            let preferred_rank = stem_class
                                .as_deref()
                                .and_then(|sc| preferred_map.get(sc).copied())
                                .unwrap_or(usize::MAX);
                            let edit_cost_units = trie_edit_cost_units(
                                grammar,
                                stratum,
                                &query_segs,
                                trie_edit,
                                turkish,
                                cost_table_ref,
                            );
                            supplied_matches.push(MatchedStem::Supplied {
                                data,
                                stem_class,
                                dense_class,
                                preferred_rank,
                                edits,
                                edit_cost_units,
                                meta,
                            });
                        }
                    }
                }
                let official_filter =
                    |allo_id: pg_grammar::model::AllomorphId, entry_id: LexEntryId| -> bool {
                        let entry = &grammar.entries[entry_id.0 as usize];
                        if request.include_supplied {
                            if let Some(ov) = morpher.supplied_overlay() {
                                if entry
                                    .source_guid
                                    .as_deref()
                                    .is_some_and(|g| ov.suppresses(g))
                                {
                                    return false;
                                }
                            }
                        }
                        let syn = grammar.fs_interner.get(entry.syn_fs);
                        let _ = allo_id;
                        chain.accepts_root(syn, &entry.mpr)
                    };
                let (hits, ok) = if request.max_edits == 0 {
                    let (h, ok) = morpher.root_index().subtree_at_prefix(
                        grammar,
                        stratum,
                        &prefix_shape,
                        official_filter,
                        collect_limit,
                    );
                    (
                        h.into_iter()
                            .map(|(a, e)| (a, e, 0u8, pg_parse::root_trie::TrieEdit::None))
                            .collect(),
                        ok,
                    )
                } else {
                    morpher.root_index().subtree_at_prefix_fuzzy(
                        grammar,
                        stratum,
                        &prefix_shape,
                        official_filter,
                        collect_limit,
                    )
                };
                // Only abort flags (`cancelled`/`timed_out`/`capped`) clear `complete`; normal `collect_limit` caps keep `complete: true`.
                if !ok {
                    if trie_budget.cancelled() {
                        complete = false;
                        stop_reason = stop_reason.or(Some(StopReason::Cancelled));
                    } else if trie_budget.timed_out() {
                        complete = false;
                        stop_reason = stop_reason.or(Some(StopReason::Deadline));
                    } else if trie_budget.capped() {
                        complete = false;
                        stop_reason = stop_reason.or(Some(StopReason::WorkLimit));
                    }
                }
                for (allo_id, entry_id, edits, trie_edit) in hits {
                    let entry = &grammar.entries[entry_id.0 as usize];
                    let allo_idx = entry
                        .allomorphs
                        .iter()
                        .position(|a| a.id == allo_id)
                        .unwrap_or(0);
                    let (meta, stem_class) = official_root_meta(grammar, catalog, entry_id);
                    let dense_root =
                        mapper.and_then(|m| m.root_id_for_morpheme(entry.morpheme.0 as usize));
                    let dense_class = stem_class
                        .as_deref()
                        .and_then(|sc| mapper.and_then(|m| m.class_id(sc)));
                    let root_freq = match (shape, dense_root) {
                        (Some(s), Some(r)) => s.root_total(r),
                        _ => 0,
                    };
                    let preferred_rank = stem_class
                        .as_deref()
                        .and_then(|sc| preferred_map.get(sc).copied())
                        .unwrap_or(usize::MAX);
                    let edit_cost_units = trie_edit_cost_units(
                        grammar,
                        stratum,
                        &query_segs,
                        trie_edit,
                        turkish,
                        cost_table_ref,
                    );
                    official_matches.push(MatchedStem::Official {
                        entry: entry_id,
                        allo_idx,
                        stem_class,
                        dense_root,
                        dense_class,
                        root_freq,
                        preferred_rank,
                        edits,
                        edit_cost_units,
                        meta,
                    });
                }
            }
            let selected = merge_stems_with_quota(official_matches, supplied_matches, max_stems);
            for stem in selected {
                let key = match &stem {
                    MatchedStem::Official { meta, .. } => {
                        (false, meta.entry_guid.clone().unwrap_or_default())
                    }
                    MatchedStem::Supplied { data, .. } => (true, data.entry_id.clone()),
                };
                if seen_stems.insert(key, c_idx).is_none() {
                    stems_matched += 1;
                }
                stem_chain_pairs.push((stem, c_idx));
                if stem_chain_pairs.len() >= max_stems * 2 {
                    break 'chains;
                }
            }
        }
    }

    // `preferredFrames` / `Shape`-guided bounded synthesis + `score_predict`.
    let budget_work = bounds.work_or(200_000);
    let budget_timeout = bounds
        .remaining_time()
        .unwrap_or_else(|| Duration::from_millis(2_000));
    let budget = SynthesisBudget::new(
        budget_work,
        max_synthesized.saturating_mul(4).max(64),
        budget_timeout,
    )
    .with_cancel(Some(bounds.cancel_flag()));

    let per_stem_seq_limit = if stem_chain_pairs.len() == 1 {
        max_synthesized
    } else {
        (max_synthesized / stem_chain_pairs.len().max(1)).clamp(2, 16)
    };
    let mut synthesized = 0usize;

    let plan_ctx = PlanContext {
        grammar,
        preferred_frames,
        affix_lookup,
        rule_meta,
        shape,
        mapper,
        live_shape: doc_live_shape.as_ref(),
    };
    'synth: for (stem, c_idx) in &stem_chain_pairs {
        let chain = &chains[*c_idx];
        let seqs = plan_affix_sequences(&plan_ctx, stem, chain, per_stem_seq_limit);
        for (seq_idx, seq) in seqs.iter().enumerate() {
            if synthesized >= max_synthesized {
                break 'synth;
            }
            if let Some(reason) = bounds.stop_now(budget.work_steps()) {
                complete = false;
                stop_reason = Some(reason);
                break 'synth;
            }
            synthesized += 1;
            let surfaces = synthesize_sequence(grammar, morpher, stem, seq, rule_meta, &budget);
            let synth_analysis = build_synth_analysis(grammar, stem, seq, rule_meta);
            let synth_readings = std::slice::from_ref(&synth_analysis);
            let is_preferred = !preferred_frames.is_empty()
                && preferred_frames.iter().any(|frame| {
                    frame
                        .stem_class
                        .as_deref()
                        .is_none_or(|sc| stem.stem_class() == Some(sc))
                        && frame.affix_ids.len() == seq.len()
                        && frame.affix_ids.iter().zip(seq).all(|(id, r)| {
                            rule_meta
                                .get(&r.0)
                                .is_some_and(|m| m.id == *id || m.rule_id == *id)
                        })
                });
            let affixes = if request.include_metadata {
                affix_meta_for_seq(seq, rule_meta)
            } else {
                Vec::new()
            };
            let root_meta = request.include_metadata.then(|| stem.meta().clone());
            let source = if stem.is_supplied() {
                PredictSource::Supplied
            } else {
                PredictSource::Grammar
            };
            let root_doc_count = doc_root_of(stem.dense_root());
            for word in surfaces {
                let (edits, kind, edit_cost_units) = if prefix_folded.is_empty() {
                    (0u8, kind_of(&word), 0u64)
                } else {
                    let word_folded = fold_nfc(&word, turkish);
                    if request.max_edits == 0 {
                        if !word_folded.starts_with(&prefix_folded) {
                            continue;
                        }
                        (0u8, kind_of(&word), 0u64)
                    } else {
                        match best_prefix_edit(&prefix_folded, &word_folded, cost_table_ref) {
                            Some(hit) => hit,
                            None => continue,
                        }
                    }
                };
                let (tr_cnt, doc_cnt) = if request.include_metadata
                    || !preferred_frames.is_empty()
                    || !preferred_map.is_empty()
                {
                    (
                        signals.attested_word_count_folded(&word, turkish),
                        signals.doc_word_count_folded(&word, turkish),
                    )
                } else {
                    (0, 0)
                };
                let mut model_cost = BASE_MODEL_COST_UNITS
                    .saturating_add((seq_idx as u64) * (UNIT / 10))
                    .saturating_add(if edits > 0 {
                        EDIT_1_PENALTY_UNITS.saturating_add(edit_cost_units)
                    } else {
                        0
                    });
                if tr_cnt == 0 && doc_cnt == 0 {
                    if is_preferred {
                        model_cost = model_cost.saturating_sub(PREFERRED_FRAME_DISCOUNT_UNITS);
                    }
                    if stem.preferred_rank() != usize::MAX {
                        model_cost = model_cost.saturating_sub(PREFERRED_CLASS_DISCOUNT_UNITS);
                    }
                }
                if kind == PredictKind::Exact {
                    model_cost = model_cost.saturating_sub(EXACT_MATCH_DISCOUNT_UNITS);
                }
                let cost_units = scorer.score_predict(
                    &PredictFeatures {
                        word: &word,
                        prefix: prefix_nfc.as_deref().unwrap_or(""),
                        model_cost_units: model_cost,
                        readings: synth_readings,
                    },
                    &signals,
                );
                match merged.get_mut(&word) {
                    Some(existing) => {
                        let keep_attested = existing.source == PredictSource::Attested;
                        let better = (edits, cost_units) < (existing.edits, existing.cost_units);
                        let prefer_new = !keep_attested && (is_preferred || better);
                        if better {
                            existing.edits = edits;
                            existing.kind = kind;
                            existing.base_cost_units = model_cost;
                            existing.cost_units = cost_units;
                            if !keep_attested {
                                existing.source = source;
                            }
                        }
                        existing.verified = true;
                        existing.is_preferred |= is_preferred;
                        existing.training_count = existing.training_count.max(tr_cnt);
                        existing.doc_count = existing.doc_count.max(doc_cnt);
                        if existing.doc_root_count.is_none() {
                            existing.doc_root_count = root_doc_count;
                        }
                        if request.include_metadata {
                            existing.push_reading(root_meta.clone(), affixes.clone(), prefer_new);
                        }
                    }
                    None => {
                        let mut cand = MergedCandidate {
                            word: word.clone(),
                            source,
                            kind,
                            edits,
                            base_cost_units: model_cost,
                            cost_units,
                            verified: true,
                            enriched_from_verdict: false,
                            is_preferred,
                            primary_root: None,
                            primary_affixes: Vec::new(),
                            alt_readings: Vec::new(),
                            training_count: tr_cnt,
                            doc_count: doc_cnt,
                            doc_root_count: root_doc_count,
                        };
                        if request.include_metadata {
                            cand.push_reading(root_meta.clone(), affixes.clone(), false);
                        }
                        merged.insert(word, cand);
                    }
                }
            }
            if budget.cancelled() {
                complete = false;
                stop_reason = Some(StopReason::Cancelled);
                break 'synth;
            }
            if budget.timed_out() {
                complete = false;
                stop_reason = Some(StopReason::Deadline);
                break 'synth;
            }
            if budget.work_capped() {
                complete = false;
                stop_reason = stop_reason.or(Some(StopReason::WorkLimit));
                break 'synth;
            }
        }
    }

    let reserve_preferred = !is_single_root && !preferred_frames.is_empty();
    let mut ranked = select_candidates(
        merged.into_values().collect(),
        max_candidates,
        reserve_preferred,
    );

    // Enrich winning attested candidates without full verdict readings, then rescore so cold/warm runs agree.
    if request.include_metadata {
        let mut rescored = false;
        for c in &mut ranked {
            if c.source != PredictSource::Attested || c.enriched_from_verdict {
                continue;
            }
            if let Some(reason) = bounds.stop_now(0) {
                complete = false;
                stop_reason = stop_reason.or(Some(reason));
                break;
            }
            let nfd_exact: String = c.word.nfd().collect();
            let exact_verdict = session.check_word_in_view_of(slot_idx, &nfd_exact, bounds, &view);
            let chosen_holder = if exact_verdict.status == Status::Accepted
                || exact_verdict.cancelled
                || exact_verdict.timed_out
                || exact_verdict.capped
                || exact_verdict.word_mem_capped
                || exact_verdict.capture_capped
            {
                exact_verdict
            } else {
                let nfd_lower: String = fold_nfc(&c.word, turkish).nfd().collect();
                if nfd_lower != nfd_exact {
                    session.check_word_in_view_of(slot_idx, &nfd_lower, bounds, &view)
                } else {
                    exact_verdict
                }
            };
            if chosen_holder.status == Status::Accepted {
                c.verified = true;
                c.enriched_from_verdict = true;
                for analysis in &chosen_holder.structured {
                    if c.doc_root_count.is_none() {
                        let dense_root = analysis
                            .morpheme_ids
                            .iter()
                            .filter(|&&id| id != u32::MAX)
                            .find_map(|&id| {
                                mapper.and_then(|m| m.root_id_for_morpheme(id as usize))
                            });
                        c.doc_root_count = doc_root_of(dense_root);
                    }
                    let (r_meta, a_meta) = reading_meta_from_analysis(
                        grammar,
                        catalog,
                        rule_meta,
                        morph_to_rule,
                        analysis,
                    );
                    c.push_reading(r_meta, a_meta, false);
                }
                let updated_cost = scorer.score_predict(
                    &PredictFeatures {
                        word: &c.word,
                        prefix: prefix_nfc.as_deref().unwrap_or(""),
                        model_cost_units: c.base_cost_units,
                        readings: chosen_holder.structured.as_slice(),
                    },
                    &signals,
                );
                if updated_cost != c.cost_units {
                    c.cost_units = updated_cost;
                    rescored = true;
                }
            } else if chosen_holder.cancelled
                || chosen_holder.timed_out
                || chosen_holder.capped
                || chosen_holder.word_mem_capped
                || chosen_holder.capture_capped
            {
                complete = false;
                if chosen_holder.cancelled {
                    stop_reason = stop_reason.or(Some(StopReason::Cancelled));
                } else if chosen_holder.timed_out {
                    stop_reason = stop_reason.or(Some(StopReason::Deadline));
                } else if chosen_holder.word_mem_capped || chosen_holder.capture_capped {
                    stop_reason = stop_reason.or(Some(StopReason::MemoryLimit));
                } else if chosen_holder.capped {
                    stop_reason = stop_reason.or(Some(StopReason::WorkLimit));
                }
            } else {
                c.enriched_from_verdict = true;
            }
        }
        if rescored {
            ranked.sort_by(|a, b| {
                if reserve_preferred {
                    a.edits
                        .cmp(&b.edits)
                        .then_with(|| a.rank_bucket().cmp(&b.rank_bucket()))
                        .then_with(|| a.cost_units.cmp(&b.cost_units))
                        .then_with(|| a.word.cmp(&b.word))
                } else {
                    a.edits
                        .cmp(&b.edits)
                        .then_with(|| a.cost_units.cmp(&b.cost_units))
                        .then_with(|| a.word.cmp(&b.word))
                }
            });
        }
    }

    let candidates = ranked
        .into_iter()
        .map(|c| PredictCandidate {
            word: c.word,
            source: c.source,
            kind: c.kind,
            edits: c.edits,
            cost_units: c.cost_units,
            verified: c.verified,
            root: request.include_metadata.then_some(c.primary_root).flatten(),
            affixes: request.include_metadata.then_some(c.primary_affixes),
            alternative_readings: (request.include_metadata && !c.alt_readings.is_empty())
                .then_some(c.alt_readings),
            counts: request.include_metadata.then_some(PredictCounts {
                training: c.training_count,
                document: c.doc_count,
                doc_root_count: c.doc_root_count,
            }),
        })
        .collect();

    let answer = PredictAnswer {
        prefix: prefix_nfc,
        complete,
        stop_reason,
        sources,
        prefix_branches,
        candidates,
        stats: PredictStats {
            stems_matched,
            synthesized,
            attested_hits,
        },
    };
    if answer.complete && answer.stop_reason.is_none() {
        session
            .overlay
            .predictions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(cache_key, Arc::new(answer.clone()));
    }
    Ok(answer)
}
