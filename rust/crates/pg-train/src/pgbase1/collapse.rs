//! Algebraic `PGBASE1 -> TargetC43` collapse (`PanGloss-transformer` ADRs 0002 & 0003) producing a `PGMLM1` v1-ready model without Python, PyTorch, or LaBSE.

use std::collections::BTreeMap;
use std::path::Path;

use pg_morphlm::{FormatError, ModelConfig};
use thiserror::Error;

use super::format::{
    validate_metadata, validate_tensors, PgBaseArchive, PgBaseError, PgBaseTensor,
};
use super::leipzig::LeipzigBridge;

const TOK_UNK: &str = "<UNK>";
const DEFAULT_INIT_STD: f32 = 0.02;
const TARGET_N_ORD: usize = 17;

/// Errors produced by `leipzig-uv2-v1` collapse or `PGMLM1` v1 export.
#[derive(Debug, Error)]
pub enum CollapseError {
    #[error(transparent)]
    PgBase(#[from] PgBaseError),
    #[error("PGMLM1 format error: {0}")]
    PgMlm1(#[from] FormatError),
    #[error("invalid collapse configuration: {0}")]
    InvalidConfig(String),
    #[error("invalid target inventory: {0}")]
    InvalidInventory(String),
    #[error("invalid semantic vector for root {root_index}: {reason}")]
    InvalidSemVec { root_index: usize, reason: String },
    #[error("non-finite float in collapsed tensor {name} at index {index}")]
    NonFiniteFloat { name: String, index: usize },
    #[error("failed to write PGMLM1 file {path}: {source}")]
    Io {
        path: String,
        #[source]
        source: std::io::Error,
    },
}

/// Portmanteau feature composition scaling mode (`ADR 0003`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AffixComposeMode {
    /// Variance-preserving `1 / sqrt(k)` scaling (default when `leipzig_seed = true`).
    InvSqrt,
    /// Unscaled summation `1.0` (legacy parity mode when `leipzig_seed = false`).
    Sum,
    /// Mean pooling `1 / k`.
    Mean,
}

impl AffixComposeMode {
    #[inline]
    fn scale(self, k: usize) -> f32 {
        if k == 0 {
            return 0.0;
        }
        match self {
            Self::InvSqrt => (k as f32).sqrt().recip(),
            Self::Sum => 1.0,
            Self::Mean => (k as f32).recip(),
        }
    }
}

/// Configuration controlling algebraic `PGBASE1 -> TargetC43` collapse.
#[derive(Debug, Clone, PartialEq)]
pub struct CollapseConfig {
    /// Maximum sequence length stamped into the collapsed `PGMLM1` header.
    pub max_seq_len: usize,
    /// Deterministic PRNG seed for tie-breaking jitter, unmapped init, and conditioning MLP init.
    pub seed: u64,
    /// Minimum pretraining count required for a universal feature to stay active (`ADR 0003`).
    pub min_ufeat_count: u64,
    /// Enable `ADR 0003` Leipzig seeding (`inv_sqrt`, zeroed `excl_head` bias, mean `rep_head` bias, jitter, unmapped init).
    pub leipzig_seed: bool,
    /// Optional explicit affix composition override (`None` selects `InvSqrt` if `leipzig_seed`, else `Sum`).
    pub affix_compose: Option<AffixComposeMode>,
    /// Standard deviation of deterministic zero-mean init for unmapped (`k == 0`) affixes.
    pub unmapped_std: f32,
    /// Standard deviation of deterministic tie-breaking jitter on colliding active-feature sets.
    pub tie_jitter_std: f32,
    /// Whether to apply `ufeat_counts` masking when counts are available.
    pub use_ufeat_counts: bool,
    /// Optional override for `archive.metadata.ufeat_counts`.
    pub ufeat_counts_override: Option<Vec<u64>>,
}

impl Default for CollapseConfig {
    fn default() -> Self {
        Self {
            max_seq_len: 128,
            seed: 0,
            min_ufeat_count: 100,
            leipzig_seed: true,
            affix_compose: None,
            unmapped_std: 0.02,
            tie_jitter_std: 0.005,
            use_ufeat_counts: true,
            ufeat_counts_override: None,
        }
    }
}

impl CollapseConfig {
    /// Effective composition mode derived from `affix_compose` and `leipzig_seed`.
    #[inline]
    pub fn effective_compose_mode(&self) -> AffixComposeMode {
        self.affix_compose.unwrap_or(if self.leipzig_seed {
            AffixComposeMode::InvSqrt
        } else {
            AffixComposeMode::Sum
        })
    }

    fn validate(&self) -> Result<(), CollapseError> {
        if self.max_seq_len == 0 {
            return Err(CollapseError::InvalidConfig(
                "max_seq_len must be >= 1".to_owned(),
            ));
        }
        if !self.unmapped_std.is_finite() || self.unmapped_std < 0.0 {
            return Err(CollapseError::InvalidConfig(format!(
                "unmapped_std={} must be finite and >= 0.0",
                self.unmapped_std
            )));
        }
        if !self.tie_jitter_std.is_finite() || self.tie_jitter_std < 0.0 {
            return Err(CollapseError::InvalidConfig(format!(
                "tie_jitter_std={} must be finite and >= 0.0",
                self.tie_jitter_std
            )));
        }
        if !self.use_ufeat_counts && self.ufeat_counts_override.is_some() {
            return Err(CollapseError::InvalidConfig(
                "ufeat_counts_override cannot be set when use_ufeat_counts is false".to_owned(),
            ));
        }
        Ok(())
    }
}

/// One target POS entry in [`TargetInventory`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TargetPos {
    pub key: String,
    pub upos_id_override: Option<usize>,
}

impl TargetPos {
    pub fn new(key: impl Into<String>) -> Self {
        Self {
            key: key.into(),
            upos_id_override: None,
        }
    }

    pub fn with_upos_id(key: impl Into<String>, upos_id: usize) -> Self {
        Self {
            key: key.into(),
            upos_id_override: Some(upos_id),
        }
    }
}

/// One target morpheme entry in [`TargetInventory`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TargetMorph {
    pub key: String,
    pub gloss: String,
    pub slot_name: String,
    pub feat_ids_override: Option<Vec<usize>>,
}

impl TargetMorph {
    pub fn from_gloss(
        key: impl Into<String>,
        gloss: impl Into<String>,
        slot_name: impl Into<String>,
    ) -> Self {
        Self {
            key: key.into(),
            gloss: gloss.into(),
            slot_name: slot_name.into(),
            feat_ids_override: None,
        }
    }

    pub fn with_feat_ids(key: impl Into<String>, feat_ids: Vec<usize>) -> Self {
        Self {
            key: key.into(),
            gloss: String::new(),
            slot_name: String::new(),
            feat_ids_override: Some(feat_ids),
        }
    }
}

/// One target affix slot entry in [`TargetInventory`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TargetSlot {
    pub key: String,
    pub uslot_id_override: Option<usize>,
}

impl TargetSlot {
    pub fn new(key: impl Into<String>) -> Self {
        Self {
            key: key.into(),
            uslot_id_override: None,
        }
    }

    pub fn with_uslot_id(key: impl Into<String>, uslot_id: usize) -> Self {
        Self {
            key: key.into(),
            uslot_id_override: Some(uslot_id),
        }
    }
}

/// Target-language symbolic inventory for algebraic `PGBASE1 -> TargetC43` collapse.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TargetInventory {
    /// Target POS table (index `0` is `<PAD>`).
    pub pos: Vec<TargetPos>,
    /// Target root labels (index `0` is `<PAD>`).
    pub roots: Vec<String>,
    /// Target morpheme table (index `0` is `<PAD>`, optional `<UNK>`).
    pub morphs: Vec<TargetMorph>,
    /// Target slot table (index `0` is `<PAD>`).
    pub slots: Vec<TargetSlot>,
    /// Exclusive slot logit ranges `[start, end)` in `head.excl_w` / `head.excl_b`.
    pub excl_slices: Vec<(usize, usize)>,
    /// Target morpheme IDs corresponding to `start + 1 .. end` of each entry in `excl_slices`.
    pub excl_slot_morphs: Vec<Vec<usize>>,
    /// Repeatable target morpheme IDs in `head.rep_w` / `head.rep_b`.
    pub rep_morphs: Vec<usize>,
    /// Optional 17-entry target-order-to-`UORD` override table.
    pub ord_map: Option<Vec<usize>>,
}

/// Diagnostic summary returned alongside a [`CollapsedTargetModel`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CollapseStats {
    pub n_active_ufeat: usize,
    pub n_masked_ufeat: usize,
    pub n_mapped_morphs: usize,
    pub n_unmapped_morphs: usize,
    pub n_collision_morphs: usize,
    pub n_roots_with_sem: usize,
    pub n_roots_without_sem: usize,
}

/// Dense finite `f32` tensor inside a [`CollapsedTargetModel`].
#[derive(Debug, Clone, PartialEq)]
pub struct CollapsedTensor {
    pub ndim: u8,
    pub rows: usize,
    pub cols: usize,
    pub data: Vec<f32>,
}

/// Algebraically collapsed single-language `C43` model weights ready for `PGMLM1` v1 export.
#[derive(Debug, Clone, PartialEq)]
pub struct CollapsedTargetModel {
    pub config: ModelConfig,
    pub tensors: BTreeMap<String, CollapsedTensor>,
    pub stats: CollapseStats,
}

/// Collapse a validated `PGBASE1` v1 archive into a single-language `C43` model (`sem_vecs` length must equal `inventory.roots.len()`; `None` and row `0` stay zero).
pub fn collapse_pgbase1_to_target(
    archive: &PgBaseArchive,
    inventory: &TargetInventory,
    sem_vecs: &[Option<Vec<f32>>],
    cfg: &CollapseConfig,
) -> Result<CollapsedTargetModel, CollapseError> {
    cfg.validate()?;
    archive.config.validate()?;
    validate_metadata(&archive.metadata, &archive.schema_digest, &archive.config)?;
    validate_tensors(&archive.config, &archive.tensors)?;

    let bridge = LeipzigBridge::new(&archive.metadata.leipzig_uv2)?;
    let n_excl_logits = validate_inventory(archive, inventory, sem_vecs)?;

    let d = archive.config.d_model;
    let sem_dim = archive.config.sem_dim;
    let n_roots = inventory.roots.len();
    let n_pos = inventory.pos.len();
    let n_morph = inventory.morphs.len();
    let n_slot = inventory.slots.len();
    let n_ord = if n_morph > 0 { TARGET_N_ORD } else { 0 };
    let n_rep = inventory.rep_morphs.len();

    let model_config = ModelConfig {
        d_model: d,
        n_layers: archive.config.n_layers,
        n_heads: archive.config.n_heads,
        d_ff: archive.config.d_ff,
        max_seq_len: cfg.max_seq_len,
        n_roots,
        n_pos,
        n_root_pos: n_pos,
        n_morph,
        n_slot,
        n_ord,
        n_excl_logits,
        n_rep,
        qk_norm: archive.config.qk_norm,
        attn_gate: false,
        diff_attn: false,
        tie_root_out: true,
        rope_base: archive.config.rope_base,
        norm_eps: archive.config.norm_eps,
    };
    model_config.validate()?;

    let mut tensors = BTreeMap::new();
    let get = |name: &str| -> Result<&PgBaseTensor, CollapseError> {
        archive
            .tensors
            .get(name)
            .ok_or_else(|| CollapseError::PgBase(PgBaseError::MissingTensor(name.to_owned())))
    };

    // 1. Semantic root projection: E_root = sem_vecs @ W_sem_out.T (row 0 and None entries stay 0).
    let w_sem_out = &get("emb.w_sem_out")?.data;
    let mut emb_root = vec![0.0f32; n_roots * d];
    let mut n_roots_with_sem = 0usize;
    let mut n_roots_without_sem = 0usize;
    for (r, maybe_vec) in sem_vecs.iter().enumerate() {
        if r == 0 {
            n_roots_without_sem += 1;
            continue;
        }
        match maybe_vec {
            Some(sv) => {
                n_roots_with_sem += 1;
                let dst = &mut emb_root[r * d..(r + 1) * d];
                for j in 0..d {
                    let row = &w_sem_out[j * sem_dim..(j + 1) * sem_dim];
                    let mut acc = 0.0f32;
                    for k in 0..sem_dim {
                        acc += row[k] * sv[k];
                    }
                    dst[j] = acc;
                }
            }
            None => {
                n_roots_without_sem += 1;
            }
        }
    }
    insert_2d(&mut tensors, "emb.root", n_roots, d, emb_root)?;

    // 2. Active-feature mask (`ADR 0003`).
    let counts_src = if cfg.use_ufeat_counts {
        cfg.ufeat_counts_override
            .as_deref()
            .or(archive.metadata.ufeat_counts.as_deref())
    } else {
        None
    };
    let (active_ufeat, n_active_ufeat, n_masked_ufeat) = match counts_src {
        Some(counts) => {
            if counts.len() != archive.config.n_ufeat {
                return Err(CollapseError::InvalidConfig(format!(
                    "ufeat_counts length {} != n_ufeat {}",
                    counts.len(),
                    archive.config.n_ufeat
                )));
            }
            let mask: Vec<bool> = counts.iter().map(|&c| c >= cfg.min_ufeat_count).collect();
            let active = mask.iter().filter(|&&b| b).count();
            (Some(mask), active, archive.config.n_ufeat - active)
        }
        None => (None, archive.config.n_ufeat, 0),
    };

    // 3. Target-to-universal index mappings.
    let pos_to_upos = resolve_pos_table(&bridge, inventory, archive.config.n_upos)?;
    let morph_to_feats = resolve_morph_table(
        &bridge,
        inventory,
        archive.config.n_ufeat,
        active_ufeat.as_deref(),
    )?;
    let slot_to_uslot = resolve_slot_table(&bridge, inventory, archive.config.n_uslot)?;
    let ord_to_uord = resolve_ord_table(inventory, archive.config.n_uord)?;

    // 4. Slice POS, root POS, and POS head rows.
    let emb_upos = &get("emb.upos")?.data;
    let emb_root_upos = &get("emb.root_upos")?.data;
    let head_upos_w = &get("head.upos_w")?.data;
    let head_upos_b = &get("head.upos_b")?.data;

    insert_2d(
        &mut tensors,
        "emb.pos",
        n_pos,
        d,
        gather_rows(emb_upos, d, &pos_to_upos),
    )?;
    insert_2d(
        &mut tensors,
        "emb.root_pos",
        n_pos,
        d,
        gather_rows(emb_root_upos, d, &pos_to_upos),
    )?;
    insert_2d(
        &mut tensors,
        "head.pos_w",
        n_pos,
        d,
        gather_rows(head_upos_w, d, &pos_to_upos),
    )?;
    insert_1d(
        &mut tensors,
        "head.pos_b",
        pos_to_upos.iter().map(|&id| head_upos_b[id]).collect(),
    )?;

    // 5. Compose affix embeddings and optional slot/order tables.
    let compose = cfg.effective_compose_mode();
    let mut rng = NormalRng::new(cfg.seed);
    let mut n_mapped_morphs = 0usize;
    let mut n_unmapped_morphs = 0usize;
    let mut n_collision_morphs = 0usize;

    if n_morph > 0 {
        let emb_ufeat = &get("emb.ufeat")?.data;
        let unk_mid = inventory.morphs.iter().position(|m| m.key == TOK_UNK);

        let mut sig_counts: BTreeMap<Vec<usize>, usize> = BTreeMap::new();
        for (mid, fids) in morph_to_feats.iter().enumerate() {
            if mid > 0 && Some(mid) != unk_mid && !fids.is_empty() {
                let mut sig = fids.clone();
                sig.sort_unstable();
                *sig_counts.entry(sig).or_insert(0) += 1;
            }
        }

        let mut emb_morph = vec![0.0f32; n_morph * d];
        for (mid, fids) in morph_to_feats.iter().enumerate() {
            if mid == 0 || Some(mid) == unk_mid {
                continue;
            }
            let dst = &mut emb_morph[mid * d..(mid + 1) * d];
            if !fids.is_empty() {
                n_mapped_morphs += 1;
                compose_rows_into(emb_ufeat, d, fids, compose.scale(fids.len()), dst);
                let mut sig = fids.clone();
                sig.sort_unstable();
                let collided = sig_counts.get(&sig).copied().unwrap_or(0) > 1;
                if collided {
                    n_collision_morphs += 1;
                }
                if cfg.leipzig_seed && cfg.tie_jitter_std > 0.0 && collided {
                    for v in dst.iter_mut() {
                        *v += rng.normal(cfg.tie_jitter_std);
                    }
                }
            } else {
                n_unmapped_morphs += 1;
                if cfg.leipzig_seed && cfg.unmapped_std > 0.0 {
                    for v in dst.iter_mut() {
                        *v = rng.normal(cfg.unmapped_std);
                    }
                }
            }
        }
        insert_2d(&mut tensors, "emb.morph", n_morph, d, emb_morph)?;

        let emb_uslot = &get("emb.uslot")?.data;
        insert_2d(
            &mut tensors,
            "emb.slot",
            n_slot,
            d,
            gather_rows(emb_uslot, d, &slot_to_uslot),
        )?;

        let emb_uord = &get("emb.uord")?.data;
        insert_2d(
            &mut tensors,
            "emb.ord",
            TARGET_N_ORD,
            d,
            gather_rows(emb_uord, d, &ord_to_uord),
        )?;
    }

    // 6. Copy shared Transformer backbone 1:1.
    copy_tensor(&mut tensors, get("emb.mask")?)?;
    copy_tensor(&mut tensors, get("emb.norm")?)?;
    for i in 0..archive.config.n_layers {
        let p = format!("layer.{i}");
        copy_tensor(&mut tensors, get(&format!("{p}.norm1"))?)?;
        copy_tensor(&mut tensors, get(&format!("{p}.qkv"))?)?;
        if archive.config.qk_norm {
            copy_tensor(&mut tensors, get(&format!("{p}.q_norm"))?)?;
            copy_tensor(&mut tensors, get(&format!("{p}.k_norm"))?)?;
        }
        copy_tensor(&mut tensors, get(&format!("{p}.o_proj"))?)?;
        copy_tensor(&mut tensors, get(&format!("{p}.norm2"))?)?;
        copy_tensor(&mut tensors, get(&format!("{p}.w_gate_up"))?)?;
        copy_tensor(&mut tensors, get(&format!("{p}.w_down"))?)?;
    }
    copy_tensor(&mut tensors, get("final_norm")?)?;
    copy_tensor(&mut tensors, get("head.root_proj_w")?)?;
    insert_1d(&mut tensors, "head.root_b", vec![0.0f32; n_roots])?;

    // 7. Conditioning MLPs: N(0, 0.02^2) first layers, zero final layers for zero step-0 residual.
    let mut cond_rng = NormalRng::new(cfg.seed ^ 0x434f_4e44_5f4d_4c50);
    let cond_pos_w1: Vec<f32> = (0..d * d)
        .map(|_| cond_rng.normal(DEFAULT_INIT_STD))
        .collect();
    insert_2d(&mut tensors, "cond_pos.0.weight", d, d, cond_pos_w1)?;
    insert_2d(&mut tensors, "cond_pos.2.weight", d, d, vec![0.0f32; d * d])?;

    let cond_aff_w1: Vec<f32> = (0..d * 2 * d)
        .map(|_| cond_rng.normal(DEFAULT_INIT_STD))
        .collect();
    insert_2d(&mut tensors, "head.cond_aff_w1", d, 2 * d, cond_aff_w1)?;
    insert_2d(&mut tensors, "head.cond_aff_w2", d, d, vec![0.0f32; d * d])?;

    // 8. Compose exclusive and repeatable affix heads.
    let ufeat_w = &get("head.ufeat_w")?.data;
    let ufeat_b = &get("head.ufeat_b")?.data;

    let mut excl_w = vec![0.0f32; n_excl_logits * d];
    let mut excl_b = vec![0.0f32; n_excl_logits];
    for (&(start, _end), mids) in inventory
        .excl_slices
        .iter()
        .zip(inventory.excl_slot_morphs.iter())
    {
        for (k, &mid) in mids.iter().enumerate() {
            let row = start + 1 + k;
            let fids = if mid > 0 {
                morph_to_feats[mid].as_slice()
            } else {
                &[]
            };
            let dst = &mut excl_w[row * d..(row + 1) * d];
            if !fids.is_empty() {
                compose_rows_into(ufeat_w, d, fids, compose.scale(fids.len()), dst);
                excl_b[row] = if cfg.leipzig_seed {
                    0.0
                } else {
                    fids.iter().map(|&fid| ufeat_b[fid]).sum()
                };
            } else if cfg.leipzig_seed && cfg.unmapped_std > 0.0 {
                for v in dst.iter_mut() {
                    *v = rng.normal(cfg.unmapped_std);
                }
                excl_b[row] = 0.0;
            }
        }
    }
    insert_2d(&mut tensors, "head.excl_w", n_excl_logits, d, excl_w)?;
    insert_1d(&mut tensors, "head.excl_b", excl_b)?;

    let mut rep_w = vec![0.0f32; n_rep * d];
    let mut rep_b = vec![0.0f32; n_rep];
    for (j, &mid) in inventory.rep_morphs.iter().enumerate() {
        let fids = if mid > 0 {
            morph_to_feats[mid].as_slice()
        } else {
            &[]
        };
        let dst = &mut rep_w[j * d..(j + 1) * d];
        if !fids.is_empty() {
            compose_rows_into(ufeat_w, d, fids, compose.scale(fids.len()), dst);
            let sum_b: f32 = fids.iter().map(|&fid| ufeat_b[fid]).sum();
            rep_b[j] = if cfg.leipzig_seed {
                sum_b / (fids.len() as f32)
            } else {
                sum_b
            };
        } else if cfg.leipzig_seed && cfg.unmapped_std > 0.0 {
            for v in dst.iter_mut() {
                *v = rng.normal(cfg.unmapped_std);
            }
            rep_b[j] = 0.0;
        }
    }
    insert_2d(&mut tensors, "head.rep_w", n_rep, d, rep_w)?;
    insert_1d(&mut tensors, "head.rep_b", rep_b)?;

    Ok(CollapsedTargetModel {
        config: model_config,
        tensors,
        stats: CollapseStats {
            n_active_ufeat,
            n_masked_ufeat,
            n_mapped_morphs,
            n_unmapped_morphs,
            n_collision_morphs,
            n_roots_with_sem,
            n_roots_without_sem,
        },
    })
}

/// Return a per-morph mask indicating which non-special rows received active pretrained `ufeat` seeding (`ADR 0003`).
pub fn feature_seeded_morphs(
    archive: &PgBaseArchive,
    inventory: &TargetInventory,
    cfg: &CollapseConfig,
) -> Result<Vec<bool>, CollapseError> {
    cfg.validate()?;
    archive.config.validate()?;
    validate_metadata(&archive.metadata, &archive.schema_digest, &archive.config)?;
    let bridge = LeipzigBridge::new(&archive.metadata.leipzig_uv2)?;
    let counts_src = if cfg.use_ufeat_counts {
        cfg.ufeat_counts_override
            .as_deref()
            .or(archive.metadata.ufeat_counts.as_deref())
    } else {
        None
    };
    let active_ufeat = match counts_src {
        Some(counts) => {
            if counts.len() != archive.config.n_ufeat {
                return Err(CollapseError::InvalidConfig(format!(
                    "ufeat_counts length {} != n_ufeat {}",
                    counts.len(),
                    archive.config.n_ufeat
                )));
            }
            Some(
                counts
                    .iter()
                    .map(|&c| c >= cfg.min_ufeat_count)
                    .collect::<Vec<_>>(),
            )
        }
        None => None,
    };
    let morph_to_feats = resolve_morph_table(
        &bridge,
        inventory,
        archive.config.n_ufeat,
        active_ufeat.as_deref(),
    )?;
    Ok(morph_to_feats
        .into_iter()
        .map(|fs| !fs.is_empty())
        .collect())
}

/// Convenience wrapper to validate a `PGBASE1` v1 file and collapse it.
pub fn collapse_pgbase1_file_to_target(
    path: impl AsRef<Path>,
    inventory: &TargetInventory,
    sem_vecs: &[Option<Vec<f32>>],
    cfg: &CollapseConfig,
) -> Result<CollapsedTargetModel, CollapseError> {
    let archive = super::format::validate_pgbase1_file(path)?;
    collapse_pgbase1_to_target(&archive, inventory, sem_vecs, cfg)
}

fn validate_inventory(
    archive: &PgBaseArchive,
    inv: &TargetInventory,
    sem_vecs: &[Option<Vec<f32>>],
) -> Result<usize, CollapseError> {
    if inv.pos.is_empty() {
        return Err(CollapseError::InvalidInventory(
            "pos table must be non-empty".to_owned(),
        ));
    }
    if inv.roots.is_empty() {
        return Err(CollapseError::InvalidInventory(
            "roots table must be non-empty".to_owned(),
        ));
    }
    if inv.morphs.is_empty() != inv.slots.is_empty() {
        return Err(CollapseError::InvalidInventory(format!(
            "morphs ({}) and slots ({}) must be both empty or both non-empty",
            inv.morphs.len(),
            inv.slots.len()
        )));
    }
    if sem_vecs.len() != inv.roots.len() {
        return Err(CollapseError::InvalidInventory(format!(
            "sem_vecs length {} != roots length {}",
            sem_vecs.len(),
            inv.roots.len()
        )));
    }
    for (r, maybe_vec) in sem_vecs.iter().enumerate() {
        if let Some(sv) = maybe_vec {
            if sv.len() != archive.config.sem_dim {
                return Err(CollapseError::InvalidSemVec {
                    root_index: r,
                    reason: format!("length {} != sem_dim {}", sv.len(), archive.config.sem_dim),
                });
            }
            if let Some(idx) = sv.iter().position(|v| !v.is_finite()) {
                return Err(CollapseError::InvalidSemVec {
                    root_index: r,
                    reason: format!("non-finite float at index {idx}"),
                });
            }
        }
    }

    if inv.excl_slices.len() != inv.excl_slot_morphs.len() {
        return Err(CollapseError::InvalidInventory(format!(
            "excl_slices length {} != excl_slot_morphs length {}",
            inv.excl_slices.len(),
            inv.excl_slot_morphs.len()
        )));
    }
    let mut ranges: Vec<(usize, usize)> = Vec::with_capacity(inv.excl_slices.len());
    let mut max_end = 0usize;
    for (i, (&(start, end), mids)) in inv
        .excl_slices
        .iter()
        .zip(inv.excl_slot_morphs.iter())
        .enumerate()
    {
        if start >= end {
            return Err(CollapseError::InvalidInventory(format!(
                "excl_slices[{i}] = ({start}, {end}) must have start < end"
            )));
        }
        let expected_len = 1 + mids.len();
        if end - start != expected_len {
            return Err(CollapseError::InvalidInventory(format!(
                "excl_slices[{i}] span {} != 1 + excl_slot_morphs[{i}].len() ({expected_len})",
                end - start
            )));
        }
        for &mid in mids {
            if mid >= inv.morphs.len() {
                return Err(CollapseError::InvalidInventory(format!(
                    "excl_slot_morphs[{i}] references morph_id {mid} >= n_morph {}",
                    inv.morphs.len()
                )));
            }
        }
        ranges.push((start, end));
        max_end = max_end.max(end);
    }
    ranges.sort_unstable();
    for pair in ranges.windows(2) {
        if pair[0].1 > pair[1].0 {
            return Err(CollapseError::InvalidInventory(format!(
                "overlapping excl_slices {:?} and {:?}",
                pair[0], pair[1]
            )));
        }
    }
    for (j, &mid) in inv.rep_morphs.iter().enumerate() {
        if mid >= inv.morphs.len() {
            return Err(CollapseError::InvalidInventory(format!(
                "rep_morphs[{j}] references morph_id {mid} >= n_morph {}",
                inv.morphs.len()
            )));
        }
    }
    Ok(max_end)
}

fn resolve_pos_table(
    bridge: &LeipzigBridge,
    inv: &TargetInventory,
    n_upos: usize,
) -> Result<Vec<usize>, CollapseError> {
    let mut out = Vec::with_capacity(inv.pos.len());
    for (idx, p) in inv.pos.iter().enumerate() {
        let uid = match p.upos_id_override {
            Some(id) => {
                if id >= n_upos {
                    return Err(CollapseError::InvalidInventory(format!(
                        "pos[{idx}] upos_id_override {id} >= n_upos {n_upos}"
                    )));
                }
                id
            }
            None => bridge.resolve_pos_to_upos_id(&p.key),
        };
        out.push(uid);
    }
    Ok(out)
}

fn resolve_morph_table(
    bridge: &LeipzigBridge,
    inv: &TargetInventory,
    n_ufeat: usize,
    active_ufeat: Option<&[bool]>,
) -> Result<Vec<Vec<usize>>, CollapseError> {
    let mut out = Vec::with_capacity(inv.morphs.len());
    for (mid, m) in inv.morphs.iter().enumerate() {
        if mid == 0 || m.key == TOK_UNK {
            out.push(Vec::new());
            continue;
        }
        let raw_fids = match &m.feat_ids_override {
            Some(ids) => {
                for &fid in ids {
                    if fid >= n_ufeat {
                        return Err(CollapseError::InvalidInventory(format!(
                            "morph[{mid}] ({:?}) feat_id {fid} >= n_ufeat {n_ufeat}",
                            m.key
                        )));
                    }
                }
                ids.clone()
            }
            None => bridge.parse_gloss(&m.gloss, &m.slot_name).feat_ids,
        };
        let filtered = match active_ufeat {
            Some(mask) => raw_fids.into_iter().filter(|&f| mask[f]).collect(),
            None => raw_fids,
        };
        out.push(filtered);
    }
    Ok(out)
}

fn resolve_slot_table(
    bridge: &LeipzigBridge,
    inv: &TargetInventory,
    n_uslot: usize,
) -> Result<Vec<usize>, CollapseError> {
    let mut out = Vec::with_capacity(inv.slots.len());
    for (sid, s) in inv.slots.iter().enumerate() {
        if sid == 0 {
            out.push(bridge.uslot_id("PAD").unwrap_or(0));
            continue;
        }
        let uid = match s.uslot_id_override {
            Some(id) => {
                if id >= n_uslot {
                    return Err(CollapseError::InvalidInventory(format!(
                        "slot[{sid}] uslot_id_override {id} >= n_uslot {n_uslot}"
                    )));
                }
                if id == 0 {
                    bridge.uslot_fallback_id()
                } else {
                    id
                }
            }
            None => bridge.resolve_slot_to_uslot_id(&s.key),
        };
        out.push(uid);
    }
    Ok(out)
}

fn resolve_ord_table(inv: &TargetInventory, n_uord: usize) -> Result<Vec<usize>, CollapseError> {
    let out = match &inv.ord_map {
        Some(custom) => {
            if custom.len() != TARGET_N_ORD {
                return Err(CollapseError::InvalidInventory(format!(
                    "ord_map length {} != {TARGET_N_ORD}",
                    custom.len()
                )));
            }
            custom.clone()
        }
        None => (0..TARGET_N_ORD)
            .map(LeipzigBridge::target_ord_to_uord)
            .collect(),
    };
    for (o, &u) in out.iter().enumerate() {
        if u >= n_uord {
            return Err(CollapseError::InvalidInventory(format!(
                "ord_map[{o}] = {u} >= n_uord {n_uord}"
            )));
        }
    }
    Ok(out)
}

fn gather_rows(table: &[f32], cols: usize, indices: &[usize]) -> Vec<f32> {
    let mut out = Vec::with_capacity(indices.len() * cols);
    for &idx in indices {
        out.extend_from_slice(&table[idx * cols..(idx + 1) * cols]);
    }
    out
}

fn compose_rows_into(table: &[f32], cols: usize, row_ids: &[usize], scale: f32, dst: &mut [f32]) {
    dst.fill(0.0);
    for &rid in row_ids {
        let src = &table[rid * cols..(rid + 1) * cols];
        for j in 0..cols {
            dst[j] += src[j];
        }
    }
    for v in dst.iter_mut() {
        *v *= scale;
    }
}

fn check_finite(name: &str, data: &[f32]) -> Result<(), CollapseError> {
    if let Some(index) = data.iter().position(|v| !v.is_finite()) {
        return Err(CollapseError::NonFiniteFloat {
            name: name.to_owned(),
            index,
        });
    }
    Ok(())
}

fn insert_1d(
    map: &mut BTreeMap<String, CollapsedTensor>,
    name: &str,
    data: Vec<f32>,
) -> Result<(), CollapseError> {
    check_finite(name, &data)?;
    let rows = data.len();
    map.insert(
        name.to_owned(),
        CollapsedTensor {
            ndim: 1,
            rows,
            cols: 1,
            data,
        },
    );
    Ok(())
}

fn insert_2d(
    map: &mut BTreeMap<String, CollapsedTensor>,
    name: &str,
    rows: usize,
    cols: usize,
    data: Vec<f32>,
) -> Result<(), CollapseError> {
    debug_assert_eq!(data.len(), rows * cols);
    check_finite(name, &data)?;
    map.insert(
        name.to_owned(),
        CollapsedTensor {
            ndim: 2,
            rows,
            cols,
            data,
        },
    );
    Ok(())
}

fn copy_tensor(
    map: &mut BTreeMap<String, CollapsedTensor>,
    src: &PgBaseTensor,
) -> Result<(), CollapseError> {
    check_finite(&src.name, &src.data)?;
    map.insert(
        src.name.clone(),
        CollapsedTensor {
            ndim: src.ndim,
            rows: src.rows,
            cols: src.cols,
            data: src.data.clone(),
        },
    );
    Ok(())
}

/// Deterministic zero-dependency SplitMix64 + Box-Muller Gaussian PRNG.
struct NormalRng {
    state: u64,
    spare: Option<f32>,
}

impl NormalRng {
    fn new(seed: u64) -> Self {
        Self {
            state: seed ^ 0x9e37_79b9_7f4a_7c15,
            spare: None,
        }
    }

    fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn next_uniform_open01(&mut self) -> f64 {
        let bits = self.next_u64() >> 11; // 53-bit precision
        ((bits as f64) + 0.5) / ((1u64 << 53) as f64)
    }

    fn normal(&mut self, std: f32) -> f32 {
        if let Some(s) = self.spare.take() {
            return s * std;
        }
        let u1 = self.next_uniform_open01().max(1e-12);
        let u2 = self.next_uniform_open01();
        let mag = (-2.0 * u1.ln()).sqrt();
        let theta = std::f64::consts::TAU * u2;
        self.spare = Some((mag * theta.sin()) as f32);
        (mag * theta.cos()) as f32 * std
    }
}
