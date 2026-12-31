//! Edge-case unit tests for `pg-morphlm` validation, precision conversion, and forward paths.

use std::collections::BTreeMap;

use crate::format::{self, TensorData, TensorRecord, MAX_WEIGHT_BYTES};
use crate::gemm::{quantize_row_i8, PackedI8Matrix};
use crate::model::{take_1d, take_linear};
use crate::{Archive, Backend, FormatError, Linear, ModelConfig, MorphLm, Precision, Workspace};

fn small_cfg() -> ModelConfig {
    ModelConfig {
        d_model: 32,
        n_layers: 1,
        n_heads: 2,
        d_ff: 64,
        max_seq_len: 16,
        n_roots: 16,
        n_pos: 4,
        n_root_pos: 4,
        n_morph: 8,
        n_slot: 4,
        n_ord: 17,
        n_excl_logits: 8,
        n_rep: 4,
        ..ModelConfig::c43_default()
    }
}

fn header_with_flags(
    cfg: &ModelConfig,
    flags: u32,
    grammar_hash: &[u8; 32],
    vocab_hash: &[u8; 32],
    n_tensors: u32,
) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(format::MAGIC);
    out.extend_from_slice(&format::VERSION.to_le_bytes());
    out.extend_from_slice(grammar_hash);
    out.extend_from_slice(vocab_hash);
    for v in [
        cfg.d_model as u32,
        cfg.n_layers as u32,
        cfg.n_heads as u32,
        cfg.d_ff as u32,
        cfg.max_seq_len as u32,
        cfg.n_roots as u32,
        cfg.n_pos as u32,
        cfg.n_root_pos as u32,
        cfg.n_morph as u32,
        cfg.n_slot as u32,
        cfg.n_ord as u32,
        cfg.n_excl_logits as u32,
        cfg.n_rep as u32,
        flags,
    ] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out.extend_from_slice(&cfg.rope_base.to_le_bytes());
    out.extend_from_slice(&cfg.norm_eps.to_le_bytes());
    out.extend_from_slice(&n_tensors.to_le_bytes());
    out
}

fn cosine_sim(a: &[f32], b: &[f32]) -> f32 {
    let (mut dot, mut na, mut nb) = (0.0f64, 0.0f64, 0.0f64);
    for (&x, &y) in a.iter().zip(b.iter()) {
        dot += (x as f64) * (y as f64);
        na += (x as f64) * (x as f64);
        nb += (y as f64) * (y as f64);
    }
    (dot / (na.sqrt() * nb.sqrt() + 1e-12)) as f32
}

#[test]
fn rejects_unknown_flags_and_low_rope_base_and_zero_heads() {
    let cfg = small_cfg();
    let bad_flags = header_with_flags(&cfg, format::KNOWN_FLAGS | (1 << 15), &[0; 32], &[0; 32], 0);
    assert!(matches!(
        Archive::from_bytes(&bad_flags),
        Err(FormatError::InvalidConfig(msg)) if msg.contains("unknown flag bits")
    ));

    let low_rope = ModelConfig {
        rope_base: 0.5,
        ..cfg.clone()
    };
    let low_rope_bytes = header_with_flags(&low_rope, low_rope.flags(), &[0; 32], &[0; 32], 0);
    assert!(matches!(
        Archive::from_bytes(&low_rope_bytes),
        Err(FormatError::InvalidConfig(msg)) if msg.contains("rope_base")
    ));

    let zero_heads = ModelConfig { n_heads: 0, ..cfg };
    assert_eq!(zero_heads.head_dim(), 0);
    assert!(matches!(
        zero_heads.validate(),
        Err(FormatError::InvalidConfig(_))
    ));
}

#[test]
fn rejects_inconsistent_or_oversized_affix_embedding_dims() {
    let cfg = small_cfg();
    for bad in [
        ModelConfig {
            n_morph: 8,
            n_slot: 0,
            n_ord: 17,
            ..cfg.clone()
        },
        ModelConfig {
            n_morph: 0,
            n_slot: 4,
            n_ord: 0,
            ..cfg.clone()
        },
        ModelConfig {
            n_root_pos: format::MAX_POS + 1,
            ..cfg.clone()
        },
        ModelConfig {
            n_morph: format::MAX_MORPH + 1,
            ..cfg.clone()
        },
        ModelConfig {
            n_slot: format::MAX_SLOT + 1,
            ..cfg.clone()
        },
        ModelConfig {
            n_ord: format::MAX_ORD + 1,
            ..cfg.clone()
        },
    ] {
        assert!(
            matches!(bad.validate(), Err(FormatError::InvalidConfig(_))),
            "expected InvalidConfig for {bad:?}"
        );
    }

    // Zero affix dims round-trip cleanly when all three are 0.
    let no_aff = ModelConfig {
        n_root_pos: 0,
        n_morph: 0,
        n_slot: 0,
        n_ord: 0,
        ..cfg
    };
    let m = MorphLm::synthetic(no_aff.clone(), 55, Precision::F32);
    let b = m.to_bytes(true).expect("serialize no-affix");
    let loaded = MorphLm::from_bytes(&b).expect("load no-affix");
    assert_eq!(loaded.config, no_aff);
    assert!(loaded.emb_root_pos.is_none());
    assert!(loaded.emb_morph.is_none());
    assert!(loaded.emb_slot.is_none());
    assert!(loaded.emb_ord.is_none());
}

#[test]
fn rejects_non_finite_floats_and_flushes_subnormals_in_quantize() {
    let cfg = small_cfg();
    // F32 tensor with NaN rejected by Archive::from_bytes
    for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        let mut buf = header_with_flags(&cfg, cfg.flags(), &[0; 32], &[0; 32], 1);
        buf.extend_from_slice(&1u16.to_le_bytes());
        buf.push(b't');
        buf.push(0); // F32
        buf.push(1); // 1D
        buf.extend_from_slice(&2u32.to_le_bytes());
        buf.extend_from_slice(&1u32.to_le_bytes());
        buf.extend_from_slice(&1.0f32.to_le_bytes());
        buf.extend_from_slice(&bad.to_le_bytes());
        assert!(matches!(
            Archive::from_bytes(&buf),
            Err(FormatError::NonFiniteFloat(_))
        ));

        // I8PerRow scale with non-finite float rejected by Archive::from_bytes
        let mut buf_i8 = header_with_flags(&cfg, cfg.flags(), &[0; 32], &[0; 32], 1);
        buf_i8.extend_from_slice(&1u16.to_le_bytes());
        buf_i8.push(b's');
        buf_i8.push(1); // I8PerRow
        buf_i8.push(2); // 2D
        buf_i8.extend_from_slice(&1u32.to_le_bytes());
        buf_i8.extend_from_slice(&2u32.to_le_bytes());
        buf_i8.extend_from_slice(&bad.to_le_bytes());
        buf_i8.extend_from_slice(&[1u8, 2u8]);
        assert!(matches!(
            Archive::from_bytes(&buf_i8),
            Err(FormatError::NonFiniteFloat(_))
        ));

        // Manual Archive rejected by take_1d, take_linear, and to_bytes
        let mut tensors = BTreeMap::new();
        tensors.insert(
            "v".to_owned(),
            TensorRecord {
                ndim: 1,
                rows: 1,
                cols: 1,
                data: TensorData::F32(vec![bad]),
            },
        );
        tensors.insert(
            "w".to_owned(),
            TensorRecord {
                ndim: 2,
                rows: 1,
                cols: 2,
                data: TensorData::I8PerRow {
                    scales: vec![bad],
                    data: vec![1, -1],
                },
            },
        );
        let arch = Archive {
            config: cfg.clone(),
            grammar_hash: [0; 32],
            vocab_hash: [0; 32],
            tensors,
        };
        assert!(matches!(
            take_1d(&arch, "v", 1),
            Err(FormatError::NonFiniteFloat(_))
        ));
        assert!(matches!(
            take_linear(&arch, "w", 1, 2, Precision::I8),
            Err(FormatError::NonFiniteFloat(_))
        ));
        assert!(matches!(
            take_linear(&arch, "w", 1, 2, Precision::F32),
            Err(FormatError::NonFiniteFloat(_))
        ));
        assert!(matches!(
            arch.to_bytes(),
            Err(FormatError::NonFiniteFloat(_))
        ));
    }

    // quantize_row_i8 flushes NaN, Inf, and tiny subnormal rows cleanly to (0.0, all zeros).
    for row in [
        [0.0f32, f32::NAN, 1.0],
        [f32::INFINITY, 1.0, -1.0],
        [1e-35f32, -5e-36, 0.0],
    ] {
        let mut dst = [42i8; 8];
        assert_eq!(quantize_row_i8(&row, &mut dst), 0.0);
        assert!(dst.iter().all(|&q| q == 0));
    }
}

#[test]
fn rejects_weight_bytes_above_cap() {
    let cfg = small_cfg();
    // Raw F32 header claiming MAX_WEIGHT_BYTES + 4 bytes fails before allocating.
    let elems = (MAX_WEIGHT_BYTES / 4) + 1;
    let rows = 1024usize;
    let cols = elems.div_ceil(rows);
    let mut raw = header_with_flags(&cfg, cfg.flags(), &[0; 32], &[0; 32], 1);
    raw.extend_from_slice(&1u16.to_le_bytes());
    raw.push(b'b');
    raw.push(0); // F32
    raw.push(2); // 2D
    raw.extend_from_slice(&(rows as u32).to_le_bytes());
    raw.extend_from_slice(&(cols as u32).to_le_bytes());
    assert!(matches!(
        Archive::from_bytes(&raw),
        Err(FormatError::InvalidConfig(msg)) if msg.contains("weight payload size")
    ));

    // I8 tensor fits under MAX_WEIGHT_BYTES (~40 MiB), but 4x F32 dequantized (~160 MiB) exceeds it.
    let rows_f32 = 1024usize;
    let cols_f32 = 40 * 1024usize; // 40 MiB i8, 160 MiB f32
    let mut tensors = BTreeMap::new();
    tensors.insert(
        "huge".to_owned(),
        TensorRecord {
            ndim: 2,
            rows: rows_f32,
            cols: cols_f32,
            data: TensorData::I8PerRow {
                scales: vec![0.01; rows_f32],
                data: vec![0i8; rows_f32 * cols_f32],
            },
        },
    );
    let arch = Archive {
        config: cfg,
        grammar_hash: [0; 32],
        vocab_hash: [0; 32],
        tensors,
    };
    assert!(matches!(
        MorphLm::from_archive_owned(arch, Precision::F32),
        Err(FormatError::InvalidConfig(msg)) if msg.contains("runtime weight size")
    ));
}

#[test]
fn from_bytes_verified_checks_grammar_and_vocab_hashes() {
    let cfg = small_cfg();
    let g_hash = [0x12u8; 32];
    let v_hash = [0x34u8; 32];
    let mut model = MorphLm::synthetic(cfg, 9, Precision::F32);
    model.grammar_hash = g_hash;
    model.vocab_hash = v_hash;
    let bytes = model.to_bytes(true).expect("serialize");

    let ok = MorphLm::from_bytes_verified(&bytes, &g_hash, &v_hash).expect("verified load");
    assert_eq!(ok.grammar_hash(), &g_hash);
    assert_eq!(ok.vocab_hash(), &v_hash);

    let bad_g = [0x99u8; 32];
    assert_eq!(
        MorphLm::from_bytes_verified(&bytes, &bad_g, &v_hash).unwrap_err(),
        FormatError::StampMismatch {
            field: "grammar_hash",
            expected: bad_g,
            got: g_hash,
        }
    );

    let bad_v = [0x88u8; 32];
    assert_eq!(
        MorphLm::from_bytes_verified(&bytes, &g_hash, &bad_v).unwrap_err(),
        FormatError::StampMismatch {
            field: "vocab_hash",
            expected: bad_v,
            got: v_hash,
        }
    );
}

#[test]
fn f32_and_i8_archive_conversion_and_seq_len_edges() {
    let cfg = small_cfg();
    let base = MorphLm::synthetic(cfg.clone(), 42, Precision::F32);
    let bytes_f32 = base.to_bytes(false).expect("f32 bytes");
    let bytes_i8 = base.to_bytes(true).expect("i8 bytes");

    let f32_to_i8 = MorphLm::from_bytes_with_precision(&bytes_f32, Precision::I8).expect("f32->i8");
    let i8_to_f32 = MorphLm::from_bytes_with_precision(&bytes_i8, Precision::F32).expect("i8->f32");
    assert!(f32_to_i8.emb_root.is_i8());
    assert!(!i8_to_f32.emb_root.is_i8());

    let mut ws_a = Workspace::new(&cfg);
    let mut ws_b = Workspace::new(&cfg);

    // seq_len = 0, 1, max_seq_len
    for seq_len in [0usize, 1, cfg.max_seq_len] {
        let roots: Vec<usize> = (0..seq_len).map(|i| i % cfg.n_roots).collect();
        let pos: Vec<usize> = (0..seq_len).map(|i| i % cfg.n_pos).collect();
        f32_to_i8.forward_full(&roots, &pos, None, None, &mut ws_a, Backend::Auto);
        let fp = ws_a.pred_pos[..seq_len].to_vec();
        let fr = ws_a.pred_root[..seq_len].to_vec();
        i8_to_f32.forward_full(
            &roots,
            &pos,
            Some(&fp),
            Some(&fr),
            &mut ws_b,
            Backend::Scalar,
        );
        if seq_len > 0 {
            let n_r = seq_len * cfg.n_roots;
            assert!(
                cosine_sim(&ws_a.root_logits[..n_r], &ws_b.root_logits[..n_r]) > 0.999,
                "seq_len={seq_len} parity mismatch"
            );
        }
    }
}

#[test]
fn untied_root_out_and_no_qk_norm_and_mixed_gate_quantization() {
    let cfg = ModelConfig {
        tie_root_out: false,
        qk_norm: false,
        ..small_cfg()
    };
    let model = MorphLm::synthetic(cfg.clone(), 77, Precision::F32);
    assert!(model.head.root_out_w.is_some());
    assert!(model.layers[0].q_norm.is_none());
    assert!(model.layers[0].k_norm.is_none());

    let bytes = model.to_bytes(true).expect("serialize");
    let loaded = MorphLm::from_bytes(&bytes).expect("load");
    assert!(loaded.head.root_out_w.is_some());
    assert!(loaded.layers[0].q_norm.is_none());

    let roots = [1usize, 3, 5, 7];
    let pos = [0usize, 1, 2, 3];
    let mut ws_ref = Workspace::new(&cfg);
    let mut ws_i8 = Workspace::new(&cfg);
    model.forward_full(&roots, &pos, None, None, &mut ws_ref, Backend::Scalar);
    loaded.forward_full(&roots, &pos, None, None, &mut ws_i8, Backend::Auto);
    assert!(cosine_sim(&ws_ref.x[..4 * cfg.d_model], &ws_i8.x[..4 * cfg.d_model]) > 0.999);

    // Mixed precision: qkv is F32 while w_gate is I8 (exercises shared quantization guard P2 #4).
    let mut mixed = model;
    if let Some(Linear::F32 { rows, cols, weight }) = mixed.layers[0].w_gate.take() {
        mixed.layers[0].w_gate = Some(Linear::I8(PackedI8Matrix::from_f32(rows, cols, &weight)));
    }
    let mut ws_mixed = Workspace::new(&cfg);
    mixed.forward_full(&roots, &pos, None, None, &mut ws_mixed, Backend::Auto);
    assert!(cosine_sim(&ws_ref.x[..4 * cfg.d_model], &ws_mixed.x[..4 * cfg.d_model]) > 0.9995);
}

#[test]
fn forward_head_at_matches_the_same_hidden_vector_at_slot_zero() {
    let cfg = small_cfg();
    let d = cfg.d_model;
    let model = MorphLm::synthetic(cfg.clone(), 31, Precision::I8);
    let mut ws = Workspace::new(&cfg);
    model.forward_backbone(&[1, 2, 3], &[1, 1, 2], &mut ws, Backend::Scalar);
    let hidden = ws.x[..3 * d].to_vec();

    model.forward_head_at(2, Some(1), None, &mut ws, Backend::Scalar);
    assert_eq!(
        &ws.x[..3 * d],
        &hidden[..],
        "hidden vectors must be left intact"
    );
    let pos = ws.pos_logits[..cfg.n_pos].to_vec();
    let root = ws.root_logits[..cfg.n_roots].to_vec();

    ws.x.copy_within(2 * d..3 * d, 0);
    model.forward_head(1, Some(&[1]), None, &mut ws, Backend::Scalar);
    assert_eq!(&ws.pos_logits[..cfg.n_pos], &pos[..]);
    assert_eq!(&ws.root_logits[..cfg.n_roots], &root[..]);
}
