//! Optional Enhancer Morph-LM (`MLM1`) loader and `CandidateScorer` wrapper (ADR 0038).

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use pg_featstruct::FeatureValue;
use pg_grammar::model::{Grammar, MorphRuleDef, SynFeatureKind, TemplateSlotZone};
use pg_morphlm::{Backend, FormatError, ModelConfig, MorphLm, ReadingInput, Workspace};
use pg_parse::WordAnalysis;
use serde::Deserialize;

use super::morphlm_load::encode_hex_32;
use super::scorer::{
    CachedSuggestFeatures, CandidateScorer, PredictFeatures, StemScorer, SuggestFeatures,
    SuggestScore, SuggestSearchPolicy,
};
use super::{MorphLmToken, SignalStore, WeightedLinearScorer};
use crate::cost_table::UNIT;
use crate::ops::suggest::ScoringBasis;
use crate::ops::suggest::{SuggestWeightsUsed, Suggestion};

impl crate::Session {
    /// Stores a hash-verified `MorphLmRuntime` loaded from `.pgpack` `MLM1` on slot `slot_idx`.
    pub(crate) fn set_morphlm_of(&self, slot_idx: usize, runtime: Arc<MorphLmRuntime>) {
        let _ = self.grammars[slot_idx].morphlm.set(runtime);
    }

    /// Returns the hash-verified `MorphLmRuntime` loaded on slot `slot_idx`, if any.
    pub fn morphlm_of(&self, slot_idx: usize) -> Option<&Arc<MorphLmRuntime>> {
        self.grammars[slot_idx].morphlm.get()
    }
}

/// Maximum pooled `Workspace` count retained per `MorphLmRuntime`.
const MAX_POOLED_WORKSPACES: usize = 2;
/// Maximum total retained bytes across pooled `Workspace` buffers per `MorphLmRuntime` (16 MiB).
const MAX_POOLED_WORKSPACE_BYTES: usize = 16 * 1024 * 1024;

// Special ids of the training vocabulary.
const ID_UNK: usize = 1;
const ID_UNPARSED: usize = 3;
// Affixes kept per reading, and the first suffix ordinal (prefixes count 1..=8 outward from the root).
const MAX_AFFIXES: usize = 8;
const FIRST_SUFFIX_ORD: usize = 9;
// Slot ids 0 and 1 are padding and unslotted; template slots follow.
const UNSLOTTED: usize = 1;
const FIRST_SLOT: usize = 2;
/// Cap on individual candidate LM NLLs (nats) so `max_frequency_swing()` is finite and exact.
pub(super) const MAX_LM_NATS: f64 = 20.0;
/// Fallback OOV root NLL (nats) when `root_logits` is empty or degenerate.
const MAX_OOV_ROOT_NLL: f64 = 12.0;

/// Candidate reading for scoring: in-vocab `pos_id` and `Some(root_id)` or `None` (OOV/added root).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct CandidateReading {
    pos_id: usize,
    root_id: Option<usize>,
}

/// What the grammar says about one morpheme id.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Morpheme {
    Root { pos: Option<u32> },
    Affix { slot: usize },
}

type Affix = (usize, usize, usize);

/// One encoded context reading: root id, POS id, root POS id and affixes.
struct ContextReading {
    root_id: usize,
    pos_id: usize,
    root_pos_id: usize,
    affixes: Vec<Affix>,
}

/// Exact `MLV1` UTF-8 JSON vocabulary index matching `PanGloss-transformer`'s `vocab.py`.
#[derive(Debug, Clone, Deserialize)]
pub struct MorphLmVocab {
    pub version: u32,
    #[serde(default)]
    pub root_to_id: HashMap<String, usize>,
    #[serde(default)]
    pub pos_to_id: HashMap<String, usize>,
    #[serde(default)]
    pub morph_to_id: HashMap<String, usize>,
    #[serde(default)]
    pub slot_to_id: HashMap<String, usize>,
}

impl MorphLmVocab {
    /// Parses and validates an `MLV1` JSON payload (`version == 1`).
    pub fn from_json_bytes(bytes: &[u8]) -> Result<Self, String> {
        let vocab: Self =
            serde_json::from_slice(bytes).map_err(|e| format!("invalid MLV1 JSON: {e}"))?;
        if vocab.version != 1 {
            return Err(format!(
                "unsupported MLV1 version {}: expected 1",
                vocab.version
            ));
        }
        Ok(vocab)
    }
}

// Dense O(1) lookup tables indexed by PanGloss internal ids, built once at load time.
struct MorphVocabTables {
    root_by_morpheme: Vec<usize>,
    morph_by_morpheme: Vec<usize>,
    pos_by_id: Vec<usize>,
    root_pos_by_morpheme: Vec<Option<usize>>,
    slot_by_morpheme: Vec<Option<usize>>,
    is_root: Vec<bool>,
    is_clitic: Vec<bool>,
    unslotted_prefix_slot: usize,
    unslotted_suffix_slot: usize,
    unslotted_clitic_slot: usize,
}

impl MorphVocabTables {
    fn build(grammar: &Grammar, vocab: &MorphLmVocab, cfg: &ModelConfig) -> Self {
        let clamp = |id: usize, limit: usize| if id < limit { id } else { ID_UNK };
        let morph_count = grammar.morphemes.len();
        let mut root_by_morpheme = vec![clamp(ID_UNK, cfg.n_roots); morph_count];
        let mut morph_by_morpheme = vec![clamp(ID_UNK, cfg.n_morph); morph_count];
        for (idx, info) in grammar.morphemes.iter().enumerate() {
            let entry = info
                .owner
                .as_ref()
                .map_or("-", |owner| owner.entry_guid.as_str());
            let msa = info.source_msa_guid.as_deref().unwrap_or("-");
            let key = format!("{entry}:{msa}");
            if let Some(&id) = vocab.root_to_id.get(&key) {
                root_by_morpheme[idx] = clamp(id, cfg.n_roots);
            }
            if let Some(&id) = vocab.morph_to_id.get(&key) {
                morph_by_morpheme[idx] = clamp(id, cfg.n_morph);
            }
        }

        let pos_by_id = match grammar
            .syn_features
            .features
            .get(grammar.syn_features.pos.0 as usize)
            .map(|f| &f.kind)
        {
            Some(SynFeatureKind::Symbolic { symbols, .. }) => symbols
                .iter()
                .map(|(_, label)| {
                    vocab
                        .pos_to_id
                        .get(label.as_str())
                        .copied()
                        .map_or_else(|| clamp(ID_UNK, cfg.n_pos), |id| clamp(id, cfg.n_pos))
                })
                .collect(),
            _ => Vec::new(),
        };

        let mut slot_by_morpheme: Vec<Option<usize>> = vec![None; morph_count];
        for slot in grammar.templates.iter().flat_map(|t| &t.slots) {
            let side = match slot.zone {
                TemplateSlotZone::Prefix => "pre",
                TemplateSlotZone::Suffix => "suf",
                TemplateSlotZone::LegacyUnspecified => "other",
            };
            // MLV1 keys slots by `<source_guid>|<side>`; fall back to `<name>|<side>` only when absent or unmatched.
            let mapped = slot
                .source_guid
                .as_deref()
                .filter(|guid| !guid.trim().is_empty())
                .and_then(|guid| vocab.slot_to_id.get(&format!("{guid}|{side}")))
                .or_else(|| {
                    slot.name
                        .as_deref()
                        .filter(|name| !name.trim().is_empty())
                        .and_then(|name| vocab.slot_to_id.get(&format!("{name}|{side}")))
                })
                .copied()
                .map_or_else(|| clamp(ID_UNK, cfg.n_slot), |id| clamp(id, cfg.n_slot));
            for rule in &slot.rules {
                let id = grammar
                    .mrules
                    .get(rule.0 as usize)
                    .and_then(|r| r.morpheme());
                if let Some(slot_entry) = id.and_then(|id| slot_by_morpheme.get_mut(id.0 as usize))
                {
                    if slot_entry.is_none() {
                        *slot_entry = Some(mapped);
                    }
                }
            }
        }

        let mut is_clitic = vec![false; morph_count];
        for rule in &grammar.mrules {
            if let MorphRuleDef::AffixProcess(def) = rule {
                if grammar.affix_rule_is_clitic(def) {
                    if let Some(flag) = is_clitic.get_mut(def.morpheme.0 as usize) {
                        *flag = true;
                    }
                }
            }
        }

        let mut is_root = vec![false; morph_count];
        let mut root_pos_by_morpheme = vec![None; morph_count];
        for entry in &grammar.entries {
            let idx = entry.morpheme.0 as usize;
            if let Some(flag) = is_root.get_mut(idx) {
                *flag = true;
            }
            let pos = match grammar
                .fs_interner
                .get(entry.syn_fs)
                .get(grammar.syn_features.pos)
            {
                Some(FeatureValue::Symbolic(bits)) => bits.first(),
                _ => None,
            };
            if let (Some(pos_ord), Some(slot)) = (pos, root_pos_by_morpheme.get_mut(idx)) {
                let mapped = pos_by_id
                    .get(pos_ord as usize)
                    .copied()
                    .unwrap_or_else(|| clamp(ID_UNK, cfg.n_pos));
                *slot = Some(clamp(mapped, cfg.n_root_pos));
            }
        }

        let lookup_slot = |key: &str| {
            vocab
                .slot_to_id
                .get(key)
                .copied()
                .map_or_else(|| clamp(ID_UNK, cfg.n_slot), |id| clamp(id, cfg.n_slot))
        };
        Self {
            root_by_morpheme,
            morph_by_morpheme,
            pos_by_id,
            root_pos_by_morpheme,
            slot_by_morpheme,
            is_root,
            is_clitic,
            unslotted_prefix_slot: lookup_slot("<unslotted:prefix>"),
            unslotted_suffix_slot: lookup_slot("<unslotted:suffix>"),
            unslotted_clitic_slot: lookup_slot("<unslotted:clitic>"),
        }
    }
}

/// Verified runtime handle for a loaded `PGMLM1` Enhancer Transformer and its reusable workspace pool.
pub struct MorphLmRuntime {
    model: Arc<MorphLm>,
    workspaces: Mutex<Vec<Workspace>>,
    // Indexed by morpheme id; empty until `with_lexicon`.
    morphemes: Vec<Morpheme>,
    // Dense O(1) MLV1 tables when an MLV1 section was attached; `None` falls back to raw ids.
    vocab: Option<MorphVocabTables>,
}

impl std::fmt::Debug for MorphLmRuntime {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MorphLmRuntime")
            .field("grammar_hash", &encode_hex_32(self.model.grammar_hash()))
            .field("vocab_hash", &encode_hex_32(self.model.vocab_hash()))
            .field("d_model", &self.model.config.d_model)
            .field("n_layers", &self.model.config.n_layers)
            .finish()
    }
}

/// Allocates a `Workspace` only when `cfg.try_workspace_bytes()` fits in `MAX_POOLED_WORKSPACE_BYTES`.
fn allocate_checked_workspace(cfg: &ModelConfig) -> Result<Workspace, FormatError> {
    let ws_bytes = cfg.try_workspace_bytes()?;
    if ws_bytes > MAX_POOLED_WORKSPACE_BYTES {
        return Err(FormatError::InvalidConfig(format!(
            "workspace size {ws_bytes} bytes exceeds limit of {MAX_POOLED_WORKSPACE_BYTES} byte(s)"
        )));
    }
    Workspace::try_new(cfg)
}

impl MorphLmRuntime {
    /// Parses and verifies `bytes` against expected hashes and validates bounded `Workspace` allocation.
    pub fn from_bytes_verified(
        bytes: &[u8],
        expected_grammar_hash: &[u8; 32],
        expected_vocab_hash: &[u8; 32],
    ) -> Result<Self, FormatError> {
        let model =
            MorphLm::from_bytes_verified(bytes, expected_grammar_hash, expected_vocab_hash)?;
        let ws = allocate_checked_workspace(&model.config)?;
        Ok(Self {
            model: Arc::new(model),
            workspaces: Mutex::new(vec![ws]),
            morphemes: Vec::new(),
            vocab: None,
        })
    }

    /// Wraps an already-verified `MorphLm` model after checking bounded `Workspace` size.
    pub fn from_model(model: Arc<MorphLm>) -> Result<Self, FormatError> {
        let ws = allocate_checked_workspace(&model.config)?;
        Ok(Self {
            model,
            workspaces: Mutex::new(vec![ws]),
            morphemes: Vec::new(),
            vocab: None,
        })
    }

    /// Attaches exact `MLV1` dense lookup tables indexed by PanGloss internal ids.
    pub fn with_vocab(mut self, grammar: &Grammar, vocab: &MorphLmVocab) -> Self {
        self.vocab = Some(MorphVocabTables::build(grammar, vocab, &self.model.config));
        self
    }

    /// Records each root's lexical POS and each affix's template slot.
    pub fn with_lexicon(mut self, grammar: &Grammar) -> Self {
        let mut morphemes = vec![Morpheme::Affix { slot: UNSLOTTED }; grammar.morphemes.len()];
        let slots = grammar.templates.iter().flat_map(|t| &t.slots);
        for (index, slot) in slots.enumerate() {
            for rule in &slot.rules {
                let id = grammar
                    .mrules
                    .get(rule.0 as usize)
                    .and_then(|r| r.morpheme());
                if let Some(m) = id.and_then(|id| morphemes.get_mut(id.0 as usize)) {
                    if *m == (Morpheme::Affix { slot: UNSLOTTED }) {
                        *m = Morpheme::Affix {
                            slot: FIRST_SLOT + index,
                        };
                    }
                }
            }
        }
        for entry in &grammar.entries {
            let pos = match grammar
                .fs_interner
                .get(entry.syn_fs)
                .get(grammar.syn_features.pos)
            {
                Some(FeatureValue::Symbolic(bits)) => bits.first(),
                _ => None,
            };
            if let Some(m) = morphemes.get_mut(entry.morpheme.0 as usize) {
                *m = Morpheme::Root { pos };
            }
        }
        self.morphemes = morphemes;
        self
    }

    /// The `root_pos_id` model input: the root's lexical POS, else the reading's `pos_id`.
    pub(crate) fn root_pos_id(&self, root_morpheme_or_id: usize, pos_id: usize) -> usize {
        if let Some(tables) = &self.vocab {
            let id = tables
                .root_pos_by_morpheme
                .get(root_morpheme_or_id)
                .copied()
                .flatten()
                .unwrap_or(pos_id);
            return if id < self.model.config.n_root_pos {
                id
            } else {
                0
            };
        }
        let id = match self.morphemes.get(root_morpheme_or_id) {
            Some(&Morpheme::Root { pos: Some(pos) }) => pos as usize,
            _ => pos_id,
        };
        if id < self.model.config.n_root_pos {
            id
        } else {
            0
        }
    }

    /// Returns the loaded `MorphLm` model.
    pub fn model(&self) -> &MorphLm {
        &self.model
    }

    /// Scores one candidate's readings via `-ln P(pos) - ln P(root | pos)` (`None` if empty, OOB POS, or non-finite).
    pub fn score_readings_nll(&self, readings: &[WordAnalysis]) -> Option<f64> {
        let cands = self.candidate_readings(readings);
        if cands.is_empty() {
            return None;
        }
        let valid_ctx = self.valid_readings(readings);
        let q = 1.0f32 / (valid_ctx.len().max(1) as f32);
        let inputs: Vec<ReadingInput<'_>> = valid_ctx
            .iter()
            .map(|&(_, pos_id, root_id, root_pos_id)| ReadingInput {
                root_id,
                pos_id,
                root_pos_id,
                affixes: &[],
                weight: q,
            })
            .collect();
        // Mask when no in-vocab root exists (e.g., Added stem) so the backbone uses the mask embedding.
        self.nll_after_pass(&[&inputs], &[inputs.is_empty()], 0, &cands)
    }

    /// Scores one candidate's readings as a masked cloze at `target_idx` of the sentence (`None` also if `target_idx` is outside it).
    pub fn score_readings_nll_ctx(
        &self,
        sentence_tokens: &[MorphLmToken<'_>],
        target_idx: usize,
        readings: &[WordAnalysis],
    ) -> Option<f64> {
        if target_idx >= sentence_tokens.len() {
            return None;
        }
        let cands = self.candidate_readings(readings);
        if cands.is_empty() {
            return None;
        }
        let (encoded, masked, target) = self.encode_context_window(sentence_tokens, target_idx);
        let inputs = build_reading_inputs(&encoded);
        let slices: Vec<&[ReadingInput<'_>]> = inputs.iter().map(Vec::as_slice).collect();
        self.nll_after_pass(&slices, &masked, target, &cands)
    }

    /// Scores every candidate's readings with a single unmasked pass per candidate using only the POS and root heads.
    pub fn score_readings_batch_nll(&self, candidates: &[&[WordAnalysis]]) -> Vec<Option<f64>> {
        candidates
            .iter()
            .map(|readings| self.score_readings_nll(readings))
            .collect()
    }

    /// Scores every candidate's readings against a single masked-context backbone pass.
    pub fn score_readings_batch_nll_ctx(
        &self,
        sentence_tokens: &[MorphLmToken<'_>],
        target_idx: usize,
        candidates: &[&[WordAnalysis]],
    ) -> Vec<Option<f64>> {
        let len = sentence_tokens.len();
        if target_idx >= len || candidates.is_empty() {
            return vec![None; candidates.len()];
        }
        let per_cand: Vec<Vec<CandidateReading>> = candidates
            .iter()
            .map(|readings| self.candidate_readings(readings))
            .collect();
        if per_cand.iter().all(Vec::is_empty) {
            return vec![None; candidates.len()];
        }
        let (encoded, masked, target) = self.encode_context_window(sentence_tokens, target_idx);
        let inputs = build_reading_inputs(&encoded);
        let slices: Vec<&[ReadingInput<'_>]> = inputs.iter().map(Vec::as_slice).collect();

        let cfg = &self.model.config;
        let Some(mut ws) = self.take_workspace() else {
            return vec![None; candidates.len()];
        };
        let state =
            self.model
                .forward_masked_target(&slices, &masked, target, &mut ws, Backend::Auto);
        let pos_logits = &state.pos_logits[..cfg.n_pos];
        let Some(pos_log_z) = logit_log_z(pos_logits) else {
            self.return_workspace(ws);
            return vec![None; candidates.len()];
        };

        let mut distinct_pos: Vec<usize> = Vec::new();
        let mut offsets = Vec::with_capacity(per_cand.len() + 1);
        offsets.push(0usize);
        for cands in &per_cand {
            for r in cands {
                if r.pos_id < cfg.n_pos && !distinct_pos.contains(&r.pos_id) {
                    distinct_pos.push(r.pos_id);
                }
            }
            offsets.push(offsets.last().copied().unwrap_or(0) + cands.len());
        }
        let total_readings = offsets.last().copied().unwrap_or(0);
        let mut reading_nlls: Vec<Option<f64>> = vec![None; total_readings];

        self.visit_root_logits_for_pos(
            &state.hidden,
            pos_logits,
            pos_log_z,
            &distinct_pos,
            &mut ws,
            |pos_id, entry| {
                let Some((pos_nll, root_logits, root_log_z)) = entry else {
                    return true;
                };
                let mut oov_root_nll: Option<f64> = None;
                for (ci, cands) in per_cand.iter().enumerate() {
                    let base = offsets[ci];
                    for (ri, r) in cands.iter().enumerate() {
                        if r.pos_id != pos_id {
                            continue;
                        }
                        let root_nll =
                            match r.root_id {
                                Some(id) => logit_nll_from_log_z(root_logits, root_log_z, id),
                                None => Some(*oov_root_nll.get_or_insert_with(|| {
                                    median_root_nll(root_logits, root_log_z)
                                })),
                            };
                        if let Some(rn) = root_nll {
                            let sum = pos_nll + rn;
                            if sum.is_finite() {
                                reading_nlls[base + ri] = Some(sum);
                            }
                        }
                    }
                }
                true
            },
        );
        self.return_workspace(ws);

        offsets
            .windows(2)
            .map(|w| {
                let vals = &reading_nlls[w[0]..w[1]];
                let resolved: Option<Vec<f64>> = vals.iter().copied().collect();
                resolved.and_then(|v| combine_reading_nlls(&v))
            })
            .collect()
    }

    fn encode_context_window(
        &self,
        sentence_tokens: &[MorphLmToken<'_>],
        target_idx: usize,
    ) -> (Vec<Vec<ContextReading>>, Vec<bool>, usize) {
        let len = sentence_tokens.len();
        let window = self.model.config.max_seq_len.min(len);
        let start = target_idx.saturating_sub(window / 2).min(len - window);
        let target = target_idx - start;
        let encoded = sentence_tokens[start..start + window]
            .iter()
            .enumerate()
            .map(|(t, token)| {
                if t == target {
                    Vec::new()
                } else {
                    self.encode_token(token)
                }
            })
            .collect();
        let masked = (0..window).map(|t| t == target).collect();
        (encoded, masked, target)
    }

    fn take_workspace(&self) -> Option<Workspace> {
        let cfg = &self.model.config;
        let mut pool = self
            .workspaces
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        pool.pop().or_else(|| allocate_checked_workspace(cfg).ok())
    }

    fn return_workspace(&self, ws: Workspace) {
        let ws_bytes = self
            .model
            .config
            .try_workspace_bytes()
            .unwrap_or(usize::MAX);
        if ws_bytes <= MAX_POOLED_WORKSPACE_BYTES {
            let mut pool = self
                .workspaces
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let next_bytes = pool.len().saturating_add(1).saturating_mul(ws_bytes);
            if pool.len() < MAX_POOLED_WORKSPACES && next_bytes <= MAX_POOLED_WORKSPACE_BYTES {
                pool.push(ws);
            }
        }
    }

    // Deduplicated `(pos_id, root_id)` pairs for candidate scoring; keeps OOV/added roots (`u32::MAX`) with `root_id = None`.
    fn candidate_readings(&self, readings: &[WordAnalysis]) -> Vec<CandidateReading> {
        let cfg = &self.model.config;
        let unk_root = if ID_UNK < cfg.n_roots { ID_UNK } else { 0 };
        let unk_pos = if ID_UNK < cfg.n_pos { ID_UNK } else { 0 };
        let mut out: Vec<CandidateReading> = Vec::with_capacity(readings.len());
        for reading in readings {
            let raw_root = usize::try_from(reading.root_morpheme_index)
                .ok()
                .and_then(|idx| reading.morpheme_ids.get(idx).copied());
            let (pos_id, root_id) = if let Some(tables) = &self.vocab {
                let pos = reading
                    .pos_id
                    .and_then(|id| tables.pos_by_id.get(id as usize).copied())
                    .unwrap_or(unk_pos);
                if pos >= cfg.n_pos {
                    continue;
                }
                let root = match raw_root {
                    Some(u32::MAX) | None => None,
                    Some(id) => {
                        let m = tables
                            .root_by_morpheme
                            .get(id as usize)
                            .copied()
                            .unwrap_or(unk_root);
                        if m >= cfg.n_roots {
                            continue;
                        }
                        Some(m)
                    }
                };
                (pos, root)
            } else {
                let Some(pos) = reading
                    .pos_id
                    .map(|id| id as usize)
                    .filter(|&id| id < cfg.n_pos)
                else {
                    continue;
                };
                let root = match raw_root {
                    Some(u32::MAX) | None => None,
                    Some(id) => {
                        let id = id as usize;
                        if id >= cfg.n_roots {
                            continue;
                        }
                        Some(id)
                    }
                };
                (pos, root)
            };
            let cand = CandidateReading { pos_id, root_id };
            // Deduplicate by (pos_id, root_id) so unmodeled affix variants don't inflate logsumexp by ln(k).
            if !out.contains(&cand) {
                out.push(cand);
            }
        }
        out
    }

    // `(reading index, pos_id, root_id, root_pos_id)` for each reading whose ids the model holds.
    fn valid_readings(&self, readings: &[WordAnalysis]) -> Vec<(usize, usize, usize, usize)> {
        let cfg = &self.model.config;
        if let Some(tables) = &self.vocab {
            let unk_root = if ID_UNK < cfg.n_roots { ID_UNK } else { 0 };
            let unk_pos = if ID_UNK < cfg.n_pos { ID_UNK } else { 0 };
            return readings
                .iter()
                .enumerate()
                .filter_map(|(index, reading)| {
                    let raw_root = usize::try_from(reading.root_morpheme_index)
                        .ok()
                        .and_then(|idx| reading.morpheme_ids.get(idx).copied())
                        .filter(|&id| id != u32::MAX)? as usize;
                    let root_id = tables
                        .root_by_morpheme
                        .get(raw_root)
                        .copied()
                        .unwrap_or(unk_root);
                    let pos_id = reading
                        .pos_id
                        .and_then(|id| tables.pos_by_id.get(id as usize).copied())
                        .unwrap_or(unk_pos);
                    if root_id >= cfg.n_roots || pos_id >= cfg.n_pos {
                        return None;
                    }
                    let root_pos_id = self.root_pos_id(raw_root, pos_id);
                    Some((index, pos_id, root_id, root_pos_id))
                })
                .collect();
        }
        readings
            .iter()
            .enumerate()
            .filter_map(|(index, reading)| {
                let root_id = usize::try_from(reading.root_morpheme_index)
                    .ok()
                    .and_then(|idx| reading.morpheme_ids.get(idx).copied())
                    .filter(|&id| id != u32::MAX)
                    .map(|id| id as usize)
                    .filter(|&id| id < cfg.n_roots)?;
                let pos_id = reading
                    .pos_id
                    .map(|id| id as usize)
                    .filter(|&id| id < cfg.n_pos)?;
                let root_pos_id = self.root_pos_id(root_id, pos_id);
                Some((index, pos_id, root_id, root_pos_id))
            })
            .collect()
    }

    // A context token's readings; punctuation and unparsed words become one special-id reading.
    fn encode_token(&self, token: &MorphLmToken<'_>) -> Vec<ContextReading> {
        let cfg = &self.model.config;
        let special = |id: usize| {
            (id < cfg.n_roots && id < cfg.n_pos).then(|| ContextReading {
                root_id: id,
                pos_id: id,
                root_pos_id: if id < cfg.n_root_pos { id } else { 0 },
                affixes: Vec::new(),
            })
        };
        if token.is_punct {
            return special(ID_UNK).into_iter().collect();
        }
        let valid = self.valid_readings(token.readings);
        if valid.is_empty() {
            return special(ID_UNPARSED).into_iter().collect();
        }
        valid
            .into_iter()
            .map(|(index, pos_id, root_id, root_pos_id)| ContextReading {
                root_id,
                pos_id,
                root_pos_id,
                affixes: self.affixes_of(&token.readings[index]),
            })
            .collect()
    }

    // Encodes `(morph, slot, ord)` in HC firing order (prefixes innermost first 1..=8, then suffixes 9..=16).
    pub(crate) fn affixes_of(&self, reading: &WordAnalysis) -> Vec<Affix> {
        let cfg = &self.model.config;
        let Ok(root) = usize::try_from(reading.root_morpheme_index) else {
            return Vec::new();
        };
        let ids = &reading.morpheme_ids;
        let prefixes = ids.iter().take(root).rev().copied().map(|id| (id, true));
        let suffixes = ids.iter().skip(root + 1).copied().map(|id| (id, false));
        let mut pre_dist = 0usize;
        let mut suf_dist = 0usize;
        let mut out = Vec::new();
        let unk_morph = if ID_UNK < cfg.n_morph { ID_UNK } else { 0 };
        for (id, is_prefix) in prefixes.chain(suffixes) {
            if out.len() >= MAX_AFFIXES {
                break;
            }
            if id == u32::MAX {
                continue;
            }
            let raw = id as usize;
            let (morph, slot) = if let Some(tables) = &self.vocab {
                if tables.is_root.get(raw).copied().unwrap_or(false) {
                    continue;
                }
                let morph = tables
                    .morph_by_morpheme
                    .get(raw)
                    .copied()
                    .unwrap_or(unk_morph);
                let slot = match tables.slot_by_morpheme.get(raw).copied().flatten() {
                    Some(s) => s,
                    None if tables.is_clitic.get(raw).copied().unwrap_or(false) => {
                        tables.unslotted_clitic_slot
                    }
                    None if is_prefix => tables.unslotted_prefix_slot,
                    None => tables.unslotted_suffix_slot,
                };
                (morph, slot)
            } else {
                let slot = match self.morphemes.get(raw) {
                    Some(Morpheme::Root { .. }) => continue,
                    Some(&Morpheme::Affix { slot }) => slot,
                    None => UNSLOTTED,
                };
                (raw, slot)
            };
            let ord = if is_prefix {
                1 + pre_dist.min(MAX_AFFIXES - 1)
            } else {
                FIRST_SUFFIX_ORD + suf_dist.min(MAX_AFFIXES - 1)
            };
            if morph != 0 && morph < cfg.n_morph && slot < cfg.n_slot && ord < cfg.n_ord {
                if is_prefix {
                    pre_dist += 1;
                } else {
                    suf_dist += 1;
                }
                out.push((morph, slot, ord));
            }
        }
        out
    }

    /// Scores root logits per unique in-bounds POS id, batching `>= 2`-POS chunks to `ws.max_len`.
    pub(super) fn visit_root_logits_for_pos(
        &self,
        hidden: &[f32],
        pos_logits: &[f32],
        pos_log_z: f64,
        distinct_pos: &[usize],
        ws: &mut Workspace,
        mut on_pos: impl FnMut(usize, Option<(f64, &[f32], f64)>) -> bool,
    ) {
        if distinct_pos.is_empty() {
            return;
        }
        let n_roots = self.model.config.n_roots;
        let chunk_max = ws.max_len.max(1);
        for chunk in distinct_pos.chunks(chunk_max) {
            if chunk.len() == 1 {
                let pos_id = chunk[0];
                let entry =
                    logit_nll_from_log_z(pos_logits, pos_log_z, pos_id).and_then(|pos_nll| {
                        self.model.forward_root_logits_from_hidden(
                            hidden,
                            pos_id,
                            ws,
                            Backend::Auto,
                        );
                        let root_logits = &ws.root_logits[..n_roots];
                        let root_log_z = logit_log_z(root_logits)?;
                        Some((pos_nll, root_logits, root_log_z))
                    });
                if !on_pos(pos_id, entry) {
                    return;
                }
            } else {
                debug_assert!(chunk.iter().all(|&p| p < pos_logits.len()));
                self.model
                    .forward_root_logits_batch_from_hidden(hidden, chunk, ws, Backend::Auto);
                for (row, &pos_id) in chunk.iter().enumerate() {
                    let entry =
                        logit_nll_from_log_z(pos_logits, pos_log_z, pos_id).and_then(|pos_nll| {
                            let root_logits = &ws.root_logits[row * n_roots..(row + 1) * n_roots];
                            let root_log_z = logit_log_z(root_logits)?;
                            Some((pos_nll, root_logits, root_log_z))
                        });
                    if !on_pos(pos_id, entry) {
                        return;
                    }
                }
            }
        }
    }

    // Runs the backbone once, then scores every reading from the target hidden vector via the POS/root-only head.
    fn nll_after_pass(
        &self,
        tokens: &[&[ReadingInput<'_>]],
        masked: &[bool],
        target: usize,
        cands: &[CandidateReading],
    ) -> Option<f64> {
        if cands.is_empty() {
            return None;
        }
        let cfg = &self.model.config;
        let mut ws = self.take_workspace()?;

        let state =
            self.model
                .forward_masked_target(tokens, masked, target, &mut ws, Backend::Auto);
        let pos_logits = &state.pos_logits[..cfg.n_pos];
        let Some(pos_log_z) = logit_log_z(pos_logits) else {
            self.return_workspace(ws);
            return None;
        };

        let mut distinct_pos = Vec::new();
        for r in cands {
            if r.pos_id < cfg.n_pos && !distinct_pos.contains(&r.pos_id) {
                distinct_pos.push(r.pos_id);
            }
        }
        let mut reading_nlls: Vec<f64> = Vec::with_capacity(cands.len());
        let mut failed = distinct_pos.is_empty();
        if !failed {
            // Condition `root_logits` once per distinct `pos_id` rather than `argmax(pos_logits)`.
            self.visit_root_logits_for_pos(
                &state.hidden,
                pos_logits,
                pos_log_z,
                &distinct_pos,
                &mut ws,
                |pos_id, entry| {
                    let Some((pos_nll, root_logits, root_log_z)) = entry else {
                        failed = true;
                        return false;
                    };
                    let mut oov_root_nll: Option<f64> = None;
                    for r in cands {
                        if r.pos_id != pos_id {
                            continue;
                        }
                        let root_nll =
                            match r.root_id {
                                Some(id) => logit_nll_from_log_z(root_logits, root_log_z, id),
                                None => Some(*oov_root_nll.get_or_insert_with(|| {
                                    median_root_nll(root_logits, root_log_z)
                                })),
                            };
                        let Some(rn) = root_nll else {
                            failed = true;
                            return false;
                        };
                        reading_nlls.push(pos_nll + rn);
                    }
                    true
                },
            );
        }

        self.return_workspace(ws);
        if failed || reading_nlls.len() != cands.len() {
            return None;
        }
        combine_reading_nlls(&reading_nlls)
    }
}

pub(super) fn median_of_sorted(sorted: &[f64]) -> Option<f64> {
    let n = sorted.len();
    if n == 0 {
        return None;
    }
    let m = if n % 2 == 1 {
        sorted[n / 2]
    } else {
        0.5 * (sorted[n / 2 - 1] + sorted[n / 2])
    };
    m.is_finite().then_some(m)
}

pub(super) fn median_root_nll(root_logits: &[f32], root_log_z: f64) -> f64 {
    if !root_log_z.is_finite() || root_logits.is_empty() {
        return MAX_OOV_ROOT_NLL;
    }
    // Skip special ids 0..=3 (pad/unk/mask/unparsed) when real root entries exist.
    let slice = if root_logits.len() > 4 {
        &root_logits[4..]
    } else {
        root_logits
    };
    let mut finite: Vec<f64> = slice
        .iter()
        .map(|&v| f64::from(v))
        .filter(|v| v.is_finite())
        .collect();
    let n = finite.len();
    if n == 0 {
        return MAX_OOV_ROOT_NLL;
    }
    let mid = n / 2;
    let (_, &mut hi, _) = finite.select_nth_unstable_by(mid, f64::total_cmp);
    let med = if n % 2 == 1 {
        hi
    } else {
        let lo = finite[..mid]
            .iter()
            .copied()
            .fold(f64::NEG_INFINITY, f64::max);
        0.5 * (lo + hi)
    };
    let nll = (root_log_z - med).max(0.0);
    if nll.is_finite() {
        nll
    } else {
        MAX_OOV_ROOT_NLL
    }
}

/// Marginal word NLL `-logsumexp_r(-nll_r)`, clamped to `[0.0, MAX_LM_NATS]`.
pub(super) fn combine_reading_nlls(nlls: &[f64]) -> Option<f64> {
    if nlls.is_empty() {
        return None;
    }
    if nlls.len() == 1 {
        let v = nlls[0];
        return v.is_finite().then_some(v.clamp(0.0, MAX_LM_NATS));
    }
    let mut max_lp = f64::NEG_INFINITY;
    for &nll in nlls {
        if !nll.is_finite() {
            return None;
        }
        max_lp = max_lp.max(-nll);
    }
    let sum_exp: f64 = nlls.iter().map(|&nll| (-nll - max_lp).exp()).sum();
    if !sum_exp.is_finite() || sum_exp <= 0.0 {
        return None;
    }
    let combined = -(max_lp + sum_exp.ln());
    combined
        .is_finite()
        .then_some(combined.clamp(0.0, MAX_LM_NATS))
}

#[cfg(test)]
pub(super) fn push_distinct_pos(
    distinct_pos: &mut Vec<usize>,
    valid: &[(usize, usize, usize, usize)],
    n_pos: usize,
) {
    for &(_, pos_id, _, _) in valid {
        if pos_id < n_pos && !distinct_pos.contains(&pos_id) {
            distinct_pos.push(pos_id);
        }
    }
}

fn build_reading_inputs<'a>(encoded: &'a [Vec<ContextReading>]) -> Vec<Vec<ReadingInput<'a>>> {
    encoded
        .iter()
        .map(|readings| {
            let weight = 1.0f32 / (readings.len() as f32);
            readings
                .iter()
                .map(|r| ReadingInput {
                    root_id: r.root_id,
                    pos_id: r.pos_id,
                    root_pos_id: r.root_pos_id,
                    affixes: &r.affixes,
                    weight,
                })
                .collect()
        })
        .collect()
}

pub(super) fn logit_log_z(logits: &[f32]) -> Option<f64> {
    let mut max_v = f64::NEG_INFINITY;
    for &v in logits {
        let vf = f64::from(v);
        if !vf.is_finite() {
            return None;
        }
        if vf > max_v {
            max_v = vf;
        }
    }
    let sum_exp: f64 = logits.iter().map(|&v| (f64::from(v) - max_v).exp()).sum();
    if !sum_exp.is_finite() || sum_exp <= 0.0 {
        return None;
    }
    let log_z = max_v + sum_exp.ln();
    log_z.is_finite().then_some(log_z)
}

pub(super) fn logit_nll_from_log_z(logits: &[f32], log_z: f64, target: usize) -> Option<f64> {
    if target >= logits.len() {
        return None;
    }
    let nll = log_z - f64::from(logits[target]);
    nll.is_finite().then_some(nll.max(0.0))
}

fn deadline_or_cancelled(bounds: &crate::bounds::Bounds) -> bool {
    matches!(
        bounds.stop_now(0),
        Some(crate::StopReason::Cancelled | crate::StopReason::Deadline)
    ) || bounds.remaining_time().is_some_and(|r| r.is_zero())
}

/// Reranks Phase-1 grammar suggestions with a single masked-context backbone pass (when context is set); returns `false` if skipped.
pub(crate) fn rerank_morphlm_suggestions(
    suggestions: &mut [Suggestion],
    readings_by_idx: &[&[WordAnalysis]],
    base: &WeightedLinearScorer,
    runtime: &MorphLmRuntime,
    lm_units_per_nat: f64,
    signals: &SignalStore<'_>,
    bounds: &crate::bounds::Bounds,
) -> bool {
    if lm_units_per_nat <= 0.0
        || !lm_units_per_nat.is_finite()
        || suggestions.is_empty()
        || deadline_or_cancelled(bounds)
    {
        return false;
    }
    let eligible: Vec<usize> = suggestions
        .iter()
        .enumerate()
        .filter_map(|(idx, s)| {
            if !s.from_grammar
                || s.from_override
                || s.kind == crate::ops::suggest::SuggestionKind::Script
            {
                return None;
            }
            Some(idx)
        })
        .collect();
    if eligible.is_empty() || deadline_or_cancelled(bounds) {
        return false;
    }
    let empty_readings: &[WordAnalysis] = &[];
    let reading_slices: Vec<&[WordAnalysis]> = eligible
        .iter()
        .map(|&idx| readings_by_idx.get(idx).copied().unwrap_or(empty_readings))
        .collect();
    let context = signals.context();
    let nlls = match context.target_idx {
        Some(target) if target < context.sentence_tokens.len() => {
            runtime.score_readings_batch_nll_ctx(context.sentence_tokens, target, &reading_slices)
        }
        _ => {
            let mut out = Vec::with_capacity(reading_slices.len());
            for readings in &reading_slices {
                if deadline_or_cancelled(bounds) {
                    return false;
                }
                out.push(runtime.score_readings_nll(readings));
            }
            out
        }
    };
    let mut finite_nlls: Vec<f64> = nlls
        .iter()
        .filter_map(|opt| {
            opt.filter(|v| v.is_finite())
                .map(|v| v.clamp(0.0, MAX_LM_NATS))
        })
        .collect();
    if finite_nlls.is_empty() {
        return false;
    }
    finite_nlls.sort_by(f64::total_cmp);
    let min_nll = finite_nlls[0];
    let fallback_nll = median_of_sorted(&finite_nlls)
        .unwrap_or(MAX_OOV_ROOT_NLL)
        .clamp(0.0, MAX_LM_NATS);
    for (idx, nll) in eligible.into_iter().zip(nlls) {
        let eff_nll = nll
            .filter(|v| v.is_finite())
            .map_or(fallback_nll, |v| v.clamp(0.0, MAX_LM_NATS));
        // Subtract cohort min NLL so best-LM stays at 0 and edit-1 isn't pushed past edit2_offset.
        let delta_nll = (eff_nll - min_nll).max(0.0);
        let lm_penalty = (delta_nll * lm_units_per_nat * (UNIT as f64))
            .round()
            .min(f64::from(u32::MAX)) as u64;
        if lm_penalty == 0 {
            continue;
        }
        let s = &mut suggestions[idx];
        let rescored = base.rerank_cached_with_lm_penalty(
            &CachedSuggestFeatures {
                word: &s.word,
                kind: s.kind,
                edits: s.edits,
                base_cost_units: s.base_cost_units,
                script_swapped: !s.changes.is_empty(),
                from_grammar: s.from_grammar,
                readings: readings_by_idx.get(idx).copied().unwrap_or(empty_readings),
            },
            s.penalty_units,
            lm_penalty,
            signals,
        );
        s.cost_units = rescored.cost_units;
        s.penalty_units = rescored.penalty_units;
    }
    base.sort_suggest(suggestions);
    true
}

/// `CandidateScorer` layering an optional `MorphLmRuntime` on `WeightedLinearScorer` (no-op at `lm_units_per_nat == 0.0`).
#[derive(Clone)]
pub struct MorphLmScorer {
    base: WeightedLinearScorer,
    runtime: Arc<MorphLmRuntime>,
    lm_units_per_nat: f64,
}

impl std::fmt::Debug for MorphLmScorer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MorphLmScorer")
            .field("base", &self.base)
            .field("runtime", &self.runtime)
            .field("lm_units_per_nat", &self.lm_units_per_nat)
            .finish()
    }
}

impl MorphLmScorer {
    /// Wraps `base` with `runtime` using default `lm_units_per_nat = 0.0` (zero score delta until configured).
    pub fn new(base: WeightedLinearScorer, runtime: Arc<MorphLmRuntime>) -> Self {
        Self {
            base,
            runtime,
            lm_units_per_nat: super::DEFAULT_LM_UNITS_PER_NAT,
        }
    }

    /// Sets the LM penalty weight in edit `UNIT`s per nat of negative log-likelihood.
    pub fn with_lm_units_per_nat(mut self, lm_units_per_nat: f64) -> Self {
        self.lm_units_per_nat = if lm_units_per_nat.is_finite() && lm_units_per_nat > 0.0 {
            lm_units_per_nat
        } else {
            0.0
        };
        self
    }

    /// Returns the underlying `WeightedLinearScorer`.
    pub fn base(&self) -> &WeightedLinearScorer {
        &self.base
    }

    /// Returns the attached `MorphLmRuntime`.
    pub fn runtime(&self) -> &Arc<MorphLmRuntime> {
        &self.runtime
    }

    fn max_lm_penalty_swing(&self) -> f64 {
        if self.lm_units_per_nat > 0.0 && self.lm_units_per_nat.is_finite() {
            (MAX_LM_NATS * self.lm_units_per_nat * (UNIT as f64))
                .ceil()
                .min(f64::from(u32::MAX))
        } else {
            0.0
        }
    }

    fn lm_penalty_units(&self, readings: &[WordAnalysis], signals: &SignalStore<'_>) -> u64 {
        if self.lm_units_per_nat <= 0.0 || readings.is_empty() {
            return 0;
        }
        let context = signals.context();
        let nll = match context.target_idx {
            Some(target) if target < context.sentence_tokens.len() => self
                .runtime
                .score_readings_nll_ctx(context.sentence_tokens, target, readings),
            _ => self.runtime.score_readings_nll(readings),
        };
        let Some(nll) = nll else {
            return 0;
        };
        (nll.clamp(0.0, MAX_LM_NATS) * self.lm_units_per_nat * (UNIT as f64))
            .round()
            .min(f64::from(u32::MAX)) as u64
    }
}

impl CandidateScorer for MorphLmScorer {
    fn weights_used(&self) -> SuggestWeightsUsed {
        self.base.weights_used()
    }

    fn uses_document(&self) -> bool {
        self.base.uses_document()
    }

    fn uses_word_shape_signals(&self) -> bool {
        self.base.uses_word_shape_signals() || self.lm_units_per_nat > 0.0
    }

    fn needs_readings(&self) -> bool {
        self.lm_units_per_nat > 0.0
    }

    fn wants_document_class_probabilities(&self) -> bool {
        self.base.wants_document_class_probabilities()
    }

    fn flat_edit_costs(&self) -> Option<[u64; 4]> {
        self.base.flat_edit_costs()
    }

    fn cheapest_flat_edit(&self) -> u64 {
        self.base.cheapest_flat_edit()
    }

    fn surface_prior_hint(&self, word: &str, signals: &SignalStore<'_>) -> f64 {
        self.base.surface_prior_hint(word, signals)
    }

    fn max_prior_bonus(&self, signals: &SignalStore<'_>) -> f64 {
        self.base.max_prior_bonus(signals)
    }

    fn max_frequency_swing(&self, signals: &SignalStore<'_>) -> f64 {
        let base_swing = self.base.max_frequency_swing(signals);
        let lm_swing = self.max_lm_penalty_swing();
        if lm_swing == 0.0 {
            base_swing
        } else {
            base_swing + lm_swing
        }
    }

    fn suggest_policy(&self, signals: &SignalStore<'_>) -> SuggestSearchPolicy {
        let mut policy = self.base.suggest_policy(signals);
        if self.lm_units_per_nat > 0.0 {
            policy.has_dynamic_signals = true;
            policy.stages_strictly_ordered = false;
        }
        policy
    }

    fn score_suggest(
        &self,
        features: &SuggestFeatures<'_>,
        signals: &SignalStore<'_>,
    ) -> SuggestScore {
        let base_score = self.base.score_suggest(features, signals);
        if matches!(features.origin, super::CandidateOrigin::Vouched(_))
            || features.kind == crate::ops::suggest::SuggestionKind::Script
        {
            return base_score;
        }
        let lm_penalty = self.lm_penalty_units(features.readings, signals);
        if lm_penalty == 0 {
            return base_score;
        }
        SuggestScore {
            cost_units: base_score.cost_units.saturating_add(lm_penalty),
            base_cost_units: base_score.base_cost_units,
            penalty_units: base_score.penalty_units.saturating_add(lm_penalty),
            log_prob: base_score.log_prob,
        }
    }

    fn rescore_suggest_with_penalty(
        &self,
        features: &SuggestFeatures<'_>,
        penalty_units: u64,
        signals: &SignalStore<'_>,
    ) -> SuggestScore {
        if self.lm_units_per_nat > 0.0
            && !matches!(features.origin, super::CandidateOrigin::Vouched(_))
            && features.kind != crate::ops::suggest::SuggestionKind::Script
            && !features.readings.is_empty()
        {
            // Separate LM from TRNG so TRNG stays clamped by maxCost while LM remains unclamped.
            let lm_penalty = self.lm_penalty_units(features.readings, signals);
            let trng_penalty = penalty_units.saturating_sub(lm_penalty);
            let base = self
                .base
                .rescore_suggest_with_penalty(features, trng_penalty, signals);
            return SuggestScore {
                cost_units: base.cost_units.saturating_add(lm_penalty),
                base_cost_units: base.base_cost_units,
                penalty_units: base.penalty_units.saturating_add(lm_penalty),
                log_prob: base.log_prob,
            };
        }
        self.base
            .rescore_suggest_with_penalty(features, penalty_units, signals)
    }

    fn rerank_cached_suggest(
        &self,
        cached: &CachedSuggestFeatures<'_>,
        signals: &SignalStore<'_>,
    ) -> SuggestScore {
        let base_score = self.base.rerank_cached_suggest(cached, signals);
        if !cached.from_grammar || cached.kind == crate::ops::suggest::SuggestionKind::Script {
            return base_score;
        }
        let lm_penalty = self.lm_penalty_units(cached.readings, signals);
        if lm_penalty == 0 {
            return base_score;
        }
        SuggestScore {
            cost_units: base_score.cost_units.saturating_add(lm_penalty),
            base_cost_units: base_score.base_cost_units,
            penalty_units: base_score.penalty_units.saturating_add(lm_penalty),
            log_prob: base_score.log_prob,
        }
    }

    fn sort_suggest(&self, suggestions: &mut [Suggestion]) {
        self.base.sort_suggest(suggestions);
    }

    fn sort_costed_edit1(&self, suggestions: &mut [Suggestion]) {
        self.base.sort_costed_edit1(suggestions);
    }

    fn scoring_basis(&self, signals: &SignalStore<'_>) -> ScoringBasis {
        ScoringBasis {
            morph_lm: self.lm_units_per_nat > 0.0,
            ..self.base.scoring_basis(signals)
        }
    }

    fn stems_use_document_shape(&self) -> bool {
        self.base.stems_use_document_shape()
    }

    fn prepare_stems<'a>(&'a self, signals: &'a SignalStore<'a>) -> Box<dyn StemScorer + 'a> {
        self.base.prepare_stems(signals)
    }

    fn score_predict(&self, features: &PredictFeatures<'_>, signals: &SignalStore<'_>) -> u64 {
        let base_cost = self.base.score_predict(features, signals);
        base_cost.saturating_add(self.lm_penalty_units(features.readings, signals))
    }
}
