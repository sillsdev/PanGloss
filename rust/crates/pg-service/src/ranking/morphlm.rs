//! Optional Enhancer Morph-LM (`MLM1`) loader and `CandidateScorer` wrapper (ADR 0038).

use std::sync::{Arc, Mutex};

use pg_featstruct::FeatureValue;
use pg_grammar::model::Grammar;
use pg_morphlm::{Backend, FormatError, ModelConfig, MorphLm, ReadingInput, Workspace};
use pg_parse::WordAnalysis;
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

/// Verified runtime handle for a loaded `PGMLM1` Enhancer Transformer and its reusable workspace pool.
pub struct MorphLmRuntime {
    model: Arc<MorphLm>,
    workspaces: Mutex<Vec<Workspace>>,
    // Indexed by morpheme id; empty until `with_lexicon`.
    morphemes: Vec<Morpheme>,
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
        })
    }

    /// Wraps an already-verified `MorphLm` model after checking bounded `Workspace` size.
    pub fn from_model(model: Arc<MorphLm>) -> Result<Self, FormatError> {
        let ws = allocate_checked_workspace(&model.config)?;
        Ok(Self {
            model,
            workspaces: Mutex::new(vec![ws]),
            morphemes: Vec::new(),
        })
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
    pub(crate) fn root_pos_id(&self, root_id: usize, pos_id: usize) -> usize {
        let id = match self.morphemes.get(root_id) {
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
            .map(|&(_, pos_id, root_id)| ReadingInput {
                root_id,
                pos_id,
                root_pos_id: self.root_pos_id(root_id, pos_id),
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
        let window = self.model.config.max_seq_len.min(len);
        let start = target_idx.saturating_sub(window / 2).min(len - window);
        let target = target_idx - start;
        let encoded: Vec<Vec<ContextReading>> = sentence_tokens[start..start + window]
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
        let inputs: Vec<Vec<ReadingInput<'_>>> = encoded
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
            .collect();
        let slices: Vec<&[ReadingInput<'_>]> = inputs.iter().map(Vec::as_slice).collect();
        let masked: Vec<bool> = (0..window).map(|t| t == target).collect();
        self.nll_after_pass(&slices, &masked, target, &valid)
    }

    // `(reading index, pos_id, root_id)` for each reading whose ids the model holds.
    fn valid_readings(&self, readings: &[WordAnalysis]) -> Vec<(usize, usize, usize)> {
        let cfg = &self.model.config;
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
                Some((index, pos_id, root_id))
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
            .map(|(index, pos_id, root_id)| ContextReading {
                root_id,
                pos_id,
                root_pos_id: self.root_pos_id(root_id, pos_id),
                affixes: self.affixes_of(&token.readings[index]),
            })
            .collect()
    }

    // Provisional `(morph, slot, ord)` encoding: `PGMLM1` v1 carries no affix id map.
    pub(crate) fn affixes_of(&self, reading: &WordAnalysis) -> Vec<Affix> {
        let cfg = &self.model.config;
        let Ok(root) = usize::try_from(reading.root_morpheme_index) else {
            return Vec::new();
        };
        let ids = &reading.morpheme_ids;
        let prefixes = ids.iter().take(root).rev().enumerate();
        let suffixes = ids.iter().skip(root + 1).enumerate();
        prefixes
            .map(|(dist, &id)| (id, 1 + dist.min(MAX_AFFIXES - 1)))
            .chain(suffixes.map(|(dist, &id)| (id, FIRST_SUFFIX_ORD + dist.min(MAX_AFFIXES - 1))))
            .filter_map(|(id, ord)| {
                let morph = id as usize;
                let slot = match self.morphemes.get(morph) {
                    Some(Morpheme::Root { .. }) => return None,
                    Some(&Morpheme::Affix { slot }) => slot,
                    None => UNSLOTTED,
                };
                (morph != 0 && morph < cfg.n_morph && slot < cfg.n_slot && ord < cfg.n_ord)
                    .then_some((morph, slot, ord))
            })
            .take(MAX_AFFIXES)
            .collect()
    }

    // Runs the backbone once, then scores every reading from the hidden vector at `target`.
    fn nll_after_pass(
        &self,
        tokens: &[&[ReadingInput<'_>]],
        masked: &[bool],
        target: usize,
        valid: &[(usize, usize, usize)],
    ) -> Option<f64> {
        let cfg = &self.model.config;
        let mut ws = {
            let mut pool = self
                .workspaces
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            pool.pop()
        }
        .or_else(|| allocate_checked_workspace(cfg).ok())?;

        self.model
            .forward_readings(tokens, masked, &mut ws, Backend::Auto);

        let mut total_nll = 0.0f64;
        // Condition `root_logits` once per distinct `pos_id` rather than `argmax(pos_logits)`.
        let mut failed = false;
        for (idx, &(_, pos_id, _)) in valid.iter().enumerate() {
            if valid[..idx].iter().any(|&(_, prev, _)| prev == pos_id) {
                continue;
            }
            self.model
                .forward_head_at(target, Some(pos_id), None, &mut ws, Backend::Auto);
            let Some(pos_nll) = logit_nll(&ws.pos_logits[..cfg.n_pos], pos_id) else {
                failed = true;
                break;
            };
            let root_logits = &ws.root_logits[..cfg.n_roots];
            let mut ok = true;
            for &(_, _, root_id) in valid.iter().skip(idx).filter(|&&(_, p, _)| p == pos_id) {
                let Some(root_nll) = logit_nll(root_logits, root_id) else {
                    ok = false;
                    break;
                };
                total_nll += pos_nll + root_nll;
            }
            if !ok {
                failed = true;
                break;
            }
        }

        let ws_bytes = cfg.try_workspace_bytes().unwrap_or(usize::MAX);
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
        if failed {
            return None;
        }
        let mean_nll = total_nll / (valid.len() as f64);
        mean_nll.is_finite().then_some(mean_nll.max(0.0))
    }
}

fn logit_nll(logits: &[f32], target: usize) -> Option<f64> {
    if target >= logits.len() {
        return None;
    }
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
    let nll = log_z - f64::from(logits[target]);
    nll.is_finite().then_some(nll.max(0.0))
}

/// Loads and verifies optional `MLM1` bytes; mismatches and corrupt payloads degrade to `None`.
pub(crate) fn load_verified_morphlm(
    bytes: &[u8],
    max_bytes: usize,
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
        Ok(runtime) => (
            Some(Arc::new(runtime.with_lexicon(grammar))),
            MorphLmReport {
                status: MorphLmStatus::Loaded,
                grammar_hash: Some(encode_hex_32(&expected_grammar)),
                vocab_hash: Some(encode_hex_32(&expected_vocab)),
                reason: None,
                message: None,
            },
        ),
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
