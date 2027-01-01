//! Pure-Rust ADR 0003 fine-tuning core for collapsed `TargetC43` models (zero-count freeze, frequency-adaptive L2 anchor, unseen `root_bias` calibration, anchored AdamW).

mod eval;
mod model;
mod ops;
mod params;

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::pgbase1::{CollapseError, CollapsedTargetModel};

pub use eval::eval_loss;
pub use model::TrainableTargetModel;
use ops::ShuffleRng;
pub use params::{LayerParams, TargetParams};

/// Errors returned while validating inputs or running ADR 0003 fine-tuning.
#[derive(Debug, Error)]
pub enum FinetuneError {
    #[error(transparent)]
    Collapse(#[from] CollapseError),
    #[error("PGMLM1 format error: {0}")]
    PgMlm1(#[from] pg_morphlm::FormatError),
    #[error("missing required tensor for fine-tuning: {0}")]
    MissingTensor(String),
    #[error("invalid fine-tune configuration: {0}")]
    InvalidConfig(String),
    #[error("invalid training sequence: {0}")]
    InvalidSequence(String),
    #[error("non-finite loss or gradient at step {step}: {detail}")]
    NonFinite { step: usize, detail: String },
}

/// Learning-rate decay schedule applied after optional linear warmup.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LrSchedule {
    Constant,
    Cosine,
}

/// Hyperparameters for ADR 0003 anchored target-language fine-tuning.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct FinetuneConfig {
    pub epochs: usize,
    pub batch_size: usize,
    pub lr: f32,
    pub backbone_lr: Option<f32>,
    pub warmup_steps: usize,
    pub schedule: LrSchedule,
    pub weight_decay: f32,
    pub beta1: f32,
    pub beta2: f32,
    pub adam_eps: f32,
    pub grad_clip: f32,
    pub seed: u64,
    pub freeze_unseen: bool,
    pub calibrate_unseen_bias: bool,
    pub root_anchor_lambda: f32,
    pub root_anchor_tau: f32,
    pub morph_anchor_weight: f32,
    pub n_special_roots: usize,
    pub n_special_morphs: usize,
    pub pos_loss_weight: f32,
    pub root_loss_weight: f32,
    pub excl_loss_weight: f32,
    pub rep_loss_weight: f32,
    /// Optional validation evaluation cadence in optimizer steps (`None` = end of each epoch).
    pub eval_every_steps: Option<usize>,
    /// Optional early-stopping patience counted in consecutive non-improving dev evaluations.
    pub early_stop_patience: Option<usize>,
    /// Minimum dev-loss drop required to reset patience and replace the best checkpoint.
    pub min_delta: f32,
    /// Shuffle training sequence order deterministically at the start of each epoch.
    pub shuffle_epochs: bool,
}

impl Default for FinetuneConfig {
    fn default() -> Self {
        Self {
            epochs: 5,
            batch_size: 4,
            lr: 1e-3,
            backbone_lr: None,
            warmup_steps: 0,
            schedule: LrSchedule::Cosine,
            weight_decay: 0.01,
            beta1: 0.9,
            beta2: 0.999,
            adam_eps: 1e-8,
            grad_clip: 1.0,
            seed: 0,
            freeze_unseen: true,
            calibrate_unseen_bias: true,
            root_anchor_lambda: 0.1,
            root_anchor_tau: 5.0,
            morph_anchor_weight: 0.1,
            // Matches PanGloss-transformer `SPECIAL_TOKS` (`<PAD>, <UNK>, <MASK>, <UNPARSED>, <BOS>, <EOS>`).
            n_special_roots: 6,
            n_special_morphs: 2,
            pos_loss_weight: 1.0,
            root_loss_weight: 1.0,
            excl_loss_weight: 1.0,
            rep_loss_weight: 1.0,
            eval_every_steps: None,
            early_stop_patience: None,
            min_delta: 0.0,
            shuffle_epochs: true,
        }
    }
}

impl FinetuneConfig {
    /// Validate all hyperparameters before training begins.
    pub fn validate(&self) -> Result<(), FinetuneError> {
        if self.epochs == 0 {
            return Err(FinetuneError::InvalidConfig(
                "epochs must be >= 1".to_owned(),
            ));
        }
        if self.batch_size == 0 {
            return Err(FinetuneError::InvalidConfig(
                "batch_size must be >= 1".to_owned(),
            ));
        }
        if !self.lr.is_finite() || self.lr <= 0.0 {
            return Err(FinetuneError::InvalidConfig(format!(
                "lr={} must be finite and > 0",
                self.lr
            )));
        }
        if let Some(blr) = self.backbone_lr {
            if !blr.is_finite() || blr <= 0.0 {
                return Err(FinetuneError::InvalidConfig(format!(
                    "backbone_lr={blr} must be finite and > 0"
                )));
            }
        }
        if !self.weight_decay.is_finite() || self.weight_decay < 0.0 {
            return Err(FinetuneError::InvalidConfig(format!(
                "weight_decay={} must be finite and >= 0",
                self.weight_decay
            )));
        }
        if !self.root_anchor_lambda.is_finite() || self.root_anchor_lambda < 0.0 {
            return Err(FinetuneError::InvalidConfig(format!(
                "root_anchor_lambda={} must be finite and >= 0",
                self.root_anchor_lambda
            )));
        }
        if !self.root_anchor_tau.is_finite() || self.root_anchor_tau <= 0.0 {
            return Err(FinetuneError::InvalidConfig(format!(
                "root_anchor_tau={} must be finite and > 0",
                self.root_anchor_tau
            )));
        }
        if !self.morph_anchor_weight.is_finite() || self.morph_anchor_weight < 0.0 {
            return Err(FinetuneError::InvalidConfig(format!(
                "morph_anchor_weight={} must be finite and >= 0",
                self.morph_anchor_weight
            )));
        }
        if !self.grad_clip.is_finite() || self.grad_clip < 0.0 {
            return Err(FinetuneError::InvalidConfig(format!(
                "grad_clip={} must be finite and >= 0",
                self.grad_clip
            )));
        }
        if !self.beta1.is_finite() || !(0.0..1.0).contains(&self.beta1) {
            return Err(FinetuneError::InvalidConfig(format!(
                "beta1={} must be in [0, 1)",
                self.beta1
            )));
        }
        if !self.beta2.is_finite() || !(0.0..1.0).contains(&self.beta2) {
            return Err(FinetuneError::InvalidConfig(format!(
                "beta2={} must be in [0, 1)",
                self.beta2
            )));
        }
        if !self.adam_eps.is_finite() || self.adam_eps <= 0.0 {
            return Err(FinetuneError::InvalidConfig(format!(
                "adam_eps={} must be finite and > 0",
                self.adam_eps
            )));
        }
        for (name, w) in [
            ("pos_loss_weight", self.pos_loss_weight),
            ("root_loss_weight", self.root_loss_weight),
            ("excl_loss_weight", self.excl_loss_weight),
            ("rep_loss_weight", self.rep_loss_weight),
        ] {
            if !w.is_finite() || w < 0.0 {
                return Err(FinetuneError::InvalidConfig(format!(
                    "{name}={w} must be finite and >= 0"
                )));
            }
        }
        if self.pos_loss_weight == 0.0
            && self.root_loss_weight == 0.0
            && self.excl_loss_weight == 0.0
            && self.rep_loss_weight == 0.0
        {
            return Err(FinetuneError::InvalidConfig(
                "at least one loss weight must be > 0".to_owned(),
            ));
        }
        if self.eval_every_steps == Some(0) {
            return Err(FinetuneError::InvalidConfig(
                "eval_every_steps must be >= 1 when set".to_owned(),
            ));
        }
        if self.early_stop_patience == Some(0) {
            return Err(FinetuneError::InvalidConfig(
                "early_stop_patience must be >= 1 when set".to_owned(),
            ));
        }
        if !self.min_delta.is_finite() || self.min_delta < 0.0 {
            return Err(FinetuneError::InvalidConfig(format!(
                "min_delta={} must be finite and >= 0",
                self.min_delta
            )));
        }
        Ok(())
    }
}

/// One tokenized morphological word reading inside a `TargetSequence`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TargetToken {
    pub root_id: usize,
    pub pos_id: usize,
    pub root_pos_id: usize,
    /// `(morph_id, slot_id, ord_id)` affix tuples (`morph_id == 0` entries ignored).
    #[serde(default)]
    pub affixes: Vec<(usize, usize, usize)>,
    /// Relative target index in each exclusive slot slice (`0` = absent).
    #[serde(default)]
    pub excl_targets: Vec<usize>,
    /// Active repeatable affix indices into `0..n_rep`.
    #[serde(default)]
    pub rep_targets: Vec<usize>,
    /// When `true`, input is replaced by `emb.mask` and this token contributes to the training loss.
    #[serde(default)]
    pub masked: bool,
}

/// One training sequence for pure-Rust ADR 0003 fine-tuning.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TargetSequence {
    pub tokens: Vec<TargetToken>,
}

/// Per-optimizer-step training diagnostics.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct StepMetrics {
    pub step: usize,
    pub epoch: usize,
    pub lr: f32,
    pub total_loss: f32,
    pub task_loss: f32,
    pub anchor_loss: f32,
    pub grad_norm: f32,
}

/// Per-head and total validation losses returned by `eval_loss`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct EvalMetrics {
    pub total_loss: f32,
    pub task_loss: f32,
    pub anchor_loss: f32,
    pub pos_loss: f32,
    pub root_loss: f32,
    pub excl_loss: f32,
    pub rep_loss: f32,
    pub n_masked_tokens: usize,
}

/// One validation evaluation recorded during `train_finetune_with_dev`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct EvalSnapshot {
    pub step: usize,
    pub epoch: usize,
    pub metrics: EvalMetrics,
}

/// Summary returned by `train_finetune` / `train_finetune_with_dev`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FinetuneResult {
    pub steps: Vec<StepMetrics>,
    pub initial_loss: f32,
    pub final_loss: f32,
    pub frozen_roots: usize,
    pub frozen_morphs: usize,
    pub unseen_root_bias: f32,
    pub best_step: Option<usize>,
    pub best_dev_loss: Option<f32>,
    pub stopped_early: bool,
    pub dev_history: Vec<EvalSnapshot>,
}

/// Alias for the structured report returned by `train_finetune_with_dev`.
pub type FinetuneReport = FinetuneResult;

/// Compute frequency-adaptive L2 anchor weights `lambda / (1 + c / tau)` on non-special seen roots (`ADR 0003`).
pub fn build_root_anchor_weights(
    root_counts: &[u64],
    anchor_lambda: f32,
    anchor_tau: f32,
    n_special: usize,
) -> Result<Vec<f32>, FinetuneError> {
    if !anchor_lambda.is_finite() || anchor_lambda < 0.0 {
        return Err(FinetuneError::InvalidConfig(format!(
            "root_anchor_lambda={anchor_lambda} must be finite and >= 0"
        )));
    }
    if !anchor_tau.is_finite() || anchor_tau <= 0.0 {
        return Err(FinetuneError::InvalidConfig(format!(
            "root_anchor_tau={anchor_tau} must be finite and > 0"
        )));
    }
    let mut w = vec![0.0f32; root_counts.len()];
    if anchor_lambda == 0.0 {
        return Ok(w);
    }
    for (i, &c) in root_counts.iter().enumerate() {
        if i < n_special || c == 0 {
            continue;
        }
        w[i] = anchor_lambda / (1.0 + (c as f32) / anchor_tau);
    }
    Ok(w)
}

/// Compute frequency-adaptive L2 anchor weights `weight / (1 + c_m)` on non-special seen feature-seeded morphs (`ADR 0003`).
pub fn build_morph_anchor_weights(
    morph_counts: &[u64],
    anchor_weight: f32,
    feature_seeded_mask: Option<&[bool]>,
    n_special: usize,
) -> Result<Vec<f32>, FinetuneError> {
    if !anchor_weight.is_finite() || anchor_weight < 0.0 {
        return Err(FinetuneError::InvalidConfig(format!(
            "morph_anchor_weight={anchor_weight} must be finite and >= 0"
        )));
    }
    if let Some(mask) = feature_seeded_mask {
        if mask.len() != morph_counts.len() {
            return Err(FinetuneError::InvalidConfig(format!(
                "feature_seeded_mask length {} != morph_counts length {}",
                mask.len(),
                morph_counts.len()
            )));
        }
    }
    let mut w = vec![0.0f32; morph_counts.len()];
    if anchor_weight == 0.0 {
        return Ok(w);
    }
    for (i, &c) in morph_counts.iter().enumerate() {
        if i < n_special || c == 0 {
            continue;
        }
        if let Some(mask) = feature_seeded_mask {
            if !mask[i] {
                continue;
            }
        }
        w[i] = anchor_weight / (1.0 + c as f32);
    }
    Ok(w)
}

/// Count root and morph occurrences across training sequences (used for zero-count freezing and adaptive anchoring).
pub fn compute_corpus_counts(
    sequences: &[TargetSequence],
    n_roots: usize,
    n_morph: usize,
) -> (Vec<u64>, Vec<u64>) {
    let mut root_counts = vec![0u64; n_roots];
    let mut morph_counts = vec![0u64; n_morph];
    for seq in sequences {
        for tok in &seq.tokens {
            if tok.root_id < n_roots {
                root_counts[tok.root_id] += 1;
            }
            for &(m, _, _) in &tok.affixes {
                if m > 0 && m < n_morph {
                    morph_counts[m] += 1;
                }
            }
        }
    }
    (root_counts, morph_counts)
}

/// Set non-special unseen `root_bias[r] = median(root_bias[seen])` and return the applied value (`ADR 0003`).
pub fn calibrate_unseen_root_bias(
    model: &mut TrainableTargetModel,
    root_counts: &[u64],
    n_special: usize,
) -> Result<f32, FinetuneError> {
    if root_counts.len() != model.params.head_root_b.len() {
        return Err(FinetuneError::InvalidConfig(format!(
            "root_counts length {} != head_root_b length {}",
            root_counts.len(),
            model.params.head_root_b.len()
        )));
    }
    let mut seen_vals: Vec<f32> = root_counts
        .iter()
        .enumerate()
        .filter(|&(i, &c)| i >= n_special && c > 0)
        .map(|(i, _)| model.params.head_root_b[i])
        .collect();
    if seen_vals.is_empty() {
        return Ok(0.0);
    }
    seen_vals.sort_by(|a, b| a.total_cmp(b));
    let mid = seen_vals.len() / 2;
    let med = if seen_vals.len() % 2 == 1 {
        seen_vals[mid]
    } else {
        0.5 * (seen_vals[mid - 1] + seen_vals[mid])
    };
    let mut updated_any = false;
    for (i, &c) in root_counts.iter().enumerate() {
        if i >= n_special && c == 0 {
            model.params.head_root_b[i] = med;
            updated_any = true;
        }
    }
    Ok(if updated_any { med } else { 0.0 })
}

/// Validate every sequence index and target length against model dimensions and `excl_slices`.
pub fn validate_sequences(
    model: &TrainableTargetModel,
    sequences: &[TargetSequence],
) -> Result<(), FinetuneError> {
    validate_sequences_labeled(model, sequences, "training corpus")
}

fn validate_sequences_labeled(
    model: &TrainableTargetModel,
    sequences: &[TargetSequence],
    label: &str,
) -> Result<(), FinetuneError> {
    if sequences.is_empty() {
        return Err(FinetuneError::InvalidSequence(format!(
            "{label} must be non-empty"
        )));
    }
    let c = &model.config;
    let mut total_masked = 0usize;
    for (si, seq) in sequences.iter().enumerate() {
        if seq.tokens.len() > c.max_seq_len {
            return Err(FinetuneError::InvalidSequence(format!(
                "sequence {si} length {} exceeds max_seq_len {}",
                seq.tokens.len(),
                c.max_seq_len
            )));
        }
        for (ti, tok) in seq.tokens.iter().enumerate() {
            if tok.masked {
                total_masked += 1;
            }
            if tok.root_id >= c.n_roots {
                return Err(FinetuneError::InvalidSequence(format!(
                    "seq {si} tok {ti}: root_id {} >= n_roots {}",
                    tok.root_id, c.n_roots
                )));
            }
            if tok.pos_id >= c.n_pos {
                return Err(FinetuneError::InvalidSequence(format!(
                    "seq {si} tok {ti}: pos_id {} >= n_pos {}",
                    tok.pos_id, c.n_pos
                )));
            }
            if tok.root_pos_id >= c.n_root_pos {
                return Err(FinetuneError::InvalidSequence(format!(
                    "seq {si} tok {ti}: root_pos_id {} >= n_root_pos {}",
                    tok.root_pos_id, c.n_root_pos
                )));
            }
            for &(m, s, o) in &tok.affixes {
                if m == 0 {
                    continue;
                }
                if m >= c.n_morph || s >= c.n_slot || o >= c.n_ord {
                    return Err(FinetuneError::InvalidSequence(format!(
                        "seq {si} tok {ti}: affix ({m},{s},{o}) out of bounds ({},{},{})",
                        c.n_morph, c.n_slot, c.n_ord
                    )));
                }
            }
            if tok.masked {
                if !model.excl_slices.is_empty() {
                    if tok.excl_targets.len() != model.excl_slices.len() {
                        return Err(FinetuneError::InvalidSequence(format!(
                            "seq {si} tok {ti}: excl_targets len {} != excl_slices len {}",
                            tok.excl_targets.len(),
                            model.excl_slices.len()
                        )));
                    }
                    for (k, (&rel, &(start, end))) in tok
                        .excl_targets
                        .iter()
                        .zip(model.excl_slices.iter())
                        .enumerate()
                    {
                        if rel >= end - start {
                            return Err(FinetuneError::InvalidSequence(format!(
                                "seq {si} tok {ti}: excl_targets[{k}]={rel} >= slot len {}",
                                end - start
                            )));
                        }
                    }
                }
                for &rj in &tok.rep_targets {
                    if rj >= c.n_rep {
                        return Err(FinetuneError::InvalidSequence(format!(
                            "seq {si} tok {ti}: rep target {rj} >= n_rep {}",
                            c.n_rep
                        )));
                    }
                }
            }
        }
    }
    if total_masked == 0 {
        return Err(FinetuneError::InvalidSequence(format!(
            "{label} must contain at least one masked token"
        )));
    }
    Ok(())
}

/// Run deterministic ADR 0003 fine-tuning over `sequences` without a dev split.
pub fn train_finetune(
    collapsed: &CollapsedTargetModel,
    excl_slices: Vec<(usize, usize)>,
    sequences: &[TargetSequence],
    feature_seeded_morphs: Option<&[bool]>,
    cfg: &FinetuneConfig,
) -> Result<(CollapsedTargetModel, FinetuneResult), FinetuneError> {
    train_finetune_with_dev(
        collapsed,
        excl_slices,
        sequences,
        None,
        feature_seeded_morphs,
        cfg,
    )
}

/// Run deterministic ADR 0003 fine-tuning with optional dev-split evaluation, best-checkpoint restore, and early stopping.
pub fn train_finetune_with_dev(
    collapsed: &CollapsedTargetModel,
    excl_slices: Vec<(usize, usize)>,
    sequences: &[TargetSequence],
    dev_sequences: Option<&[TargetSequence]>,
    feature_seeded_morphs: Option<&[bool]>,
    cfg: &FinetuneConfig,
) -> Result<(CollapsedTargetModel, FinetuneReport), FinetuneError> {
    cfg.validate()?;
    let mut model = TrainableTargetModel::from_collapsed(collapsed, excl_slices)?;
    validate_sequences_labeled(&model, sequences, "training corpus")?;
    if let Some(dev) = dev_sequences {
        validate_sequences_labeled(&model, dev, "dev split")?;
    }

    let (root_counts, morph_counts) =
        compute_corpus_counts(sequences, model.config.n_roots, model.config.n_morph);
    let root_anchor_w = build_root_anchor_weights(
        &root_counts,
        cfg.root_anchor_lambda,
        cfg.root_anchor_tau,
        cfg.n_special_roots,
    )?;
    let morph_anchor_w = build_morph_anchor_weights(
        &morph_counts,
        cfg.morph_anchor_weight,
        feature_seeded_morphs,
        cfg.n_special_morphs,
    )?;

    let frozen_roots: Vec<bool> = root_counts
        .iter()
        .enumerate()
        .map(|(i, &c)| i < cfg.n_special_roots || c == 0)
        .collect();
    let frozen_morphs: Vec<bool> = morph_counts
        .iter()
        .enumerate()
        .map(|(i, &c)| i < cfg.n_special_morphs || c == 0)
        .collect();

    let n_frozen_roots = if cfg.freeze_unseen {
        frozen_roots.iter().filter(|&&b| b).count()
    } else {
        0
    };
    let n_frozen_morphs = if cfg.freeze_unseen {
        frozen_morphs.iter().filter(|&&b| b).count()
    } else {
        0
    };

    let steps_per_epoch = sequences.len().div_ceil(cfg.batch_size);
    let total_steps = cfg.epochs * steps_per_epoch;
    let base_backbone_lr = cfg.backbone_lr.unwrap_or(cfg.lr);

    let mut rng = ShuffleRng::new(cfg.seed);
    let mut order: Vec<usize> = (0..sequences.len()).collect();
    let mut steps = Vec::with_capacity(total_steps);
    let mut dev_history = Vec::new();
    let mut best_params: Option<TargetParams> = None;
    let mut best_step: Option<usize> = None;
    let mut best_dev_loss: Option<f32> = None;
    let mut no_improve = 0usize;
    let mut stopped_early = false;
    let mut global_step = 0usize;

    // Record step-0 validation baseline so overfitting from step 1 restores the collapsed anchor.
    if let Some(dev) = dev_sequences {
        let m = eval::eval_loss(&model, dev, cfg)?;
        if !m.total_loss.is_finite() {
            return Err(FinetuneError::NonFinite {
                step: 0,
                detail: format!("dev total_loss={}", m.total_loss),
            });
        }
        best_dev_loss = Some(m.total_loss);
        best_step = Some(0);
        best_params = Some(model.params.clone());
        dev_history.push(EvalSnapshot {
            step: 0,
            epoch: 0,
            metrics: m,
        });
    }

    'outer: for epoch in 0..cfg.epochs {
        if cfg.shuffle_epochs {
            rng.shuffle(&mut order);
        }
        let chunks: Vec<&[usize]> = order.chunks(cfg.batch_size).collect();
        for (ci, chunk) in chunks.iter().enumerate() {
            let batch: Vec<&TargetSequence> = chunk.iter().map(|&idx| &sequences[idx]).collect();
            let batch_masked: usize = batch
                .iter()
                .map(|s| s.tokens.iter().filter(|t| t.masked).count())
                .sum();
            let did_step = batch_masked > 0;
            if did_step {
                let (total_loss, task_loss, anchor_loss) = model.forward_backward_batch(
                    &batch,
                    cfg,
                    &root_anchor_w,
                    &morph_anchor_w,
                    true,
                )?;
                if !total_loss.is_finite() || !task_loss.is_finite() || !anchor_loss.is_finite() {
                    return Err(FinetuneError::NonFinite {
                        step: global_step,
                        detail: format!("total={total_loss} task={task_loss} anchor={anchor_loss}"),
                    });
                }

                let lr_mult =
                    schedule_multiplier(global_step, total_steps, cfg.warmup_steps, cfg.schedule);
                let step_lr = cfg.lr * lr_mult;
                let step_blr = base_backbone_lr * lr_mult;
                let grad_norm =
                    model.adamw_step(cfg, step_lr, step_blr, &frozen_roots, &frozen_morphs);
                if !grad_norm.is_finite() {
                    return Err(FinetuneError::NonFinite {
                        step: global_step,
                        detail: format!("grad_norm={grad_norm}"),
                    });
                }

                steps.push(StepMetrics {
                    step: global_step,
                    epoch,
                    lr: step_lr,
                    total_loss,
                    task_loss,
                    anchor_loss,
                    grad_norm,
                });
                global_step += 1;
            }

            if let Some(dev) = dev_sequences {
                let is_epoch_end = ci + 1 == chunks.len();
                let should_eval = match cfg.eval_every_steps {
                    Some(every) => (did_step && global_step.is_multiple_of(every)) || is_epoch_end,
                    None => is_epoch_end,
                };
                if should_eval {
                    let m = eval::eval_loss(&model, dev, cfg)?;
                    if !m.total_loss.is_finite() {
                        return Err(FinetuneError::NonFinite {
                            step: global_step,
                            detail: format!("dev total_loss={}", m.total_loss),
                        });
                    }
                    dev_history.push(EvalSnapshot {
                        step: global_step,
                        epoch,
                        metrics: m,
                    });
                    let prev_best = best_dev_loss.unwrap_or(f32::INFINITY);
                    if m.total_loss + cfg.min_delta < prev_best {
                        best_dev_loss = Some(m.total_loss);
                        best_step = Some(global_step);
                        best_params = Some(model.params.clone());
                        no_improve = 0;
                    } else {
                        no_improve += 1;
                        if cfg.early_stop_patience.is_some_and(|p| no_improve >= p) {
                            stopped_early = true;
                            break 'outer;
                        }
                    }
                }
            }
        }
    }

    if let Some(best) = best_params {
        model.params = best;
    }

    let unseen_root_bias = if cfg.calibrate_unseen_bias {
        calibrate_unseen_root_bias(&mut model, &root_counts, cfg.n_special_roots)?
    } else {
        0.0
    };

    let initial_loss = steps.first().map_or(0.0, |s| s.total_loss);
    let final_loss = steps.last().map_or(0.0, |s| s.total_loss);
    let out_model = model.to_collapsed_model()?;

    Ok((
        out_model,
        FinetuneResult {
            steps,
            initial_loss,
            final_loss,
            frozen_roots: n_frozen_roots,
            frozen_morphs: n_frozen_morphs,
            unseen_root_bias,
            best_step,
            best_dev_loss,
            stopped_early,
            dev_history,
        },
    ))
}

fn schedule_multiplier(
    step: usize,
    total_steps: usize,
    warmup_steps: usize,
    schedule: LrSchedule,
) -> f32 {
    if warmup_steps > 0 && step < warmup_steps {
        return ((step + 1) as f32) / (warmup_steps as f32);
    }
    match schedule {
        LrSchedule::Constant => 1.0,
        LrSchedule::Cosine => {
            let decay_steps = total_steps.saturating_sub(warmup_steps);
            if decay_steps <= 1 {
                return 1.0;
            }
            let progress =
                ((step.saturating_sub(warmup_steps)) as f32) / ((decay_steps - 1) as f32);
            let progress = progress.clamp(0.0, 1.0);
            0.5 * (1.0 + (std::f32::consts::PI * progress).cos())
        }
    }
}
