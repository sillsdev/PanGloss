//! Flat trainable `TargetC43` parameter storage matching `PGMLM1` v1 (`tie_root_out = true`).

use crate::pgbase1::CollapsedTargetModel;

use super::FinetuneError;

/// Trainable parameters for one `TargetC43` Transformer encoder layer.
#[derive(Debug, Clone)]
pub struct LayerParams {
    pub norm1: Vec<f32>,
    pub qkv: Vec<f32>,
    pub q_norm: Option<Vec<f32>>,
    pub k_norm: Option<Vec<f32>>,
    pub o_proj: Vec<f32>,
    pub norm2: Vec<f32>,
    pub w_gate_up: Vec<f32>,
    pub w_down: Vec<f32>,
}

/// Complete trainable `TargetC43` parameter set matching `PGMLM1` v1 (`tie_root_out = true`).
#[derive(Debug, Clone)]
pub struct TargetParams {
    pub emb_root: Vec<f32>,
    pub emb_pos: Vec<f32>,
    pub emb_root_pos: Vec<f32>,
    pub emb_morph: Vec<f32>,
    pub emb_slot: Vec<f32>,
    pub emb_ord: Vec<f32>,
    pub emb_mask: Vec<f32>,
    pub emb_norm: Vec<f32>,
    pub layers: Vec<LayerParams>,
    pub final_norm: Vec<f32>,
    pub head_pos_w: Vec<f32>,
    pub head_pos_b: Vec<f32>,
    pub cond_pos_w1: Vec<f32>,
    pub cond_pos_w2: Vec<f32>,
    pub head_root_proj_w: Vec<f32>,
    pub head_root_b: Vec<f32>,
    pub head_cond_aff_w1: Vec<f32>,
    pub head_cond_aff_w2: Vec<f32>,
    pub head_excl_w: Vec<f32>,
    pub head_excl_b: Vec<f32>,
    pub head_rep_w: Vec<f32>,
    pub head_rep_b: Vec<f32>,
}

impl TargetParams {
    pub(crate) fn from_collapsed(model: &CollapsedTargetModel) -> Result<Self, FinetuneError> {
        let take = |name: &str| -> Result<Vec<f32>, FinetuneError> {
            model
                .tensors
                .get(name)
                .map(|t| t.data.clone())
                .ok_or_else(|| FinetuneError::MissingTensor(name.to_owned()))
        };
        let mut layers = Vec::with_capacity(model.config.n_layers);
        for i in 0..model.config.n_layers {
            let p = format!("layer.{i}");
            let q_norm = if model.config.qk_norm {
                Some(take(&format!("{p}.q_norm"))?)
            } else {
                None
            };
            let k_norm = if model.config.qk_norm {
                Some(take(&format!("{p}.k_norm"))?)
            } else {
                None
            };
            layers.push(LayerParams {
                norm1: take(&format!("{p}.norm1"))?,
                qkv: take(&format!("{p}.qkv"))?,
                q_norm,
                k_norm,
                o_proj: take(&format!("{p}.o_proj"))?,
                norm2: take(&format!("{p}.norm2"))?,
                w_gate_up: take(&format!("{p}.w_gate_up"))?,
                w_down: take(&format!("{p}.w_down"))?,
            });
        }
        let has_aff = model.config.n_morph > 0;
        Ok(Self {
            emb_root: take("emb.root")?,
            emb_pos: take("emb.pos")?,
            emb_root_pos: take("emb.root_pos")?,
            emb_morph: if has_aff {
                take("emb.morph")?
            } else {
                Vec::new()
            },
            emb_slot: if has_aff {
                take("emb.slot")?
            } else {
                Vec::new()
            },
            emb_ord: if has_aff {
                take("emb.ord")?
            } else {
                Vec::new()
            },
            emb_mask: take("emb.mask")?,
            emb_norm: take("emb.norm")?,
            layers,
            final_norm: take("final_norm")?,
            head_pos_w: take("head.pos_w")?,
            head_pos_b: take("head.pos_b")?,
            cond_pos_w1: take("cond_pos.0.weight")?,
            cond_pos_w2: take("cond_pos.2.weight")?,
            head_root_proj_w: take("head.root_proj_w")?,
            head_root_b: take("head.root_b")?,
            head_cond_aff_w1: take("head.cond_aff_w1")?,
            head_cond_aff_w2: take("head.cond_aff_w2")?,
            head_excl_w: take("head.excl_w")?,
            head_excl_b: take("head.excl_b")?,
            head_rep_w: take("head.rep_w")?,
            head_rep_b: take("head.rep_b")?,
        })
    }

    pub(crate) fn zeros_like(&self) -> Self {
        Self {
            emb_root: vec![0.0; self.emb_root.len()],
            emb_pos: vec![0.0; self.emb_pos.len()],
            emb_root_pos: vec![0.0; self.emb_root_pos.len()],
            emb_morph: vec![0.0; self.emb_morph.len()],
            emb_slot: vec![0.0; self.emb_slot.len()],
            emb_ord: vec![0.0; self.emb_ord.len()],
            emb_mask: vec![0.0; self.emb_mask.len()],
            emb_norm: vec![0.0; self.emb_norm.len()],
            layers: self
                .layers
                .iter()
                .map(|l| LayerParams {
                    norm1: vec![0.0; l.norm1.len()],
                    qkv: vec![0.0; l.qkv.len()],
                    q_norm: l.q_norm.as_ref().map(|v| vec![0.0; v.len()]),
                    k_norm: l.k_norm.as_ref().map(|v| vec![0.0; v.len()]),
                    o_proj: vec![0.0; l.o_proj.len()],
                    norm2: vec![0.0; l.norm2.len()],
                    w_gate_up: vec![0.0; l.w_gate_up.len()],
                    w_down: vec![0.0; l.w_down.len()],
                })
                .collect(),
            final_norm: vec![0.0; self.final_norm.len()],
            head_pos_w: vec![0.0; self.head_pos_w.len()],
            head_pos_b: vec![0.0; self.head_pos_b.len()],
            cond_pos_w1: vec![0.0; self.cond_pos_w1.len()],
            cond_pos_w2: vec![0.0; self.cond_pos_w2.len()],
            head_root_proj_w: vec![0.0; self.head_root_proj_w.len()],
            head_root_b: vec![0.0; self.head_root_b.len()],
            head_cond_aff_w1: vec![0.0; self.head_cond_aff_w1.len()],
            head_cond_aff_w2: vec![0.0; self.head_cond_aff_w2.len()],
            head_excl_w: vec![0.0; self.head_excl_w.len()],
            head_excl_b: vec![0.0; self.head_excl_b.len()],
            head_rep_w: vec![0.0; self.head_rep_w.len()],
            head_rep_b: vec![0.0; self.head_rep_b.len()],
        }
    }

    pub(crate) fn zero_all(&mut self) {
        self.visit_mut(|_, v, _| v.fill(0.0));
    }

    /// Visit every parameter tensor slice with `(is_backbone, slice, decay_allowed)`.
    pub(crate) fn visit_mut(&mut self, mut f: impl FnMut(bool, &mut [f32], bool)) {
        f(false, &mut self.emb_root, true);
        f(false, &mut self.emb_pos, true);
        f(false, &mut self.emb_root_pos, true);
        f(false, &mut self.emb_morph, true);
        f(false, &mut self.emb_slot, true);
        f(false, &mut self.emb_ord, true);
        f(false, &mut self.emb_mask, false);
        f(true, &mut self.emb_norm, false);
        for l in &mut self.layers {
            f(true, &mut l.norm1, false);
            f(true, &mut l.qkv, true);
            if let Some(qn) = &mut l.q_norm {
                f(true, qn, false);
            }
            if let Some(kn) = &mut l.k_norm {
                f(true, kn, false);
            }
            f(true, &mut l.o_proj, true);
            f(true, &mut l.norm2, false);
            f(true, &mut l.w_gate_up, true);
            f(true, &mut l.w_down, true);
        }
        f(true, &mut self.final_norm, false);
        f(false, &mut self.head_pos_w, true);
        f(false, &mut self.head_pos_b, false);
        f(false, &mut self.cond_pos_w1, true);
        f(false, &mut self.cond_pos_w2, true);
        f(false, &mut self.head_root_proj_w, true);
        f(false, &mut self.head_root_b, false);
        f(false, &mut self.head_cond_aff_w1, true);
        f(false, &mut self.head_cond_aff_w2, true);
        f(false, &mut self.head_excl_w, true);
        f(false, &mut self.head_excl_b, false);
        f(false, &mut self.head_rep_w, true);
        f(false, &mut self.head_rep_b, false);
    }

    pub(crate) fn global_grad_norm(&self) -> f32 {
        let mut ss = 0.0f64;
        for slice in self.all_slices() {
            for &g in slice {
                ss += (g as f64) * (g as f64);
            }
        }
        ss.sqrt() as f32
    }

    fn all_slices(&self) -> Vec<&[f32]> {
        let mut out: Vec<&[f32]> = Vec::with_capacity(20 + self.layers.len() * 8);
        out.push(&self.emb_root);
        out.push(&self.emb_pos);
        out.push(&self.emb_root_pos);
        out.push(&self.emb_morph);
        out.push(&self.emb_slot);
        out.push(&self.emb_ord);
        out.push(&self.emb_mask);
        out.push(&self.emb_norm);
        for l in &self.layers {
            out.push(&l.norm1);
            out.push(&l.qkv);
            if let Some(qn) = &l.q_norm {
                out.push(qn);
            }
            if let Some(kn) = &l.k_norm {
                out.push(kn);
            }
            out.push(&l.o_proj);
            out.push(&l.norm2);
            out.push(&l.w_gate_up);
            out.push(&l.w_down);
        }
        out.push(&self.final_norm);
        out.push(&self.head_pos_w);
        out.push(&self.head_pos_b);
        out.push(&self.cond_pos_w1);
        out.push(&self.cond_pos_w2);
        out.push(&self.head_root_proj_w);
        out.push(&self.head_root_b);
        out.push(&self.head_cond_aff_w1);
        out.push(&self.head_cond_aff_w2);
        out.push(&self.head_excl_w);
        out.push(&self.head_excl_b);
        out.push(&self.head_rep_w);
        out.push(&self.head_rep_b);
        out
    }

    pub(crate) fn scale_all(&mut self, factor: f32) {
        self.visit_mut(|_, s, _| {
            for v in s.iter_mut() {
                *v *= factor;
            }
        });
    }
}
