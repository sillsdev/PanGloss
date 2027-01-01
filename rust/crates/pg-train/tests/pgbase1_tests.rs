//! Self-contained pure-Rust unit and integration tests for `pg_train::pgbase1`.

use std::collections::BTreeMap;

use pg_train::pgbase1::{
    f16_to_f32, parse_pgbase1, validate_pgbase1, validate_pgbase1_file,
    validate_pgbase1_with_digest, PgBaseAffixInput, PgBaseDtype, PgBaseError, PgBaseModel,
    PgBaseTokenInput, CANONICAL_N_UFEAT, CANONICAL_N_UORD, CANONICAL_N_UPOS, CANONICAL_N_USLOT,
    DTYPE_F16, DTYPE_F32, FLAG_QK_NORM, LEIPZIG_BRIDGE_VERSION, MAGIC, MAX_META_BYTES, MAX_TENSORS,
    MAX_WEIGHT_BYTES, SCHEMA_DIGEST, SCHEMA_DIGEST_BYTES, SCHEMA_DIGEST_HEX, SCHEMA_VERSION,
    VERSION,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

/// Deterministic LCG producing small weights in `[-scale, scale]`.
struct Lcg(u64);

impl Lcg {
    fn next_f32(&mut self, scale: f32) -> f32 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        let u = ((self.0 >> 40) as f32) / ((1u32 << 24) as f32);
        (u * 2.0 - 1.0) * scale
    }

    fn vec(&mut self, len: usize, scale: f32) -> Vec<f32> {
        (0..len).map(|_| self.next_f32(scale)).collect()
    }
}

/// Pure-Rust IEEE-754 binary32 -> binary16 encoder (round-to-nearest-even) for test fixtures.
fn f32_to_f16_bits(v: f32) -> u16 {
    let bits = v.to_bits();
    let sign = ((bits >> 31) & 1) as u16;
    let exp = ((bits >> 23) & 0xff) as i32;
    let frac = bits & 0x007f_ffff;

    if exp == 0xff {
        return (sign << 15) | 0x7c00 | if frac != 0 { 0x0200 } else { 0 };
    }
    let e = exp - 127 + 15;
    if e >= 31 {
        return (sign << 15) | 0x7c00;
    }
    if e <= 0 {
        if e < -10 {
            return sign << 15;
        }
        let m = frac | 0x0080_0000;
        let shift = (14 - e) as u32;
        let round_bit = 1u32 << (shift - 1);
        let rest_mask = round_bit - 1;
        let mut h = (m >> shift) as u16;
        if (m & round_bit) != 0 && ((m & rest_mask) != 0 || (h & 1) != 0) {
            h += 1;
        }
        return (sign << 15) | h;
    }
    let round_bit = 1u32 << 12;
    let rest_mask = round_bit - 1;
    let mut h = ((e as u16) << 10) | ((frac >> 13) as u16);
    if (frac & round_bit) != 0 && ((frac & rest_mask) != 0 || (h & 1) != 0) {
        h += 1;
    }
    (sign << 15) | h
}

struct TestTensor {
    dtype: PgBaseDtype,
    ndim: u8,
    rows: usize,
    cols: usize,
    f32_data: Vec<f32>,
    raw_override: Option<Vec<u8>>,
}

impl TestTensor {
    fn f32_1d(data: Vec<f32>) -> Self {
        let rows = data.len();
        Self {
            dtype: PgBaseDtype::F32,
            ndim: 1,
            rows,
            cols: 1,
            f32_data: data,
            raw_override: None,
        }
    }

    fn matrix(rows: usize, cols: usize, data: Vec<f32>, dtype: PgBaseDtype) -> Self {
        assert_eq!(data.len(), rows * cols);
        Self {
            dtype,
            ndim: 2,
            rows,
            cols,
            f32_data: data,
            raw_override: None,
        }
    }
}

struct TestArchive {
    magic: [u8; 8],
    version: u32,
    flags: u32,
    schema_digest: [u8; 32],
    d_model: u32,
    n_layers: u32,
    n_heads: u32,
    d_ff: u32,
    n_upos: u32,
    n_ufeat: u32,
    n_uslot: u32,
    n_uord: u32,
    sem_dim: u32,
    dtype_code: u32,
    metadata: Value,
    tensors: BTreeMap<String, TestTensor>,
    meta_len_override: Option<u32>,
    n_tensors_override: Option<u32>,
    trailing_before_sha: Vec<u8>,
    corrupt_sha: bool,
    duplicate_first_tensor: bool,
    bad_utf8_tensor: bool,
}

impl TestArchive {
    fn new(qk_norm: bool, dtype: PgBaseDtype, seed: u64) -> Self {
        let d = 8usize;
        let n_layers = 2usize;
        let n_heads = 2usize;
        let hd = d / n_heads;
        let d_ff = 16usize;
        let sem_dim = 4usize;
        let mut rng = Lcg(seed);

        let mut tensors = BTreeMap::new();
        tensors.insert(
            "emb.w_sem_out".to_owned(),
            TestTensor::matrix(d, sem_dim, rng.vec(d * sem_dim, 0.25), dtype),
        );
        tensors.insert(
            "emb.upos".to_owned(),
            TestTensor::matrix(
                CANONICAL_N_UPOS,
                d,
                rng.vec(CANONICAL_N_UPOS * d, 0.25),
                dtype,
            ),
        );
        tensors.insert(
            "emb.root_upos".to_owned(),
            TestTensor::matrix(
                CANONICAL_N_UPOS,
                d,
                rng.vec(CANONICAL_N_UPOS * d, 0.25),
                dtype,
            ),
        );
        tensors.insert(
            "emb.ufeat".to_owned(),
            TestTensor::matrix(
                CANONICAL_N_UFEAT,
                d,
                rng.vec(CANONICAL_N_UFEAT * d, 0.25),
                dtype,
            ),
        );
        tensors.insert(
            "emb.uslot".to_owned(),
            TestTensor::matrix(
                CANONICAL_N_USLOT,
                d,
                rng.vec(CANONICAL_N_USLOT * d, 0.25),
                dtype,
            ),
        );
        tensors.insert(
            "emb.uord".to_owned(),
            TestTensor::matrix(
                CANONICAL_N_UORD,
                d,
                rng.vec(CANONICAL_N_UORD * d, 0.25),
                dtype,
            ),
        );
        tensors.insert("emb.mask".to_owned(), TestTensor::f32_1d(rng.vec(d, 0.5)));
        tensors.insert(
            "emb.norm".to_owned(),
            TestTensor::f32_1d((0..d).map(|i| 0.8 + 0.05 * i as f32).collect()),
        );

        for i in 0..n_layers {
            let p = format!("layer.{i}");
            tensors.insert(
                format!("{p}.norm1"),
                TestTensor::f32_1d((0..d).map(|j| 0.9 + 0.03 * j as f32).collect()),
            );
            tensors.insert(
                format!("{p}.qkv"),
                TestTensor::matrix(3 * d, d, rng.vec(3 * d * d, 0.2), dtype),
            );
            if qk_norm {
                tensors.insert(
                    format!("{p}.q_norm"),
                    TestTensor::f32_1d((0..hd).map(|j| 0.7 + 0.25 * j as f32).collect()),
                );
                tensors.insert(
                    format!("{p}.k_norm"),
                    TestTensor::f32_1d((0..hd).map(|j| 1.3 - 0.15 * j as f32).collect()),
                );
            }
            tensors.insert(
                format!("{p}.o_proj"),
                TestTensor::matrix(d, d, rng.vec(d * d, 0.2), dtype),
            );
            tensors.insert(
                format!("{p}.norm2"),
                TestTensor::f32_1d((0..d).map(|j| 0.85 + 0.04 * j as f32).collect()),
            );
            tensors.insert(
                format!("{p}.w_gate_up"),
                TestTensor::matrix(2 * d_ff, d, rng.vec(2 * d_ff * d, 0.2), dtype),
            );
            tensors.insert(
                format!("{p}.w_down"),
                TestTensor::matrix(d, d_ff, rng.vec(d * d_ff, 0.2), dtype),
            );
        }

        tensors.insert(
            "final_norm".to_owned(),
            TestTensor::f32_1d((0..d).map(|j| 1.0 + 0.02 * j as f32).collect()),
        );
        tensors.insert(
            "head.root_proj_w".to_owned(),
            TestTensor::matrix(d, d, rng.vec(d * d, 0.25), dtype),
        );
        tensors.insert(
            "head.upos_w".to_owned(),
            TestTensor::matrix(
                CANONICAL_N_UPOS,
                d,
                rng.vec(CANONICAL_N_UPOS * d, 0.25),
                dtype,
            ),
        );
        tensors.insert(
            "head.upos_b".to_owned(),
            TestTensor::f32_1d(rng.vec(CANONICAL_N_UPOS, 0.1)),
        );
        tensors.insert(
            "head.ufeat_w".to_owned(),
            TestTensor::matrix(
                CANONICAL_N_UFEAT,
                d,
                rng.vec(CANONICAL_N_UFEAT * d, 0.25),
                dtype,
            ),
        );
        tensors.insert(
            "head.ufeat_b".to_owned(),
            TestTensor::f32_1d(rng.vec(CANONICAL_N_UFEAT, 0.1)),
        );

        let metadata = json!({
            "schema_version": SCHEMA_VERSION,
            "schema_digest": SCHEMA_DIGEST,
            "rope_base": 10000.0,
            "norm_eps": 1e-6,
            "ufeat_counts": vec![1u64; CANONICAL_N_UFEAT],
            "uslot_counts": vec![2u64; CANONICAL_N_USLOT],
            "uord_counts": vec![3u64; CANONICAL_N_UORD],
            "leipzig_uv2": {
                "version": LEIPZIG_BRIDGE_VERSION,
                "upos_vocab": (0..CANONICAL_N_UPOS).map(|i| format!("U{i}")).collect::<Vec<_>>(),
                "ufeat_vocab": (0..CANONICAL_N_UFEAT).map(|i| format!("F{i}")).collect::<Vec<_>>(),
                "uslot_vocab": (0..CANONICAL_N_USLOT).map(|i| format!("S{i}")).collect::<Vec<_>>(),
                "uord_vocab": (0..CANONICAL_N_UORD).map(|i| format!("O{i}")).collect::<Vec<_>>(),
                "atoms": { "SG": ["NUM_SG"], "PL": ["NUM_PL"] },
                "mutex_axes": [["NUM_SG", "NUM_PL"]],
                "role_subj_tags": ["SM"],
                "role_obj_tags": ["OM"],
                "role_nc_prefixes": ["CL"],
                "role_clitic_tags": ["CLT"],
                "fusion_token_map": { "1SG": ["PERS_1", "NUM_SG"] }
            }
        });

        Self {
            magic: *MAGIC,
            version: VERSION,
            flags: if qk_norm { FLAG_QK_NORM } else { 0 },
            schema_digest: SCHEMA_DIGEST_BYTES,
            d_model: d as u32,
            n_layers: n_layers as u32,
            n_heads: n_heads as u32,
            d_ff: d_ff as u32,
            n_upos: CANONICAL_N_UPOS as u32,
            n_ufeat: CANONICAL_N_UFEAT as u32,
            n_uslot: CANONICAL_N_USLOT as u32,
            n_uord: CANONICAL_N_UORD as u32,
            sem_dim: sem_dim as u32,
            dtype_code: dtype.code(),
            metadata,
            tensors,
            meta_len_override: None,
            n_tensors_override: None,
            trailing_before_sha: Vec::new(),
            corrupt_sha: false,
            duplicate_first_tensor: false,
            bad_utf8_tensor: false,
        }
    }

    fn encode(&self) -> Vec<u8> {
        let mut buf = Vec::new();
        buf.extend_from_slice(&self.magic);
        buf.extend_from_slice(&self.version.to_le_bytes());
        buf.extend_from_slice(&self.flags.to_le_bytes());
        buf.extend_from_slice(&self.schema_digest);
        let extra = usize::from(self.duplicate_first_tensor);
        for v in [
            self.d_model,
            self.n_layers,
            self.n_heads,
            self.d_ff,
            self.n_upos,
            self.n_ufeat,
            self.n_uslot,
            self.n_uord,
            self.sem_dim,
            self.dtype_code,
            self.n_tensors_override
                .unwrap_or((self.tensors.len() + extra) as u32),
        ] {
            buf.extend_from_slice(&v.to_le_bytes());
        }
        let meta_bytes = serde_json::to_vec(&self.metadata).unwrap();
        let meta_len = self.meta_len_override.unwrap_or(meta_bytes.len() as u32);
        buf.extend_from_slice(&meta_len.to_le_bytes());
        buf.extend_from_slice(&meta_bytes);

        let write_tensor = |out: &mut Vec<u8>, name_bytes: &[u8], t: &TestTensor| {
            out.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
            out.extend_from_slice(name_bytes);
            out.push(t.dtype.code() as u8);
            out.push(t.ndim);
            out.extend_from_slice(&(t.rows as u32).to_le_bytes());
            out.extend_from_slice(&(t.cols as u32).to_le_bytes());
            if let Some(raw) = &t.raw_override {
                out.extend_from_slice(raw);
            } else {
                match t.dtype {
                    PgBaseDtype::F32 => {
                        for &v in &t.f32_data {
                            out.extend_from_slice(&v.to_le_bytes());
                        }
                    }
                    PgBaseDtype::F16 => {
                        for &v in &t.f32_data {
                            out.extend_from_slice(&f32_to_f16_bits(v).to_le_bytes());
                        }
                    }
                }
            }
        };

        for (idx, (name, t)) in self.tensors.iter().enumerate() {
            let nb = if self.bad_utf8_tensor && idx == 0 {
                vec![0xff, 0xfe]
            } else {
                name.as_bytes().to_vec()
            };
            write_tensor(&mut buf, &nb, t);
            if self.duplicate_first_tensor && idx == 0 {
                write_tensor(&mut buf, &nb, t);
            }
        }
        buf.extend_from_slice(&self.trailing_before_sha);
        let mut digest: [u8; 32] = Sha256::digest(&buf).into();
        if self.corrupt_sha {
            digest[0] ^= 0x01;
        }
        buf.extend_from_slice(&digest);
        buf
    }
}

fn sample_sequence() -> Vec<PgBaseTokenInput> {
    vec![
        PgBaseTokenInput {
            sem_vec: vec![0.2, -0.4, 0.8, -0.1],
            upos_id: 2,
            root_upos_id: 2,
            affixes: vec![],
            valid: true,
            masked: false,
        },
        PgBaseTokenInput {
            sem_vec: vec![-0.5, 0.3, 0.1, 0.7],
            upos_id: 11,
            root_upos_id: 11,
            affixes: vec![
                PgBaseAffixInput {
                    feat_ids: vec![0, -1, 12],
                    slot_id: 5,
                    ord_id: 5,
                    active: true,
                },
                PgBaseAffixInput {
                    feat_ids: vec![2],
                    slot_id: 4,
                    ord_id: 6,
                    active: false,
                },
            ],
            valid: true,
            masked: false,
        },
        PgBaseTokenInput {
            sem_vec: vec![0.1, 0.2, -0.3, 0.4],
            upos_id: 19,
            root_upos_id: 19,
            affixes: vec![PgBaseAffixInput {
                feat_ids: vec![29, 3],
                slot_id: 3,
                ord_id: 1,
                active: true,
            }],
            valid: true,
            masked: true,
        },
        PgBaseTokenInput {
            sem_vec: vec![0.0; 4],
            upos_id: 0,
            root_upos_id: 0,
            affixes: vec![],
            valid: false,
            masked: false,
        },
    ]
}

fn max_abs_diff(a: &[f32], b: &[f32]) -> f32 {
    assert_eq!(a.len(), b.len());
    a.iter()
        .zip(b.iter())
        .map(|(x, y)| (x - y).abs())
        .fold(0.0f32, f32::max)
}

#[test]
fn schema_digest_constant_matches_hex() {
    let hex: String = SCHEMA_DIGEST_BYTES
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    assert_eq!(hex, SCHEMA_DIGEST_HEX);
    assert_eq!(SCHEMA_DIGEST, format!("sha256:{SCHEMA_DIGEST_HEX}"));
}

#[test]
fn f16_decoder_handles_edge_cases_and_rejects_non_finite() {
    assert_eq!(f16_to_f32(0x0000).unwrap().to_bits(), 0.0f32.to_bits());
    assert_eq!(f16_to_f32(0x8000).unwrap().to_bits(), (-0.0f32).to_bits());

    // Smallest positive and negative subnormal: +/- 2^-24.
    let min_sub = 2.0f32.powi(-24);
    assert_eq!(f16_to_f32(0x0001).unwrap(), min_sub);
    assert_eq!(f16_to_f32(0x8001).unwrap(), -min_sub);

    // Largest subnormal: 1023 * 2^-24.
    assert_eq!(f16_to_f32(0x03ff).unwrap(), 1023.0 * min_sub);

    // Smallest positive normal: 2^-14.
    assert_eq!(f16_to_f32(0x0400).unwrap(), 2.0f32.powi(-14));

    // Standard normals.
    assert_eq!(f16_to_f32(0x3c00).unwrap(), 1.0);
    assert_eq!(f16_to_f32(0xbe00).unwrap(), -1.5);

    // Max finite magnitude: +/- 65504.0.
    assert_eq!(f16_to_f32(0x7bff).unwrap(), 65504.0);
    assert_eq!(f16_to_f32(0xfbff).unwrap(), -65504.0);

    // Inf and NaN must be rejected.
    assert!(f16_to_f32(0x7c00).is_none()); // +Inf
    assert!(f16_to_f32(0xfc00).is_none()); // -Inf
    assert!(f16_to_f32(0x7e00).is_none()); // qNaN
    assert!(f16_to_f32(0x7c01).is_none()); // sNaN
    assert!(f16_to_f32(0xffff).is_none()); // -NaN
}

#[test]
fn round_trip_fp32_and_fp16_for_both_qk_norm_modes() {
    let seq = sample_sequence();
    for qk_norm in [false, true] {
        let f32_bytes = TestArchive::new(qk_norm, PgBaseDtype::F32, 42).encode();
        let f16_bytes = TestArchive::new(qk_norm, PgBaseDtype::F16, 42).encode();

        let a32 = validate_pgbase1(&f32_bytes).expect("valid fp32 archive");
        let a16 = validate_pgbase1(&f16_bytes).expect("valid fp16 archive");
        assert_eq!(a32.config.qk_norm, qk_norm);
        assert_eq!(a16.config.qk_norm, qk_norm);
        assert_eq!(a32.config.dtype, PgBaseDtype::F32);
        assert_eq!(a16.config.dtype, PgBaseDtype::F16);
        assert!(a16.total_weight_bytes() < a32.total_weight_bytes());

        // File loader round-trip.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("base.pgbase1");
        std::fs::write(&path, &f32_bytes).unwrap();
        let from_file = validate_pgbase1_file(&path).expect("valid file load");
        assert_eq!(from_file.tensors.len(), a32.tensors.len());

        let m32 = PgBaseModel::from_bytes(&f32_bytes).unwrap();
        let m16 = PgBaseModel::from_bytes(&f16_bytes).unwrap();
        let o32 = m32.forward(&seq).unwrap();
        let o16 = m16.forward(&seq).unwrap();

        assert_eq!(o32.hidden.len(), seq.len() * 8);
        assert_eq!(o32.upos_logits.len(), seq.len() * CANONICAL_N_UPOS);
        assert_eq!(o32.ufeat_logits.len(), seq.len() * CANONICAL_N_UFEAT);
        assert_eq!(o32.root_h.len(), seq.len() * 8);

        assert!(max_abs_diff(&o32.hidden, &o16.hidden) < 5e-3);
        assert!(max_abs_diff(&o32.upos_logits, &o16.upos_logits) < 5e-3);
        assert!(max_abs_diff(&o32.ufeat_logits, &o16.ufeat_logits) < 5e-3);
        assert!(max_abs_diff(&o32.root_h, &o16.root_h) < 5e-3);
    }

    // Confirm QK-norm actually alters the forward pass when q_norm/k_norm are non-unit.
    let m_no_qk =
        PgBaseModel::from_bytes(&TestArchive::new(false, PgBaseDtype::F32, 42).encode()).unwrap();
    let m_qk =
        PgBaseModel::from_bytes(&TestArchive::new(true, PgBaseDtype::F32, 42).encode()).unwrap();
    let o_no = m_no_qk.forward(&seq).unwrap();
    let o_yes = m_qk.forward(&seq).unwrap();
    assert!(max_abs_diff(&o_no.hidden, &o_yes.hidden) > 1e-3);
}

#[test]
fn masking_padding_and_input_validation() {
    let model =
        PgBaseModel::from_bytes(&TestArchive::new(true, PgBaseDtype::F32, 99).encode()).unwrap();

    // Empty sequence returns empty outputs.
    let empty = model.forward(&[]).unwrap();
    assert_eq!(empty.seq_len, 0);
    assert!(empty.hidden.is_empty());

    // Changing an invalid key's embedding must not affect valid tokens' outputs.
    let seq_a = sample_sequence();
    let mut seq_b = sample_sequence();
    seq_b[3].sem_vec = vec![5.0, -3.0, 2.0, 1.0];
    seq_b[3].upos_id = 7;
    let oa = model.forward(&seq_a).unwrap();
    let ob = model.forward(&seq_b).unwrap();
    assert!(max_abs_diff(&oa.hidden[..24], &ob.hidden[..24]) < 1e-6);
    assert!(max_abs_diff(&oa.hidden[24..], &ob.hidden[24..]) > 1e-3);

    // Changing a masked token's sem_vec/upos must not change its output (emb.mask overrides).
    let mut seq_c = sample_sequence();
    seq_c[2].sem_vec = vec![9.0, 9.0, 9.0, 9.0];
    seq_c[2].upos_id = 1;
    let oc = model.forward(&seq_c).unwrap();
    assert_eq!(oa.hidden, oc.hidden);

    // All-invalid sequence fails cleanly.
    let mut all_invalid = sample_sequence();
    for tok in &mut all_invalid {
        tok.valid = false;
    }
    assert!(matches!(
        model.forward(&all_invalid),
        Err(PgBaseError::InvalidConfig(_))
    ));

    // Out-of-bounds indices fail cleanly.
    let mut bad_upos = sample_sequence();
    bad_upos[0].upos_id = CANONICAL_N_UPOS;
    assert!(matches!(
        model.forward(&bad_upos),
        Err(PgBaseError::InvalidConfig(_))
    ));

    let mut bad_sem = sample_sequence();
    bad_sem[0].sem_vec.pop();
    assert!(matches!(
        model.forward(&bad_sem),
        Err(PgBaseError::InvalidConfig(_))
    ));
}

#[test]
fn rejects_header_framing_and_integrity_errors() {
    assert!(matches!(
        validate_pgbase1(&[0u8; 10]),
        Err(PgBaseError::Truncated(_))
    ));

    let mut a = TestArchive::new(false, PgBaseDtype::F32, 1);
    a.magic = *b"PGMLM1\x00\x00";
    assert!(matches!(
        validate_pgbase1(&a.encode()),
        Err(PgBaseError::BadMagic)
    ));

    let mut a = TestArchive::new(false, PgBaseDtype::F32, 1);
    a.version = 2;
    assert!(matches!(
        validate_pgbase1(&a.encode()),
        Err(PgBaseError::UnsupportedVersion(2))
    ));

    let mut a = TestArchive::new(false, PgBaseDtype::F32, 1);
    a.flags = FLAG_QK_NORM | (1 << 3);
    assert!(matches!(
        validate_pgbase1(&a.encode()),
        Err(PgBaseError::UnknownFlags(8))
    ));

    let mut a = TestArchive::new(false, PgBaseDtype::F32, 1);
    a.dtype_code = 2;
    assert!(matches!(
        validate_pgbase1(&a.encode()),
        Err(PgBaseError::UnknownDtype(2))
    ));

    let mut a = TestArchive::new(false, PgBaseDtype::F32, 1);
    a.corrupt_sha = true;
    assert!(matches!(
        validate_pgbase1(&a.encode()),
        Err(PgBaseError::DigestMismatch)
    ));

    let mut a = TestArchive::new(false, PgBaseDtype::F32, 1);
    a.trailing_before_sha = vec![0xaa, 0xbb];
    assert!(matches!(
        validate_pgbase1(&a.encode()),
        Err(PgBaseError::TrailingBytes(2))
    ));

    let mut a = TestArchive::new(false, PgBaseDtype::F32, 1);
    a.meta_len_override = Some((MAX_META_BYTES + 1) as u32);
    assert!(matches!(
        validate_pgbase1(&a.encode()),
        Err(PgBaseError::MetadataTooLarge { .. })
    ));

    let mut a = TestArchive::new(false, PgBaseDtype::F32, 1);
    a.d_model = 0;
    assert!(matches!(
        validate_pgbase1(&a.encode()),
        Err(PgBaseError::InvalidConfig(_))
    ));

    let mut a = TestArchive::new(false, PgBaseDtype::F32, 1);
    a.n_heads = 3; // 8 not divisible by 3
    assert!(matches!(
        validate_pgbase1(&a.encode()),
        Err(PgBaseError::InvalidConfig(_))
    ));

    let mut a = TestArchive::new(false, PgBaseDtype::F32, 1);
    a.d_model = 6; // head_dim = 3 (odd)
    a.n_heads = 2;
    assert!(matches!(
        validate_pgbase1(&a.encode()),
        Err(PgBaseError::InvalidConfig(_))
    ));

    let mut a = TestArchive::new(false, PgBaseDtype::F32, 1);
    a.n_upos = 20;
    assert!(matches!(
        validate_pgbase1(&a.encode()),
        Err(PgBaseError::InvalidConfig(_))
    ));

    // validate_pgbase1_with_digest allows explicit non-canonical digest when header+meta match.
    let mut custom_digest = SCHEMA_DIGEST_BYTES;
    custom_digest[0] ^= 0xff;
    let custom_hex: String = custom_digest.iter().map(|b| format!("{b:02x}")).collect();
    let mut a = TestArchive::new(false, PgBaseDtype::F32, 1);
    a.schema_digest = custom_digest;
    assert!(matches!(
        validate_pgbase1(&a.encode()),
        Err(PgBaseError::SchemaDigestMismatch { .. })
    ));
    a.metadata["schema_digest"] = json!(format!("sha256:{custom_hex}"));
    assert!(validate_pgbase1_with_digest(&a.encode(), Some(&custom_digest)).is_ok());

    let missing_path = std::env::temp_dir().join("pgbase1_does_not_exist_9f8e7d6c.pgbase1");
    assert!(matches!(
        validate_pgbase1_file(&missing_path),
        Err(PgBaseError::Io { .. })
    ));
}

#[test]
fn rejects_metadata_errors() {
    // Metadata schema_digest disagrees with header.
    let mut a = TestArchive::new(false, PgBaseDtype::F32, 1);
    a.metadata["schema_digest"] = json!(format!("sha256:{}", "0".repeat(64)));
    assert!(matches!(
        validate_pgbase1(&a.encode()),
        Err(PgBaseError::SchemaDigestMismatch { .. })
    ));

    // Uppercase hex or missing prefix rejected.
    let mut a = TestArchive::new(false, PgBaseDtype::F32, 1);
    a.metadata["schema_digest"] = json!(SCHEMA_DIGEST_HEX);
    assert!(matches!(
        validate_pgbase1(&a.encode()),
        Err(PgBaseError::InvalidMetadata(_))
    ));

    // Wrong schema_version.
    let mut a = TestArchive::new(false, PgBaseDtype::F32, 1);
    a.metadata["schema_version"] = json!("pangloss-u-v1.0");
    assert!(matches!(
        validate_pgbase1(&a.encode()),
        Err(PgBaseError::InvalidMetadata(_))
    ));

    // Bad rope_base and norm_eps.
    let mut a = TestArchive::new(false, PgBaseDtype::F32, 1);
    a.metadata["rope_base"] = json!(0.5);
    assert!(matches!(
        validate_pgbase1(&a.encode()),
        Err(PgBaseError::InvalidMetadata(_))
    ));

    let mut a = TestArchive::new(false, PgBaseDtype::F32, 1);
    a.metadata["norm_eps"] = json!(0.0);
    assert!(matches!(
        validate_pgbase1(&a.encode()),
        Err(PgBaseError::InvalidMetadata(_))
    ));

    // Counts length mismatch.
    for (field, bad_len) in [
        ("ufeat_counts", CANONICAL_N_UFEAT - 1),
        ("uslot_counts", CANONICAL_N_USLOT + 1),
        ("uord_counts", CANONICAL_N_UORD - 1),
    ] {
        let mut a = TestArchive::new(false, PgBaseDtype::F32, 1);
        a.metadata[field] = json!(vec![0u64; bad_len]);
        assert!(
            matches!(
                validate_pgbase1(&a.encode()),
                Err(PgBaseError::InvalidMetadata(_))
            ),
            "{field} mismatch should fail"
        );
    }

    // Bad leipzig_uv2 version and empty atoms.
    let mut a = TestArchive::new(false, PgBaseDtype::F32, 1);
    a.metadata["leipzig_uv2"]["version"] = json!("leipzig-uv2-v0");
    assert!(matches!(
        validate_pgbase1(&a.encode()),
        Err(PgBaseError::InvalidMetadata(_))
    ));

    let mut a = TestArchive::new(false, PgBaseDtype::F32, 1);
    a.metadata["leipzig_uv2"]["atoms"] = json!({});
    assert!(matches!(
        validate_pgbase1(&a.encode()),
        Err(PgBaseError::InvalidMetadata(_))
    ));
}

#[test]
fn rejects_tensor_errors() {
    let mut a = TestArchive::new(false, PgBaseDtype::F32, 1);
    a.duplicate_first_tensor = true;
    assert!(matches!(
        validate_pgbase1(&a.encode()),
        Err(PgBaseError::DuplicateTensor(_))
    ));

    let mut a = TestArchive::new(false, PgBaseDtype::F32, 1);
    a.bad_utf8_tensor = true;
    assert!(matches!(
        validate_pgbase1(&a.encode()),
        Err(PgBaseError::InvalidUtf8)
    ));

    // 1D tensor stored as F16 rejected.
    let mut a = TestArchive::new(false, PgBaseDtype::F32, 1);
    let emb_norm = a.tensors.get_mut("emb.norm").unwrap();
    emb_norm.dtype = PgBaseDtype::F16;
    assert!(matches!(
        validate_pgbase1(&a.encode()),
        Err(PgBaseError::OneDimNotF32 { .. })
    ));

    // 1D tensor with cols != 1 rejected.
    let mut a = TestArchive::new(false, PgBaseDtype::F32, 1);
    let emb_norm = a.tensors.get_mut("emb.norm").unwrap();
    emb_norm.cols = 2;
    assert!(matches!(
        validate_pgbase1(&a.encode()),
        Err(PgBaseError::InvalidShape { .. })
    ));

    // Invalid ndim rejected.
    let mut a = TestArchive::new(false, PgBaseDtype::F32, 1);
    a.tensors.get_mut("emb.norm").unwrap().ndim = 3;
    assert!(matches!(
        validate_pgbase1(&a.encode()),
        Err(PgBaseError::InvalidNdim { ndim: 3, .. })
    ));

    // Non-finite F32 rejected.
    for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        let mut a = TestArchive::new(false, PgBaseDtype::F32, 1);
        a.tensors.get_mut("emb.norm").unwrap().f32_data[0] = bad;
        assert!(matches!(
            validate_pgbase1(&a.encode()),
            Err(PgBaseError::NonFiniteFloat { .. })
        ));
    }

    // Non-finite F16 rejected.
    for bad_bits in [0x7c00u16, 0xfc00u16, 0x7e00u16] {
        let mut a = TestArchive::new(false, PgBaseDtype::F16, 1);
        let t = a.tensors.get_mut("emb.w_sem_out").unwrap();
        let mut raw = Vec::with_capacity(t.f32_data.len() * 2);
        for (i, &v) in t.f32_data.iter().enumerate() {
            let bits = if i == 0 { bad_bits } else { f32_to_f16_bits(v) };
            raw.extend_from_slice(&bits.to_le_bytes());
        }
        t.raw_override = Some(raw);
        assert!(matches!(
            validate_pgbase1(&a.encode()),
            Err(PgBaseError::NonFiniteFloat { .. })
        ));
    }

    // delta_root tensor rejected (parsed ok, validation fails).
    for name in ["delta_root", "emb.delta_root", "delta_root.weight"] {
        let mut a = TestArchive::new(false, PgBaseDtype::F32, 1);
        a.tensors
            .insert(name.to_owned(), TestTensor::f32_1d(vec![0.0; 4]));
        let bytes = a.encode();
        assert!(parse_pgbase1(&bytes).is_ok());
        assert!(matches!(
            validate_pgbase1(&bytes),
            Err(PgBaseError::ForbiddenTensor(_))
        ));
    }

    // Missing required tensor rejected.
    let mut a = TestArchive::new(false, PgBaseDtype::F32, 1);
    a.tensors.remove("emb.norm");
    assert!(matches!(
        validate_pgbase1(&a.encode()),
        Err(PgBaseError::MissingTensor(_))
    ));

    // Wrong tensor shape rejected.
    let mut a = TestArchive::new(false, PgBaseDtype::F32, 1);
    a.tensors.insert(
        "emb.w_sem_out".to_owned(),
        TestTensor::matrix(8, 3, vec![0.0; 24], PgBaseDtype::F32),
    );
    assert!(matches!(
        validate_pgbase1(&a.encode()),
        Err(PgBaseError::ShapeMismatch { .. })
    ));

    // Missing q_norm/k_norm when FLAG_QK_NORM is set.
    let mut a = TestArchive::new(true, PgBaseDtype::F32, 1);
    a.tensors.remove("layer.0.q_norm");
    assert!(matches!(
        validate_pgbase1(&a.encode()),
        Err(PgBaseError::MissingTensor(_))
    ));

    // Unexpected q_norm/k_norm when FLAG_QK_NORM is clear.
    let mut a = TestArchive::new(false, PgBaseDtype::F32, 1);
    a.tensors.insert(
        "layer.0.q_norm".to_owned(),
        TestTensor::f32_1d(vec![1.0; 4]),
    );
    assert!(matches!(
        validate_pgbase1(&a.encode()),
        Err(PgBaseError::UnexpectedQkNorm(_))
    ));

    // Verify wire dtype constants match spec.
    assert_eq!(DTYPE_F32, 0);
    assert_eq!(DTYPE_F16, 1);
}

#[test]
fn golden_pytorch_parity_qk_norm_off_and_on() {
    // Generated by PyTorch UniversalMorphEnhancer on TestArchive::new(qk_norm, F32, 42) + sample_sequence().
    const GOLDEN_NO_QK_HIDDEN: [f32; 32] = [
        3.831579e-01,
        -1.392261e+00,
        -1.150821e+00,
        6.715707e-01,
        -1.139219e+00,
        -1.682323e+00,
        -3.197197e-01,
        -1.039223e+00,
        -8.857815e-02,
        4.543527e-01,
        -1.494179e+00,
        -5.153386e-03,
        -4.518887e-01,
        3.220873e-01,
        -1.005417e+00,
        2.461689e+00,
        -1.435843e+00,
        -2.065311e+00,
        1.060324e-01,
        -9.05389e-01,
        2.501421e-01,
        -3.555302e-01,
        8.099736e-01,
        7.363938e-01,
        -8.3556e-01,
        -4.953177e-01,
        -9.489414e-01,
        1.007019e+00,
        -6.705067e-01,
        5.06186e-01,
        1.95138e+00,
        1.485553e+00,
    ];
    const GOLDEN_NO_QK_ROOT_H: [f32; 32] = [
        -6.935722e-01,
        5.968822e-01,
        1.366537e-01,
        -1.821331e-01,
        6.647071e-01,
        -5.244427e-01,
        -1.180935e-02,
        -7.977139e-01,
        2.536693e-01,
        7.566166e-01,
        -3.066601e-01,
        -1.217513e-01,
        5.417844e-01,
        -2.733105e-01,
        1.319037e-01,
        6.530221e-01,
        2.326096e-01,
        2.898486e-01,
        -1.228578e-01,
        -8.784761e-02,
        4.634892e-01,
        2.110083e-01,
        -2.157779e-01,
        -3.961936e-01,
        5.314991e-01,
        1.229579e-01,
        -5.459023e-01,
        -2.786531e-01,
        9.934477e-01,
        -1.834744e-02,
        -3.108671e-01,
        1.119022e-01,
    ];
    const GOLDEN_NO_QK_UPOS_TOK1: [f32; 21] = [
        -1.279133e-01,
        -5.652915e-01,
        -2.316839e-01,
        -6.541747e-01,
        1.345193e-01,
        -8.313307e-01,
        2.047653e-02,
        1.217854e-01,
        5.840771e-01,
        2.569235e-01,
        4.144883e-01,
        -4.979802e-01,
        5.905339e-01,
        -4.457003e-01,
        1.162897e+00,
        1.533143e-01,
        5.542804e-01,
        8.360349e-01,
        -1.822262e-01,
        2.196281e-01,
        -9.723961e-02,
    ];
    const GOLDEN_NO_QK_UFEAT_FIRST12_TOK1: [f32; 12] = [
        -4.287711e-01,
        -2.361628e-01,
        -3.904995e-01,
        -5.055642e-01,
        4.452467e-05,
        -4.067297e-01,
        1.961953e-01,
        -2.986436e-01,
        1.679048e-01,
        4.856302e-01,
        2.755555e-01,
        1.834527e-01,
    ];
    const GOLDEN_NO_QK_UFEAT_SPOT: [f32; 3] = [1.016929e-01, -7.357378e-01, -3.057652e-02];

    const GOLDEN_QK_HIDDEN: [f32; 32] = [
        4.516022e-01,
        -1.424223e+00,
        -1.257621e+00,
        4.975041e-01,
        -1.221842e+00,
        -1.550702e+00,
        -2.759855e-01,
        -1.042246e+00,
        -1.173819e-01,
        4.405489e-01,
        -1.43401e+00,
        5.231036e-02,
        -4.449061e-01,
        3.108258e-01,
        -9.913535e-01,
        2.513945e+00,
        -1.328125e+00,
        -2.065939e+00,
        2.127677e-01,
        -9.21813e-01,
        8.560481e-02,
        -6.957164e-01,
        9.255641e-01,
        5.656784e-01,
        -7.423959e-01,
        -5.832839e-01,
        -9.950595e-01,
        9.100077e-01,
        -7.470194e-01,
        5.237778e-01,
        1.930176e+00,
        1.527006e+00,
    ];
    const GOLDEN_QK_ROOT_H: [f32; 32] = [
        -6.819574e-01,
        6.558461e-01,
        1.553371e-01,
        -2.109211e-01,
        7.264446e-01,
        -5.094092e-01,
        -9.471956e-02,
        -7.655259e-01,
        2.720542e-01,
        7.41201e-01,
        -3.182492e-01,
        -1.308484e-01,
        5.400676e-01,
        -2.684268e-01,
        1.601338e-01,
        6.422714e-01,
        2.000813e-01,
        2.277647e-01,
        -1.439923e-01,
        -9.961119e-02,
        4.968398e-01,
        2.145178e-01,
        -1.807629e-01,
        -5.405193e-01,
        5.358843e-01,
        1.814147e-01,
        -5.253344e-01,
        -3.189521e-01,
        1.056193e+00,
        -2.929136e-02,
        -3.259193e-01,
        9.758333e-02,
    ];
    const GOLDEN_QK_UPOS_TOK1: [f32; 21] = [
        -1.519528e-01,
        -5.457075e-01,
        -2.393808e-01,
        -6.711367e-01,
        1.327005e-01,
        -8.278676e-01,
        4.232228e-02,
        1.458806e-01,
        5.71538e-01,
        2.516699e-01,
        3.906321e-01,
        -5.027936e-01,
        5.745026e-01,
        -4.526373e-01,
        1.168821e+00,
        1.185818e-01,
        5.651243e-01,
        8.406166e-01,
        -2.051528e-01,
        2.290928e-01,
        -9.735847e-02,
    ];
    const GOLDEN_QK_UFEAT_FIRST12_TOK1: [f32; 12] = [
        -4.268678e-01,
        -2.648471e-01,
        -3.917274e-01,
        -4.976569e-01,
        3.097862e-02,
        -4.073611e-01,
        1.828849e-01,
        -2.82358e-01,
        1.719505e-01,
        5.163255e-01,
        3.022683e-01,
        1.707296e-01,
    ];
    const GOLDEN_QK_UFEAT_SPOT: [f32; 3] = [6.884655e-02, -7.446376e-01, -6.100573e-02];

    let seq = sample_sequence();
    for (qk_norm, g_hid, g_root, g_upos, g_ufeat12, g_spot) in [
        (
            false,
            &GOLDEN_NO_QK_HIDDEN,
            &GOLDEN_NO_QK_ROOT_H,
            &GOLDEN_NO_QK_UPOS_TOK1,
            &GOLDEN_NO_QK_UFEAT_FIRST12_TOK1,
            &GOLDEN_NO_QK_UFEAT_SPOT,
        ),
        (
            true,
            &GOLDEN_QK_HIDDEN,
            &GOLDEN_QK_ROOT_H,
            &GOLDEN_QK_UPOS_TOK1,
            &GOLDEN_QK_UFEAT_FIRST12_TOK1,
            &GOLDEN_QK_UFEAT_SPOT,
        ),
    ] {
        let model =
            PgBaseModel::from_bytes(&TestArchive::new(qk_norm, PgBaseDtype::F32, 42).encode())
                .unwrap();
        assert_eq!(model.config().qk_norm, qk_norm);
        let out = model.forward(&seq).unwrap();
        assert!(max_abs_diff(&out.hidden, g_hid) <= 1e-5);
        assert!(max_abs_diff(&out.root_h, g_root) <= 1e-5);
        assert!(
            max_abs_diff(
                &out.upos_logits[CANONICAL_N_UPOS..2 * CANONICAL_N_UPOS],
                g_upos
            ) <= 1e-5
        );
        assert!(
            max_abs_diff(
                &out.ufeat_logits[CANONICAL_N_UFEAT..CANONICAL_N_UFEAT + 12],
                g_ufeat12
            ) <= 1e-5
        );
        let spot = [
            out.ufeat_logits[2 * CANONICAL_N_UFEAT + CANONICAL_N_UFEAT - 1],
            out.ufeat_logits[0],
            out.ufeat_logits[3 * CANONICAL_N_UFEAT + 40],
        ];
        assert!(max_abs_diff(&spot, g_spot) <= 1e-5);
    }
}

#[test]
fn rejects_bounds_overflow_and_leipzig_vocab_mismatches() {
    // MAX_TENSORS + 1 in header rejected before parsing tensor table.
    let mut a = TestArchive::new(false, PgBaseDtype::F32, 1);
    a.n_tensors_override = Some((MAX_TENSORS + 1) as u32);
    assert!(matches!(
        validate_pgbase1(&a.encode()),
        Err(PgBaseError::InvalidConfig(_))
    ));

    // WeightBytesTooLarge rejected before reading payload bytes.
    let mut a = TestArchive::new(false, PgBaseDtype::F32, 1);
    a.tensors.insert(
        "huge".to_owned(),
        TestTensor {
            dtype: PgBaseDtype::F32,
            ndim: 2,
            rows: 65_536,
            cols: 1024,
            f32_data: Vec::new(),
            raw_override: Some(Vec::new()),
        },
    );
    assert!(matches!(
        validate_pgbase1(&a.encode()),
        Err(PgBaseError::WeightBytesTooLarge { max, .. }) if max == MAX_WEIGHT_BYTES
    ));

    // Element-count multiplication overflow rejected.
    let mut a = TestArchive::new(false, PgBaseDtype::F32, 1);
    a.tensors.insert(
        "overflow".to_owned(),
        TestTensor {
            dtype: PgBaseDtype::F32,
            ndim: 2,
            rows: u32::MAX as usize,
            cols: 2,
            f32_data: Vec::new(),
            raw_override: Some(Vec::new()),
        },
    );
    assert!(matches!(
        validate_pgbase1(&a.encode()),
        Err(PgBaseError::InvalidShape { .. } | PgBaseError::WeightBytesTooLarge { .. })
    ));

    // leipzig_uv2 vocab-length mismatch rejected for each table.
    for field in ["upos_vocab", "ufeat_vocab", "uslot_vocab", "uord_vocab"] {
        let mut a = TestArchive::new(false, PgBaseDtype::F32, 1);
        a.metadata["leipzig_uv2"][field]
            .as_array_mut()
            .unwrap()
            .pop();
        assert!(
            matches!(
                validate_pgbase1(&a.encode()),
                Err(PgBaseError::InvalidMetadata(_))
            ),
            "leipzig_uv2.{field} mismatch should fail"
        );
    }
}

#[test]
fn forward_batch_bidirectional_and_inactive_affix_behavior() {
    let model =
        PgBaseModel::from_bytes(&TestArchive::new(true, PgBaseDtype::F32, 77).encode()).unwrap();
    let seq1 = sample_sequence();
    let mut seq2 = sample_sequence();
    seq2[0].sem_vec = vec![-0.3, 0.7, -0.2, 0.5];
    seq2[1].masked = true;

    // Empty batch and multi-sequence batch match single-sequence forward outputs.
    assert!(model.forward_batch(&[]).unwrap().is_empty());
    let batch_out = model.forward_batch(&[seq1.clone(), seq2.clone()]).unwrap();
    assert_eq!(batch_out.len(), 2);
    assert_eq!(batch_out[0], model.forward(&seq1).unwrap());
    assert_eq!(batch_out[1], model.forward(&seq2).unwrap());

    // Bidirectional attention: changing token 0 affects token 1 and vice versa.
    let base = model.forward(&seq1).unwrap();
    let mut mod0 = seq1.clone();
    mod0[0].sem_vec[0] += 1.0;
    let out0 = model.forward(&mod0).unwrap();
    assert!(max_abs_diff(&base.hidden[8..16], &out0.hidden[8..16]) > 1e-4);

    let mut mod1 = seq1.clone();
    mod1[1].sem_vec[0] -= 1.0;
    let out1 = model.forward(&mod1).unwrap();
    assert!(max_abs_diff(&base.hidden[..8], &out1.hidden[..8]) > 1e-4);

    // Inactive affix fields are ignored (do not alter embedding or affix count scaling).
    let mut mod_inactive = seq1.clone();
    mod_inactive[1].affixes[1].feat_ids = vec![999];
    mod_inactive[1].affixes[1].slot_id = 999;
    mod_inactive[1].affixes[1].ord_id = 999;
    let out_inactive = model.forward(&mod_inactive).unwrap();
    assert_eq!(base.hidden, out_inactive.hidden);
    assert_eq!(base.upos_logits, out_inactive.upos_logits);
    assert_eq!(base.ufeat_logits, out_inactive.ufeat_logits);
    assert_eq!(base.root_h, out_inactive.root_h);
}
