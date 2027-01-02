//! Optional Enhancer Morph-LM (`MLM1`) loader and `CandidateScorer` wrapper (ADR 0038).

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use pg_featstruct::FeatureValue;
use pg_grammar::model::{Grammar, MorphRuleDef, SynFeatureKind, TemplateSlotZone};
use pg_morphlm::{Backend, FormatError, ModelConfig, MorphLm, ReadingInput, Workspace};
use pg_parse::WordAnalysis;
use serde::Deserialize;

use super::morphlm_load::encode_hex_32;
use super::morphlm_score::{
    affix_nll_from_logits, combine_reading_nlls_unclamped, combined_normalized_entropy,
    entropy_gate, logit_log_z_temp, logit_nll_from_log_z_temp, normalized_entropy,
    normalized_root_entropy, weighted_conditional_entropy, MorphLmScoringConfig,
};
pub(super) use super::morphlm_score::{combine_reading_nlls, median_root_nll};
#[cfg(test)]
pub(super) use super::morphlm_score::{logit_log_z, logit_nll_from_log_z, MAX_LM_NATS};
use super::MorphLmToken;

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

/// Candidate reading: in-vocab `pos_id`, `root_id` (`None` = OOV), and canonical affix ids.
#[derive(Clone, Debug, PartialEq, Eq)]
struct CandidateReading {
    pos_id: usize,
    root_id: Option<usize>,
    excl_ids: Vec<usize>,
    rep_ids: Vec<usize>,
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
    #[serde(default)]
    pub excl_to_id: HashMap<String, usize>,
    #[serde(default)]
    pub rep_to_id: HashMap<String, usize>,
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
    excl_by_morpheme: Vec<Option<usize>>,
    rep_by_morpheme: Vec<Option<usize>>,
    has_affix_maps: bool,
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
        let mut excl_by_morpheme = vec![None; morph_count];
        let mut rep_by_morpheme = vec![None; morph_count];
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
            if let Some(&id) = vocab.excl_to_id.get(&key) {
                if id < cfg.n_excl_logits {
                    excl_by_morpheme[idx] = Some(id);
                }
            }
            if let Some(&id) = vocab.rep_to_id.get(&key) {
                if id < cfg.n_rep {
                    rep_by_morpheme[idx] = Some(id);
                }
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
            excl_by_morpheme,
            rep_by_morpheme,
            has_affix_maps: !vocab.excl_to_id.is_empty() || !vocab.rep_to_id.is_empty(),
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
        self.score_readings_scored(readings, MorphLmScoringConfig::default())
            .map(|(nll, _)| nll)
    }

    /// Scores one candidate's readings with `config`, returning `(nll, entropy_gate)`.
    pub(crate) fn score_readings_scored(
        &self,
        readings: &[WordAnalysis],
        config: MorphLmScoringConfig,
    ) -> Option<(f64, f64)> {
        let want_ent = config.sanitized().entropy_gate_strength > 0.0;
        self.score_readings_scored_with_entropy(readings, config, want_ent)
            .map(|(nll, g, _)| (nll, g))
    }

    /// Scores one candidate's readings with `config`, returning `(nll, entropy_gate, raw_h_norm)`.
    pub(super) fn score_readings_scored_with_entropy(
        &self,
        readings: &[WordAnalysis],
        config: MorphLmScoringConfig,
        want_entropy: bool,
    ) -> Option<(f64, f64, Option<f64>)> {
        let cfg = config.sanitized();
        let cands = self.candidate_readings_for(readings, cfg.affix_weight > 0.0);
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
        self.nll_after_pass(
            &[&inputs],
            &[inputs.is_empty()],
            0,
            &cands,
            cfg,
            want_entropy,
        )
    }

    /// Scores one candidate's readings as a masked cloze at `target_idx` of the sentence (`None` also if `target_idx` is outside it).
    pub fn score_readings_nll_ctx(
        &self,
        sentence_tokens: &[MorphLmToken<'_>],
        target_idx: usize,
        readings: &[WordAnalysis],
    ) -> Option<f64> {
        self.score_readings_ctx_scored(
            sentence_tokens,
            target_idx,
            readings,
            MorphLmScoringConfig::default(),
        )
        .map(|(nll, _)| nll)
    }

    /// Scores one candidate's readings as a masked cloze with `config`, returning `(nll, entropy_gate)`.
    pub(crate) fn score_readings_ctx_scored(
        &self,
        sentence_tokens: &[MorphLmToken<'_>],
        target_idx: usize,
        readings: &[WordAnalysis],
        config: MorphLmScoringConfig,
    ) -> Option<(f64, f64)> {
        if target_idx >= sentence_tokens.len() {
            return None;
        }
        let cfg = config.sanitized();
        let cands = self.candidate_readings_for(readings, cfg.affix_weight > 0.0);
        if cands.is_empty() {
            return None;
        }
        let (encoded, masked, target) = self.encode_context_window(sentence_tokens, target_idx);
        let inputs = build_reading_inputs(&encoded);
        let slices: Vec<&[ReadingInput<'_>]> = inputs.iter().map(Vec::as_slice).collect();
        let want_ent = cfg.entropy_gate_strength > 0.0;
        self.nll_after_pass(&slices, &masked, target, &cands, cfg, want_ent)
            .map(|(nll, g, _)| (nll, g))
    }

    /// Scores every candidate's readings with a single unmasked pass per candidate using only the POS and root heads.
    pub fn score_readings_batch_nll(&self, candidates: &[&[WordAnalysis]]) -> Vec<Option<f64>> {
        candidates
            .iter()
            .map(|readings| self.score_readings_nll(readings))
            .collect()
    }

    /// True when affix-head scoring has mapped IDs (raw mode or `MLV1` with `excl_to_id`/`rep_to_id`).
    pub(super) fn supports_affix_scoring(&self) -> bool {
        let cfg = &self.model.config;
        (cfg.n_excl_logits > 0 || cfg.n_rep > 0)
            && self.vocab.as_ref().is_none_or(|t| t.has_affix_maps)
    }

    /// Scores every candidate's readings against a single masked-context backbone pass.
    pub fn score_readings_batch_nll_ctx(
        &self,
        sentence_tokens: &[MorphLmToken<'_>],
        target_idx: usize,
        candidates: &[&[WordAnalysis]],
    ) -> Vec<Option<f64>> {
        self.score_readings_batch_scored_ctx(
            sentence_tokens,
            target_idx,
            candidates,
            MorphLmScoringConfig::default(),
            None,
        )
        .0
    }

    /// Scores every candidate against one masked-context pass, returning `(nlls, entropy_gate)`.
    pub(crate) fn score_readings_batch_scored_ctx(
        &self,
        sentence_tokens: &[MorphLmToken<'_>],
        target_idx: usize,
        candidates: &[&[WordAnalysis]],
        scoring: MorphLmScoringConfig,
        bounds: Option<&crate::bounds::Bounds>,
    ) -> (Vec<Option<f64>>, f64) {
        let want_ent = scoring.sanitized().entropy_gate_strength > 0.0;
        let (nlls, g, _) = self.score_readings_batch_with_entropy_ctx(
            sentence_tokens,
            target_idx,
            candidates,
            scoring,
            want_ent,
            bounds,
        );
        (nlls, g)
    }

    /// Scores every candidate against one masked-context pass, returning `(nlls, entropy_gate, raw_h_norm)`.
    pub(super) fn score_readings_batch_with_entropy_ctx(
        &self,
        sentence_tokens: &[MorphLmToken<'_>],
        target_idx: usize,
        candidates: &[&[WordAnalysis]],
        scoring: MorphLmScoringConfig,
        want_entropy: bool,
        bounds: Option<&crate::bounds::Bounds>,
    ) -> (Vec<Option<f64>>, f64, Option<f64>) {
        let scoring = scoring.sanitized();
        let len = sentence_tokens.len();
        if target_idx >= len || candidates.is_empty() {
            return (vec![None; candidates.len()], 1.0, None);
        }
        let run_affix = scoring.affix_weight > 0.0 && self.supports_affix_scoring();
        let per_cand: Vec<Vec<CandidateReading>> = candidates
            .iter()
            .map(|readings| self.candidate_readings_for(readings, run_affix))
            .collect();
        if per_cand.iter().all(Vec::is_empty) {
            return (vec![None; candidates.len()], 1.0, None);
        }
        let (encoded, masked, target) = self.encode_context_window(sentence_tokens, target_idx);
        let inputs = build_reading_inputs(&encoded);
        let slices: Vec<&[ReadingInput<'_>]> = inputs.iter().map(Vec::as_slice).collect();

        let cfg = &self.model.config;
        let Some(mut ws) = self.take_workspace() else {
            return (vec![None; candidates.len()], 1.0, None);
        };
        let state =
            self.model
                .forward_masked_target(&slices, &masked, target, &mut ws, Backend::Auto);
        let pos_logits = &state.pos_logits[..cfg.n_pos];
        let temp = scoring.temperature;
        let Some(pos_log_z) = logit_log_z_temp(pos_logits, temp) else {
            self.return_workspace(ws);
            return (vec![None; candidates.len()], 1.0, None);
        };
        let h_pos = if want_entropy {
            normalized_entropy(pos_logits, temp)
        } else {
            0.0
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
        let mut pos_entropies: Vec<(usize, f64)> = Vec::new();
        let mut affix_pairs: Vec<(usize, Option<usize>)> = Vec::new();

        self.visit_root_logits_for_pos_temp(
            &state.hidden,
            pos_logits,
            pos_log_z,
            temp,
            &distinct_pos,
            &mut ws,
            |pos_id, entry| {
                let Some((pos_nll, root_logits, root_log_z)) = entry else {
                    return true;
                };
                if want_entropy {
                    pos_entropies.push((pos_id, normalized_root_entropy(root_logits, temp)));
                }
                let mut oov_root_nll: Option<f64> = None;
                for (ci, cands) in per_cand.iter().enumerate() {
                    let base = offsets[ci];
                    for (ri, r) in cands.iter().enumerate() {
                        if r.pos_id != pos_id {
                            continue;
                        }
                        if run_affix && !affix_pairs.contains(&(pos_id, r.root_id)) {
                            affix_pairs.push((pos_id, r.root_id));
                        }
                        let root_nll = match r.root_id {
                            Some(id) => {
                                logit_nll_from_log_z_temp(root_logits, root_log_z, id, temp)
                            }
                            None => Some(*oov_root_nll.get_or_insert_with(|| {
                                median_root_nll(root_logits, root_log_z, temp)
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
        if run_affix {
            for (pos_id, root_id) in affix_pairs {
                if bounds.is_some_and(super::morphlm_scorer::deadline_or_cancelled) {
                    self.return_workspace(ws);
                    return (vec![None; candidates.len()], 1.0, None);
                }
                if pos_id >= cfg.n_pos || root_id.is_some_and(|r| r >= cfg.n_roots) {
                    continue;
                }
                self.model
                    .forward_head_at(target, Some(pos_id), root_id, &mut ws, Backend::Auto);
                let excl_logits = &ws.excl_logits[..cfg.n_excl_logits];
                let rep_logits = &ws.rep_logits[..cfg.n_rep];
                for (ci, cands) in per_cand.iter().enumerate() {
                    let base = offsets[ci];
                    for (ri, r) in cands.iter().enumerate() {
                        if r.pos_id == pos_id && r.root_id == root_id {
                            if let Some(nll) = reading_nlls[base + ri].as_mut() {
                                match affix_nll_from_logits(
                                    excl_logits,
                                    &r.excl_ids,
                                    rep_logits,
                                    &r.rep_ids,
                                    temp,
                                ) {
                                    Some(aff_nll) => *nll += scoring.affix_weight * aff_nll,
                                    None => reading_nlls[base + ri] = None,
                                }
                            }
                        }
                    }
                }
            }
        }
        self.return_workspace(ws);

        let h_root = weighted_conditional_entropy(pos_logits, &pos_entropies, temp);
        let raw_h_norm = want_entropy.then(|| combined_normalized_entropy(h_pos, h_root));
        let g_ent = entropy_gate(h_pos, h_root, scoring.entropy_gate_strength);
        let cap_before_shift = scoring.is_s0_default();
        let out = offsets
            .windows(2)
            .map(|w| {
                let vals = &reading_nlls[w[0]..w[1]];
                let resolved: Option<Vec<f64>> = vals.iter().copied().collect();
                resolved.and_then(|v| {
                    if cap_before_shift {
                        combine_reading_nlls(&v)
                    } else {
                        combine_reading_nlls_unclamped(&v)
                    }
                })
            })
            .collect();
        (out, g_ent, raw_h_norm)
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

    // Deduplicated candidate readings; affix ids are populated and keyed only when `include_affixes`.
    fn candidate_readings_for(
        &self,
        readings: &[WordAnalysis],
        include_affixes: bool,
    ) -> Vec<CandidateReading> {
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
            let (excl_ids, rep_ids) = if include_affixes {
                self.affix_head_ids_of(reading)
            } else {
                (Vec::new(), Vec::new())
            };
            let cand = CandidateReading {
                pos_id,
                root_id,
                excl_ids,
                rep_ids,
            };
            if !out.contains(&cand) {
                out.push(cand);
            }
        }
        out
    }

    // Sorted, deduplicated `(excl_ids, rep_ids)` for affix-head BCE scoring.
    fn affix_head_ids_of(&self, reading: &WordAnalysis) -> (Vec<usize>, Vec<usize>) {
        let cfg = &self.model.config;
        let root_idx = usize::try_from(reading.root_morpheme_index).ok();
        let mut excl = Vec::new();
        let mut rep = Vec::new();
        for (i, &id) in reading.morpheme_ids.iter().enumerate() {
            if Some(i) == root_idx || id == u32::MAX {
                continue;
            }
            let raw = id as usize;
            if let Some(tables) = &self.vocab {
                if let Some(e) = tables.excl_by_morpheme.get(raw).copied().flatten() {
                    excl.push(e);
                }
                if let Some(r) = tables.rep_by_morpheme.get(raw).copied().flatten() {
                    rep.push(r);
                }
            } else {
                if matches!(self.morphemes.get(raw), Some(Morpheme::Root { .. })) {
                    continue;
                }
                if raw < cfg.n_excl_logits {
                    excl.push(raw);
                }
                if raw < cfg.n_rep {
                    rep.push(raw);
                }
            }
        }
        excl.sort_unstable();
        excl.dedup();
        rep.sort_unstable();
        rep.dedup();
        (excl, rep)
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
    #[cfg(test)]
    pub(super) fn visit_root_logits_for_pos(
        &self,
        hidden: &[f32],
        pos_logits: &[f32],
        pos_log_z: f64,
        distinct_pos: &[usize],
        ws: &mut Workspace,
        on_pos: impl FnMut(usize, Option<(f64, &[f32], f64)>) -> bool,
    ) {
        self.visit_root_logits_for_pos_temp(
            hidden,
            pos_logits,
            pos_log_z,
            1.0,
            distinct_pos,
            ws,
            on_pos,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn visit_root_logits_for_pos_temp(
        &self,
        hidden: &[f32],
        pos_logits: &[f32],
        pos_log_z: f64,
        temperature: f64,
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
                let entry = logit_nll_from_log_z_temp(pos_logits, pos_log_z, pos_id, temperature)
                    .and_then(|pos_nll| {
                        self.model.forward_root_logits_from_hidden(
                            hidden,
                            pos_id,
                            ws,
                            Backend::Auto,
                        );
                        let root_logits = &ws.root_logits[..n_roots];
                        let root_log_z = logit_log_z_temp(root_logits, temperature)?;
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
                        logit_nll_from_log_z_temp(pos_logits, pos_log_z, pos_id, temperature)
                            .and_then(|pos_nll| {
                                let root_logits =
                                    &ws.root_logits[row * n_roots..(row + 1) * n_roots];
                                let root_log_z = logit_log_z_temp(root_logits, temperature)?;
                                Some((pos_nll, root_logits, root_log_z))
                            });
                    if !on_pos(pos_id, entry) {
                        return;
                    }
                }
            }
        }
    }

    // Runs the backbone once, then scores every reading via POS/root (and optional affix heads).
    fn nll_after_pass(
        &self,
        tokens: &[&[ReadingInput<'_>]],
        masked: &[bool],
        target: usize,
        cands: &[CandidateReading],
        scoring: MorphLmScoringConfig,
        want_entropy: bool,
    ) -> Option<(f64, f64, Option<f64>)> {
        if cands.is_empty() {
            return None;
        }
        let cfg = &self.model.config;
        let temp = scoring.temperature;
        let mut ws = self.take_workspace()?;

        let state =
            self.model
                .forward_masked_target(tokens, masked, target, &mut ws, Backend::Auto);
        let pos_logits = &state.pos_logits[..cfg.n_pos];
        let Some(pos_log_z) = logit_log_z_temp(pos_logits, temp) else {
            self.return_workspace(ws);
            return None;
        };
        let h_pos = if want_entropy {
            normalized_entropy(pos_logits, temp)
        } else {
            0.0
        };

        let mut distinct_pos = Vec::new();
        for r in cands {
            if r.pos_id < cfg.n_pos && !distinct_pos.contains(&r.pos_id) {
                distinct_pos.push(r.pos_id);
            }
        }
        let mut reading_nlls: Vec<f64> = Vec::with_capacity(cands.len());
        let mut reading_cand_idx: Vec<usize> = Vec::with_capacity(cands.len());
        let mut affix_pairs: Vec<(usize, Option<usize>)> = Vec::new();
        let run_affix = scoring.affix_weight > 0.0 && self.supports_affix_scoring();
        let mut failed = distinct_pos.is_empty();
        if !failed {
            self.visit_root_logits_for_pos_temp(
                &state.hidden,
                pos_logits,
                pos_log_z,
                temp,
                &distinct_pos,
                &mut ws,
                |pos_id, entry| {
                    let Some((pos_nll, root_logits, root_log_z)) = entry else {
                        failed = true;
                        return false;
                    };
                    let mut oov_root_nll: Option<f64> = None;
                    for (ci, r) in cands.iter().enumerate() {
                        if r.pos_id != pos_id {
                            continue;
                        }
                        if run_affix && !affix_pairs.contains(&(pos_id, r.root_id)) {
                            affix_pairs.push((pos_id, r.root_id));
                        }
                        let root_nll = match r.root_id {
                            Some(id) => {
                                logit_nll_from_log_z_temp(root_logits, root_log_z, id, temp)
                            }
                            None => Some(*oov_root_nll.get_or_insert_with(|| {
                                median_root_nll(root_logits, root_log_z, temp)
                            })),
                        };
                        let Some(rn) = root_nll else {
                            failed = true;
                            return false;
                        };
                        reading_nlls.push(pos_nll + rn);
                        reading_cand_idx.push(ci);
                    }
                    true
                },
            );
        }
        if !failed && run_affix {
            for (pos_id, root_id) in affix_pairs {
                if pos_id >= cfg.n_pos || root_id.is_some_and(|r| r >= cfg.n_roots) {
                    failed = true;
                    break;
                }
                self.model
                    .forward_head_at(target, Some(pos_id), root_id, &mut ws, Backend::Auto);
                let excl_logits = &ws.excl_logits[..cfg.n_excl_logits];
                let rep_logits = &ws.rep_logits[..cfg.n_rep];
                for (&ci, nll) in reading_cand_idx.iter().zip(reading_nlls.iter_mut()) {
                    let r = &cands[ci];
                    if r.pos_id == pos_id && r.root_id == root_id {
                        match affix_nll_from_logits(
                            excl_logits,
                            &r.excl_ids,
                            rep_logits,
                            &r.rep_ids,
                            temp,
                        ) {
                            Some(aff_nll) => *nll += scoring.affix_weight * aff_nll,
                            None => {
                                failed = true;
                                break;
                            }
                        }
                    }
                }
                if failed {
                    break;
                }
            }
        }

        self.return_workspace(ws);
        if failed || reading_nlls.len() != cands.len() {
            return None;
        }
        let nll = if scoring.is_s0_default() {
            combine_reading_nlls(&reading_nlls)?
        } else {
            combine_reading_nlls_unclamped(&reading_nlls)?
        };
        // Context-only POS gate keeps single-candidate scoring monotonic across candidates.
        let raw_h_norm = want_entropy.then(|| combined_normalized_entropy(h_pos, None));
        let g_ent = entropy_gate(h_pos, None, scoring.entropy_gate_strength);
        Some((nll, g_ent, raw_h_norm))
    }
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
