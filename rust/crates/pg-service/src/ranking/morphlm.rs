//! Optional Enhancer Morph-LM (`MLM1`) loader and `CandidateScorer` wrapper (ADR 0038).

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use pg_featstruct::FeatureValue;
use pg_grammar::model::{Grammar, MorphRuleDef, SynFeatureKind, TemplateSlotZone};
use pg_morphlm::{Backend, FormatError, ModelConfig, MorphLm, ReadingInput, Workspace};
use pg_parse::WordAnalysis;
use serde::Deserialize;
use sha2::{Digest, Sha256};

use super::scorer::{
    CachedSuggestFeatures, CandidateScorer, PredictFeatures, StemScorer, SuggestFeatures,
    SuggestScore, SuggestSearchPolicy,
};
use super::{MorphLmReport, MorphLmStatus, MorphLmToken, SignalStore, WeightedLinearScorer};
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

/// Converts a hex SHA-256 string (with optional `"sha256:"` prefix) into 32 raw bytes.
fn decode_hex_32(text: &str) -> Option<[u8; 32]> {
    let hex = text.strip_prefix("sha256:").unwrap_or(text);
    if hex.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    let bytes = hex.as_bytes();
    for (i, slot) in out.iter_mut().enumerate() {
        let hi = hex_nibble(bytes[2 * i])?;
        let lo = hex_nibble(bytes[2 * i + 1])?;
        *slot = (hi << 4) | lo;
    }
    Some(out)
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn encode_hex_32(bytes: &[u8; 32]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Derives the 32-byte `grammar_hash` for `PGMLM1` from `semantic_hash` (raw hex when 64 chars, else SHA-256).
pub fn morphlm_grammar_hash(semantic_hash: &str) -> [u8; 32] {
    decode_hex_32(semantic_hash).unwrap_or_else(|| {
        let digest = Sha256::digest(semantic_hash.as_bytes());
        let mut out = [0u8; 32];
        out.copy_from_slice(&digest);
        out
    })
}

/// Derives the 32-byte `vocab_hash` bound into `PGMLM1` headers from `inventory_digest_of(grammar)`.
pub fn morphlm_vocab_hash(grammar: &Grammar) -> Result<[u8; 32], String> {
    let digest = crate::morpheme_stats::inventory_digest_of(grammar)?;
    decode_hex_32(&digest)
        .ok_or_else(|| format!("inventory digest is not a valid SHA-256 hex string: {digest:?}"))
}

/// Validates a `PGMLM1` archive against `semantic_hash` (`Snapshot::grammar_hash()`) and `grammar`.
pub fn verify_morphlm_bytes(
    bytes: &[u8],
    semantic_hash: &str,
    grammar: &Grammar,
) -> Result<(), String> {
    let expected_grammar = morphlm_grammar_hash(semantic_hash);
    let expected_vocab = morphlm_vocab_hash(grammar)?;
    match MorphLmRuntime::from_bytes_verified(bytes, &expected_grammar, &expected_vocab) {
        Ok(_) => Ok(()),
        Err(FormatError::StampMismatch {
            field: "grammar_hash",
            expected,
            got,
        }) => Err(format!(
            "MLM1 grammar_hash mismatch: expected {}, got {} (PGMLM1 binds to Snapshot::grammar_hash() / semanticHash, not `pangloss import --digest`)",
            encode_hex_32(&expected),
            encode_hex_32(&got)
        )),
        Err(FormatError::StampMismatch {
            field,
            expected,
            got,
        }) => Err(format!(
            "MLM1 {field} mismatch: expected {}, got {}",
            encode_hex_32(&expected),
            encode_hex_32(&got)
        )),
        Err(err) => Err(format!("invalid PGMLM1 archive: {err}")),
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

    /// Scores one candidate's readings via `-ln P(pos) - ln P(root | pos)` (`None` if empty, OOB, or non-finite).
    pub fn score_readings_nll(&self, readings: &[WordAnalysis]) -> Option<f64> {
        let valid = self.valid_readings(readings);
        if valid.is_empty() {
            return None;
        }
        let q = 1.0f32 / (valid.len() as f32);
        let inputs: Vec<ReadingInput<'_>> = valid
            .iter()
            .map(|&(_, pos_id, root_id, root_pos_id)| ReadingInput {
                root_id,
                pos_id,
                root_pos_id,
                affixes: &[],
                weight: q,
            })
            .collect();
        // Single-token unmasked pass evaluates the candidate without surrounding sentence context.
        self.nll_after_pass(&[&inputs], &[false], 0, &valid)
    }

    /// Scores one candidate's readings as a masked cloze at `target_idx` of the sentence (`None` also if `target_idx` is outside it).
    pub fn score_readings_nll_ctx(
        &self,
        sentence_tokens: &[MorphLmToken<'_>],
        target_idx: usize,
        readings: &[WordAnalysis],
    ) -> Option<f64> {
        let len = sentence_tokens.len();
        if target_idx >= len {
            return None;
        }
        let valid = self.valid_readings(readings);
        if valid.is_empty() {
            return None;
        }
        let (encoded, masked, target) = self.encode_context_window(sentence_tokens, target_idx);
        let inputs = build_reading_inputs(&encoded);
        let slices: Vec<&[ReadingInput<'_>]> = inputs.iter().map(Vec::as_slice).collect();
        self.nll_after_pass(&slices, &masked, target, &valid)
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
        let per_cand_valid: Vec<Vec<(usize, usize, usize, usize)>> = candidates
            .iter()
            .map(|readings| self.valid_readings(readings))
            .collect();
        if per_cand_valid.iter().all(Vec::is_empty) {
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
        let mut offsets = Vec::with_capacity(per_cand_valid.len() + 1);
        offsets.push(0usize);
        for valid in &per_cand_valid {
            push_distinct_pos(&mut distinct_pos, valid, cfg.n_pos);
            offsets.push(offsets.last().copied().unwrap_or(0) + valid.len());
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
                for (ci, valid) in per_cand_valid.iter().enumerate() {
                    let base = offsets[ci];
                    for (ri, &(_, p, root_id, _)) in valid.iter().enumerate() {
                        if p != pos_id {
                            continue;
                        }
                        if let Some(root_nll) =
                            logit_nll_from_log_z(root_logits, root_log_z, root_id)
                        {
                            let sum = pos_nll + root_nll;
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
                if vals.is_empty() {
                    return None;
                }
                let mut total = 0.0f64;
                for v in vals {
                    total += (*v)?;
                }
                let mean = total / (vals.len() as f64);
                mean.is_finite().then_some(mean.max(0.0))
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
        valid: &[(usize, usize, usize, usize)],
    ) -> Option<f64> {
        if valid.is_empty() {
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

        let mut total_nll = 0.0f64;
        let mut scored = 0usize;
        if let &[(_, pos_id, root_id, _)] = valid {
            if pos_id < cfg.n_pos {
                self.visit_root_logits_for_pos(
                    &state.hidden,
                    pos_logits,
                    pos_log_z,
                    &[pos_id],
                    &mut ws,
                    |_, entry| {
                        let Some((pos_nll, root_logits, root_log_z)) = entry else {
                            return false;
                        };
                        let Some(root_nll) = logit_nll_from_log_z(root_logits, root_log_z, root_id)
                        else {
                            return false;
                        };
                        total_nll += pos_nll + root_nll;
                        scored = 1;
                        true
                    },
                );
            }
        } else {
            let mut distinct_pos = Vec::new();
            push_distinct_pos(&mut distinct_pos, valid, cfg.n_pos);
            // Condition `root_logits` once per distinct `pos_id` rather than `argmax(pos_logits)`.
            self.visit_root_logits_for_pos(
                &state.hidden,
                pos_logits,
                pos_log_z,
                &distinct_pos,
                &mut ws,
                |pos_id, entry| {
                    let Some((pos_nll, root_logits, root_log_z)) = entry else {
                        return false;
                    };
                    for &(_, p, root_id, _) in valid {
                        if p != pos_id {
                            continue;
                        }
                        let Some(root_nll) = logit_nll_from_log_z(root_logits, root_log_z, root_id)
                        else {
                            return false;
                        };
                        total_nll += pos_nll + root_nll;
                        scored += 1;
                    }
                    true
                },
            );
        }

        self.return_workspace(ws);
        if scored != valid.len() {
            return None;
        }
        let mean_nll = total_nll / (valid.len() as f64);
        mean_nll.is_finite().then_some(mean_nll.max(0.0))
    }
}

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
            readings_by_idx
                .get(idx)
                .is_some_and(|r| !r.is_empty())
                .then_some(idx)
        })
        .collect();
    if eligible.is_empty() || deadline_or_cancelled(bounds) {
        return false;
    }
    let reading_slices: Vec<&[WordAnalysis]> =
        eligible.iter().map(|&idx| readings_by_idx[idx]).collect();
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
    let mut any_scored = false;
    for (idx, nll) in eligible.into_iter().zip(nlls) {
        let Some(nll) = nll else { continue };
        any_scored = true;
        let lm_penalty = (nll * lm_units_per_nat * (UNIT as f64))
            .round()
            .min(f64::from(u32::MAX)) as u64;
        if lm_penalty == 0 {
            continue;
        }
        let s = &mut suggestions[idx];
        let total_penalty = s.penalty_units.saturating_add(lm_penalty);
        let rescored = base.rerank_cached_with_penalty(
            &CachedSuggestFeatures {
                word: &s.word,
                kind: s.kind,
                edits: s.edits,
                base_cost_units: s.base_cost_units,
                script_swapped: !s.changes.is_empty(),
                from_grammar: s.from_grammar,
                readings: readings_by_idx[idx],
            },
            total_penalty,
            signals,
        );
        s.cost_units = rescored.cost_units;
        s.penalty_units = rescored.penalty_units;
    }
    if any_scored {
        base.sort_suggest(suggestions);
    }
    any_scored
}

/// Loads and verifies optional `MLM1` bytes (without `MLV1`); mismatches and corrupt payloads degrade to `None`.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn load_verified_morphlm(
    bytes: &[u8],
    max_bytes: usize,
    semantic_hash: &str,
    grammar: &Grammar,
) -> (Option<Arc<MorphLmRuntime>>, MorphLmReport) {
    load_verified_morphlm_with_vocab(bytes, max_bytes, None, 0, semantic_hash, grammar)
}

/// Loads and verifies optional `MLM1` and optional `MLV1` bytes; mismatches and corrupt payloads degrade to `None`.
pub(crate) fn load_verified_morphlm_with_vocab(
    bytes: &[u8],
    max_bytes: usize,
    vocab_bytes: Option<&[u8]>,
    max_vocab_bytes: usize,
    semantic_hash: &str,
    grammar: &Grammar,
) -> (Option<Arc<MorphLmRuntime>>, MorphLmReport) {
    let expected_grammar = morphlm_grammar_hash(semantic_hash);
    if bytes.len() > max_bytes {
        return (
            None,
            MorphLmReport {
                status: MorphLmStatus::Ignored,
                grammar_hash: Some(encode_hex_32(&expected_grammar)),
                vocab_hash: None,
                reason: Some("too_large".to_string()),
                message: Some(format!(
                    "MLM1 payload length {} exceeds limit of {max_bytes} byte(s)",
                    bytes.len()
                )),
            },
        );
    }
    let vocab = match vocab_bytes {
        None => None,
        Some(vb) if vb.len() > max_vocab_bytes => {
            return (
                None,
                MorphLmReport {
                    status: MorphLmStatus::Ignored,
                    grammar_hash: Some(encode_hex_32(&expected_grammar)),
                    vocab_hash: None,
                    reason: Some("vocab_too_large".to_string()),
                    message: Some(format!(
                        "MLV1 payload length {} exceeds limit of {max_vocab_bytes} byte(s)",
                        vb.len()
                    )),
                },
            );
        }
        Some(vb) => match MorphLmVocab::from_json_bytes(vb) {
            Ok(v) => Some(v),
            Err(err) => {
                return (
                    None,
                    MorphLmReport {
                        status: MorphLmStatus::Ignored,
                        grammar_hash: Some(encode_hex_32(&expected_grammar)),
                        vocab_hash: None,
                        reason: Some("vocab_format".to_string()),
                        message: Some(err),
                    },
                );
            }
        },
    };
    let expected_vocab = match morphlm_vocab_hash(grammar) {
        Ok(hash) => hash,
        Err(err) => {
            return (
                None,
                MorphLmReport {
                    status: MorphLmStatus::Ignored,
                    grammar_hash: Some(encode_hex_32(&expected_grammar)),
                    vocab_hash: None,
                    reason: Some("vocab_hash_unavailable".to_string()),
                    message: Some(err),
                },
            );
        }
    };
    match MorphLmRuntime::from_bytes_verified(bytes, &expected_grammar, &expected_vocab) {
        Ok(runtime) => {
            let runtime = match vocab.as_ref() {
                Some(v) => runtime.with_lexicon(grammar).with_vocab(grammar, v),
                None => runtime.with_lexicon(grammar),
            };
            (
                Some(Arc::new(runtime)),
                MorphLmReport {
                    status: MorphLmStatus::Loaded,
                    grammar_hash: Some(encode_hex_32(&expected_grammar)),
                    vocab_hash: Some(encode_hex_32(&expected_vocab)),
                    reason: None,
                    message: None,
                },
            )
        }
        Err(FormatError::StampMismatch {
            field,
            expected,
            got,
        }) => (
            None,
            MorphLmReport {
                status: MorphLmStatus::Mismatch,
                grammar_hash: Some(encode_hex_32(&if field == "grammar_hash" {
                    got
                } else {
                    expected_grammar
                })),
                vocab_hash: Some(encode_hex_32(&if field == "vocab_hash" {
                    got
                } else {
                    expected_vocab
                })),
                reason: Some(field.to_string()),
                message: Some(format!(
                    "MLM1 {field} mismatch: expected {}, got {}",
                    encode_hex_32(&expected),
                    encode_hex_32(&got)
                )),
            },
        ),
        Err(err) => (
            None,
            MorphLmReport {
                status: MorphLmStatus::Ignored,
                grammar_hash: Some(encode_hex_32(&expected_grammar)),
                vocab_hash: Some(encode_hex_32(&expected_vocab)),
                reason: Some("format".to_string()),
                message: Some(err.to_string()),
            },
        ),
    }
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
        (nll * self.lm_units_per_nat * (UNIT as f64))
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
        if self.lm_units_per_nat > 0.0 {
            f64::INFINITY
        } else {
            self.base.max_prior_bonus(signals)
        }
    }

    fn max_frequency_swing(&self, signals: &SignalStore<'_>) -> f64 {
        if self.lm_units_per_nat > 0.0 {
            f64::INFINITY
        } else {
            self.base.max_frequency_swing(signals)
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
        let total_penalty = base_score.penalty_units.saturating_add(lm_penalty);
        SuggestScore {
            log_prob: base_score.log_prob,
            ..self
                .base
                .rescore_suggest_with_penalty(features, total_penalty, signals)
        }
    }

    fn rescore_suggest_with_penalty(
        &self,
        features: &SuggestFeatures<'_>,
        penalty_units: u64,
        signals: &SignalStore<'_>,
    ) -> SuggestScore {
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
        let total_penalty = base_score.penalty_units.saturating_add(lm_penalty);
        SuggestScore {
            log_prob: base_score.log_prob,
            ..self
                .base
                .rerank_cached_with_penalty(cached, total_penalty, signals)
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
