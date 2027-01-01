//! CI-hermetic parity and round-trip tests for `leipzig-uv2-v1`, algebraic `PGBASE1 -> TargetC43` collapse, and `PGMLM1` v1 export.

use pg_morphlm::format::{Archive, TensorData, FLAG_QK_NORM, FLAG_TIE_ROOT_OUT};
use pg_morphlm::{Backend, MorphLm, Precision, ReadingInput, Workspace};
use pg_train::pgbase1::{
    collapse_pgbase1_to_target, export_pgmlm1_bytes, export_pgmlm1_file, has_guid,
    validate_pgbase1, AffixComposeMode, CollapseConfig, CollapseError, LeipzigBridge,
    LeipzigUv2Table, PgBaseArchive, PgMlm1Dtype, PgMlm1ExportOptions, TargetInventory, TargetMorph,
    TargetPos, TargetSlot,
};
use serde::Deserialize;

const TINY_PGBASE1: &[u8] = include_bytes!("fixtures/tiny_base.pgbase1");
const LEIPZIG_CASES_JSON: &str = include_str!("fixtures/leipzig_cases.json");
const COLLAPSE_PARITY_JSON: &str = include_str!("fixtures/collapse_parity.json");

#[derive(Deserialize)]
struct LeipzigFixtureFile {
    cases: Vec<LeipzigCase>,
}

#[derive(Deserialize)]
struct LeipzigCase {
    gloss: String,
    slot: String,
    feats: Vec<String>,
    slot_class: String,
    conflicts_dropped: usize,
    skipped_guid: bool,
    is_noun_class: bool,
    dropped_axes: Vec<usize>,
}

#[derive(Deserialize)]
struct CollapseParityFixture {
    ufeat_counts: Vec<u64>,
    sem_vecs: Vec<Vec<f32>>,
    sum_tensors: std::collections::BTreeMap<String, serde_json::Value>,
    inv_sqrt_tensors: std::collections::BTreeMap<String, serde_json::Value>,
    pgmlm1_f32_bytes: usize,
    pgmlm1_i8_bytes: usize,
    tense_pst_idx: usize,
    num_sg_idx: usize,
    num_pl_idx: usize,
    pers_1_idx: usize,
}

fn flatten_json_f32(v: &serde_json::Value) -> Vec<f32> {
    let mut out = Vec::new();
    fn rec(val: &serde_json::Value, out: &mut Vec<f32>) {
        match val {
            serde_json::Value::Number(n) => out.push(n.as_f64().unwrap() as f32),
            serde_json::Value::Array(arr) => {
                for item in arr {
                    rec(item, out);
                }
            }
            other => panic!("unexpected JSON value in tensor fixture: {other}"),
        }
    }
    rec(v, &mut out);
    out
}

fn max_abs_diff(a: &[f32], b: &[f32]) -> f32 {
    assert_eq!(a.len(), b.len(), "slice length mismatch");
    a.iter()
        .zip(b.iter())
        .map(|(&x, &y)| (x - y).abs())
        .fold(0.0f32, f32::max)
}

fn cosine_sim(a: &[f32], b: &[f32]) -> f32 {
    assert_eq!(a.len(), b.len(), "slice length mismatch");
    let (mut dot, mut na, mut nb) = (0.0f64, 0.0f64, 0.0f64);
    for (&x, &y) in a.iter().zip(b.iter()) {
        dot += (x as f64) * (y as f64);
        na += (x as f64) * (x as f64);
        nb += (y as f64) * (y as f64);
    }
    (dot / (na.sqrt() * nb.sqrt() + 1e-12)) as f32
}

fn load_tiny_archive() -> PgBaseArchive {
    validate_pgbase1(TINY_PGBASE1).expect("tiny_base.pgbase1 must validate")
}

fn load_collapse_fixture() -> CollapseParityFixture {
    serde_json::from_str(COLLAPSE_PARITY_JSON).expect("collapse_parity.json must parse")
}

fn parity_inventory(fix: &CollapseParityFixture) -> TargetInventory {
    TargetInventory {
        pos: vec![
            TargetPos::new("<PAD>"),
            TargetPos::new("<UNK>"),
            TargetPos::new("n"),
            TargetPos::new("v"),
            TargetPos::new("adj"),
        ],
        roots: vec![
            "<PAD>".to_owned(),
            "<UNK>".to_owned(),
            "run".to_owned(),
            "dog".to_owned(),
            "zero".to_owned(),
        ],
        morphs: vec![
            TargetMorph::with_feat_ids("<PAD>", vec![]),
            TargetMorph::with_feat_ids("<UNK>", vec![]),
            TargetMorph::with_feat_ids("m_sg", vec![fix.num_sg_idx]),
            TargetMorph::with_feat_ids("m_pl", vec![fix.num_pl_idx]),
            TargetMorph::with_feat_ids(
                "m_1sg_pst",
                vec![fix.pers_1_idx, fix.num_sg_idx, fix.tense_pst_idx],
            ),
            TargetMorph::with_feat_ids("m_rare", vec![82]),
            TargetMorph::with_feat_ids("m_unmap", vec![]),
        ],
        slots: vec![
            TargetSlot::new("<PAD>"),
            TargetSlot::new("<UNK>"),
            TargetSlot::with_uslot_id("S-SM|pre", 1), // AGR_SUBJ = 1 (matches Python slot_map)
            TargetSlot::with_uslot_id("S-NUM|suf", 5), // NUM_GEN = 5
        ],
        excl_slices: vec![(0, 4)],
        excl_slot_morphs: vec![vec![2, 3, 5]], // m_sg, m_pl, m_rare
        rep_morphs: vec![4, 6],                // m_1sg_pst, m_unmap
        ord_map: None,
    }
}

fn parity_sem_vecs(fix: &CollapseParityFixture) -> Vec<Option<Vec<f32>>> {
    fix.sem_vecs
        .iter()
        .enumerate()
        .map(|(i, v)| {
            if i == 0 || i == 4 {
                None
            } else {
                Some(v.clone())
            }
        })
        .collect()
}

#[test]
fn leipzig_tier1_matches_python_reference_across_63_edge_cases() {
    let arch = load_tiny_archive();
    let bridge = LeipzigBridge::new(&arch.metadata.leipzig_uv2).expect("valid bundle table");
    let fix: LeipzigFixtureFile =
        serde_json::from_str(LEIPZIG_CASES_JSON).expect("leipzig_cases.json must parse");
    assert_eq!(fix.cases.len(), 63);

    for (idx, case) in fix.cases.iter().enumerate() {
        let got = bridge.parse_gloss(&case.gloss, &case.slot);
        assert_eq!(
            got.feats, case.feats,
            "case #{idx} ({:?}, slot={:?}) feats mismatch",
            case.gloss, case.slot
        );
        assert_eq!(
            got.slot_class, case.slot_class,
            "case #{idx} ({:?}, slot={:?}) slot_class mismatch",
            case.gloss, case.slot
        );
        assert_eq!(
            got.conflicts_dropped, case.conflicts_dropped,
            "case #{idx} ({:?}) conflicts_dropped mismatch",
            case.gloss
        );
        assert_eq!(
            got.skipped_guid, case.skipped_guid,
            "case #{idx} ({:?}) skipped_guid mismatch",
            case.gloss
        );
        assert_eq!(
            got.is_noun_class, case.is_noun_class,
            "case #{idx} ({:?}) is_noun_class mismatch",
            case.gloss
        );
        assert_eq!(
            got.dropped_axes, case.dropped_axes,
            "case #{idx} ({:?}) dropped_axes mismatch",
            case.gloss
        );
    }

    assert!(has_guid(
        "prefix-12345678-1234-1234-1234-123456789abc-suffix"
    ));
    assert!(!has_guid("SG.PL.1SG"));
}

#[test]
fn leipzig_bridge_rejects_corrupt_tables() {
    let arch = load_tiny_archive();
    let base: LeipzigUv2Table = arch.metadata.leipzig_uv2;

    let mut bad_ver = base.clone();
    bad_ver.version = "leipzig-uv2-v0".to_owned();
    assert!(LeipzigBridge::new(&bad_ver).is_err());

    let mut empty_atoms = base.clone();
    empty_atoms.atoms.clear();
    assert!(LeipzigBridge::new(&empty_atoms).is_err());

    let mut bad_feat = base.clone();
    bad_feat
        .atoms
        .insert("BOGUS".to_owned(), vec!["NO_SUCH_FEAT".to_owned()]);
    assert!(LeipzigBridge::new(&bad_feat).is_err());

    let mut dup_vocab = base.clone();
    dup_vocab.ufeat_vocab[1] = dup_vocab.ufeat_vocab[0].clone();
    assert!(LeipzigBridge::new(&dup_vocab).is_err());

    let mut no_unk = base.clone();
    no_unk.upos_vocab.retain(|t| t != "UNK");
    assert!(LeipzigBridge::new(&no_unk).is_err());

    let mut no_mod_deriv = base.clone();
    no_mod_deriv.uslot_vocab.retain(|t| t != "MOD_DERIV");
    assert!(LeipzigBridge::new(&no_mod_deriv).is_err());

    let mut empty_nc = base.clone();
    empty_nc.role_nc_prefixes.push(String::new());
    assert!(LeipzigBridge::new(&empty_nc).is_err());

    let mut empty_fusion = base;
    empty_fusion
        .fusion_token_map
        .insert(String::new(), vec!["NUM_SG".to_owned()]);
    assert!(LeipzigBridge::new(&empty_fusion).is_err());
}

#[test]
fn collapse_matches_python_reference_for_sum_and_inv_sqrt_modes() {
    let arch = load_tiny_archive();
    let fix = load_collapse_fixture();
    let inv = parity_inventory(&fix);
    let sem_vecs = parity_sem_vecs(&fix);

    // 1. Legacy sum mode (leipzig_seed = false, no random noise).
    let cfg_sum = CollapseConfig {
        max_seq_len: 16,
        seed: 123,
        min_ufeat_count: 100,
        leipzig_seed: false,
        affix_compose: Some(AffixComposeMode::Sum),
        unmapped_std: 0.0,
        tie_jitter_std: 0.0,
        use_ufeat_counts: true,
        ufeat_counts_override: Some(fix.ufeat_counts.clone()),
    };
    let collapsed_sum =
        collapse_pgbase1_to_target(&arch, &inv, &sem_vecs, &cfg_sum).expect("sum collapse ok");
    assert_eq!(collapsed_sum.stats.n_masked_ufeat, 2);
    assert_eq!(collapsed_sum.stats.n_active_ufeat, arch.config.n_ufeat - 2);
    assert_eq!(collapsed_sum.stats.n_roots_with_sem, 3);
    assert_eq!(collapsed_sum.stats.n_roots_without_sem, 2);

    for (name, expected_val) in &fix.sum_tensors {
        let expected = flatten_json_f32(expected_val);
        let got = &collapsed_sum.tensors[name].data;
        let diff = max_abs_diff(got, &expected);
        assert!(
            diff < 1e-6,
            "sum mode tensor {name} max_abs_diff={diff} exceeds 1e-6"
        );
    }

    // 2. ADR 0003 inv_sqrt mode (leipzig_seed = true, zeroed excl_b, mean rep_b).
    let cfg_inv = CollapseConfig {
        leipzig_seed: true,
        affix_compose: Some(AffixComposeMode::InvSqrt),
        ..cfg_sum
    };
    let collapsed_inv =
        collapse_pgbase1_to_target(&arch, &inv, &sem_vecs, &cfg_inv).expect("inv_sqrt collapse ok");

    for (name, expected_val) in &fix.inv_sqrt_tensors {
        let expected = flatten_json_f32(expected_val);
        let got = &collapsed_inv.tensors[name].data;
        let diff = max_abs_diff(got, &expected);
        assert!(
            diff < 1e-6,
            "inv_sqrt mode tensor {name} max_abs_diff={diff} exceeds 1e-6"
        );
    }
    // Mapped rows of head.excl_b must be strictly zero under leipzig_seed.
    assert!(collapsed_inv.tensors["head.excl_b"]
        .data
        .iter()
        .all(|&b| b == 0.0));
}

#[test]
fn collapse_adr0003_jitter_unmapped_init_and_zero_pad() {
    let arch = load_tiny_archive();
    let d = arch.config.d_model;
    let sem_dim = arch.config.sem_dim;

    let inv = TargetInventory {
        pos: vec![TargetPos::new("<PAD>"), TargetPos::new("n")],
        roots: vec!["<PAD>".to_owned(), "r_with".to_owned(), "r_none".to_owned()],
        morphs: vec![
            TargetMorph::with_feat_ids("<PAD>", vec![]),
            TargetMorph::with_feat_ids("<UNK>", vec![]),
            TargetMorph::from_gloss("m_pl_a", "PL", ""), // NUM_PL=2 has count 100 >= 100 in fixture
            TargetMorph::from_gloss("m_pl_b", "PL", ""),
            TargetMorph::from_gloss("m_guid", "12345678-1234-1234-1234-123456789abc", ""),
        ],
        slots: vec![TargetSlot::new("<PAD>"), TargetSlot::new("S-NUM|suf")],
        excl_slices: vec![(0, 3)],
        excl_slot_morphs: vec![vec![2, 4]],
        rep_morphs: vec![3, 4],
        ord_map: None,
    };
    let sem_vecs = vec![
        Some(vec![1.0f32; sem_dim]), // row 0 (<PAD>) must remain strictly zero
        Some(vec![0.1f32; sem_dim]),
        None,
    ];
    let cfg = CollapseConfig {
        seed: 42,
        leipzig_seed: true,
        unmapped_std: 0.02,
        tie_jitter_std: 0.005,
        ..CollapseConfig::default()
    };
    let m1 = collapse_pgbase1_to_target(&arch, &inv, &sem_vecs, &cfg).unwrap();
    let m1_dup = collapse_pgbase1_to_target(&arch, &inv, &sem_vecs, &cfg).unwrap();
    let m2 =
        collapse_pgbase1_to_target(&arch, &inv, &sem_vecs, &CollapseConfig { seed: 99, ..cfg })
            .unwrap();

    // Determinism & seed sensitivity.
    assert_eq!(
        m1.tensors["emb.morph"].data,
        m1_dup.tensors["emb.morph"].data
    );
    assert_ne!(m1.tensors["emb.morph"].data, m2.tensors["emb.morph"].data);

    // Pad and None root rows are strictly zero.
    let e_root = &m1.tensors["emb.root"].data;
    assert!(e_root[..d].iter().all(|&v| v == 0.0));
    assert!(e_root[d..2 * d].iter().any(|&v| v != 0.0));
    assert!(e_root[2 * d..3 * d].iter().all(|&v| v == 0.0));

    // <PAD> and <UNK> morph rows stay zero; colliding SG rows differ due to jitter; GUID row gets N(0, 0.02^2).
    let e_morph = &m1.tensors["emb.morph"].data;
    assert!(e_morph[..d].iter().all(|&v| v == 0.0));
    assert!(e_morph[d..2 * d].iter().all(|&v| v == 0.0));
    assert_ne!(&e_morph[2 * d..3 * d], &e_morph[3 * d..4 * d]);
    assert!(e_morph[4 * d..5 * d].iter().any(|&v| v != 0.0));
    assert_eq!(m1.stats.n_collision_morphs, 2);
    assert_eq!(m1.stats.n_unmapped_morphs, 1);

    // Absent excl_head row (0) stays strictly zero.
    assert!(m1.tensors["head.excl_w"].data[..d]
        .iter()
        .all(|&v| v == 0.0));
    assert_eq!(m1.tensors["head.excl_b"].data[0], 0.0);
    // Unmapped excl_head row (2) gets non-zero random init and zero bias.
    assert!(m1.tensors["head.excl_w"].data[2 * d..3 * d]
        .iter()
        .any(|&v| v != 0.0));
    assert_eq!(m1.tensors["head.excl_b"].data[2], 0.0);
}

#[test]
fn collapse_rejects_invalid_inventories_and_non_finite_sem_vecs() {
    let arch = load_tiny_archive();
    let fix = load_collapse_fixture();
    let base_inv = parity_inventory(&fix);
    let base_sem = parity_sem_vecs(&fix);
    let cfg = CollapseConfig::default();

    // Wrong sem_vec dim.
    let mut bad_sem = base_sem.clone();
    bad_sem[1] = Some(vec![0.0; arch.config.sem_dim + 1]);
    assert!(matches!(
        collapse_pgbase1_to_target(&arch, &base_inv, &bad_sem, &cfg),
        Err(CollapseError::InvalidSemVec { root_index: 1, .. })
    ));

    // NaN sem_vec.
    let mut nan_sem = base_sem.clone();
    nan_sem[2] = Some(vec![f32::NAN; arch.config.sem_dim]);
    assert!(matches!(
        collapse_pgbase1_to_target(&arch, &base_inv, &nan_sem, &cfg),
        Err(CollapseError::InvalidSemVec { root_index: 2, .. })
    ));

    // Overlapping excl_slices.
    let mut ov_inv = base_inv.clone();
    ov_inv.excl_slices = vec![(0, 3), (2, 4)];
    ov_inv.excl_slot_morphs = vec![vec![2, 3], vec![5]];
    assert!(matches!(
        collapse_pgbase1_to_target(&arch, &ov_inv, &base_sem, &cfg),
        Err(CollapseError::InvalidInventory(_))
    ));

    // Out-of-range morph ID in rep_morphs.
    let mut bad_rep = base_inv.clone();
    bad_rep.rep_morphs = vec![99];
    assert!(matches!(
        collapse_pgbase1_to_target(&arch, &bad_rep, &base_sem, &cfg),
        Err(CollapseError::InvalidInventory(_))
    ));

    // Wrong ufeat_counts length.
    let bad_counts_cfg = CollapseConfig {
        ufeat_counts_override: Some(vec![10; 3]),
        ..cfg.clone()
    };
    assert!(matches!(
        collapse_pgbase1_to_target(&arch, &base_inv, &base_sem, &bad_counts_cfg),
        Err(CollapseError::InvalidConfig(_))
    ));

    // Bad ord_map length.
    let mut bad_ord = base_inv.clone();
    bad_ord.ord_map = Some(vec![0; 5]);
    assert!(matches!(
        collapse_pgbase1_to_target(&arch, &bad_ord, &base_sem, &cfg),
        Err(CollapseError::InvalidInventory(_))
    ));

    // Contradictory use_ufeat_counts=false with override.
    let contra_cfg = CollapseConfig {
        use_ufeat_counts: false,
        ufeat_counts_override: Some(fix.ufeat_counts.clone()),
        ..cfg.clone()
    };
    assert!(matches!(
        collapse_pgbase1_to_target(&arch, &base_inv, &base_sem, &contra_cfg),
        Err(CollapseError::InvalidConfig(_))
    ));

    // Mismatched leipzig_uv2 vocab size caught via validate_metadata.
    let mut bad_meta_arch = arch.clone();
    bad_meta_arch.metadata.leipzig_uv2.upos_vocab.pop();
    assert!(matches!(
        collapse_pgbase1_to_target(&bad_meta_arch, &base_inv, &base_sem, &cfg),
        Err(CollapseError::PgBase(_))
    ));

    // Default ord_map bounds check against small n_uord.
    let mut small_ord_arch = arch.clone();
    small_ord_arch.config.n_uord = 4;
    small_ord_arch.metadata.leipzig_uv2.uord_vocab.truncate(4);
    small_ord_arch.metadata.uord_counts = None;
    let d = small_ord_arch.config.d_model;
    small_ord_arch.tensors.get_mut("emb.uord").unwrap().rows = 4;
    small_ord_arch
        .tensors
        .get_mut("emb.uord")
        .unwrap()
        .data
        .truncate(4 * d);
    assert!(matches!(
        collapse_pgbase1_to_target(&small_ord_arch, &base_inv, &base_sem, &cfg),
        Err(CollapseError::InvalidInventory(_))
    ));

    // Non-pad slot with uslot_id_override=Some(0) clamps to MOD_DERIV (matching Python).
    let mut zero_slot_inv = base_inv;
    zero_slot_inv.slots[2] = TargetSlot::with_uslot_id("override_zero", 0);
    let clamped = collapse_pgbase1_to_target(&arch, &zero_slot_inv, &base_sem, &cfg).unwrap();
    let bridge = LeipzigBridge::new(&arch.metadata.leipzig_uv2).unwrap();
    let mod_deriv_id = bridge.uslot_fallback_id();
    let expected_row = &arch.tensors["emb.uslot"].data[mod_deriv_id * d..(mod_deriv_id + 1) * d];
    assert_eq!(
        &clamped.tensors["emb.slot"].data[2 * d..3 * d],
        expected_row
    );
}

#[test]
fn export_pgmlm1_round_trips_through_pg_morphlm_f32_and_i8() {
    let arch = load_tiny_archive();
    let fix = load_collapse_fixture();
    let inv = parity_inventory(&fix);
    let sem_vecs = parity_sem_vecs(&fix);
    let cfg = CollapseConfig {
        max_seq_len: 16,
        seed: 123,
        min_ufeat_count: 100,
        leipzig_seed: true,
        affix_compose: Some(AffixComposeMode::InvSqrt),
        unmapped_std: 0.02,
        tie_jitter_std: 0.005,
        use_ufeat_counts: true,
        ufeat_counts_override: Some(fix.ufeat_counts.clone()),
    };
    let collapsed = collapse_pgbase1_to_target(&arch, &inv, &sem_vecs, &cfg).expect("collapse ok");

    let g_hash = [0x11u8; 32];
    let v_hash = [0x22u8; 32];
    let f32_bytes = export_pgmlm1_bytes(
        &collapsed,
        &PgMlm1ExportOptions::new(PgMlm1Dtype::F32, g_hash, v_hash),
    )
    .expect("f32 export ok");
    let i8_bytes = export_pgmlm1_bytes(
        &collapsed,
        &PgMlm1ExportOptions::new(PgMlm1Dtype::I8PerRow, g_hash, v_hash),
    )
    .expect("i8 export ok");

    assert_eq!(f32_bytes.len(), fix.pgmlm1_f32_bytes);
    assert_eq!(i8_bytes.len(), fix.pgmlm1_i8_bytes);

    // Inspect archive header flags and quantization invariants.
    let i8_arch = Archive::from_bytes(&i8_bytes).expect("i8 archive parse ok");
    let flags = i8_arch.config.flags();
    assert_ne!(flags & FLAG_QK_NORM, 0);
    assert_ne!(flags & FLAG_TIE_ROOT_OUT, 0);
    assert!(!i8_arch.tensors.contains_key("head.root_out_w"));
    assert!(i8_arch.tensors.contains_key("layer.0.q_norm"));
    assert!(i8_arch.tensors.contains_key("layer.0.k_norm"));
    for (name, rec) in &i8_arch.tensors {
        if rec.ndim == 1 {
            assert!(
                matches!(rec.data, TensorData::F32(_)),
                "1D tensor {name} must stay F32"
            );
        } else if let TensorData::I8PerRow { data, .. } = &rec.data {
            assert!(
                data.iter().all(|&q| q >= -127),
                "2D tensor {name} contains forbidden -128"
            );
        } else {
            panic!("2D tensor {name} should be I8PerRow");
        }
    }

    // Load both models through pg-morphlm (and verify stamp-checked loader).
    let m_f32 = MorphLm::from_bytes_with_precision(&f32_bytes, Precision::F32).unwrap();
    let m_i8 = MorphLm::from_bytes_verified(&i8_bytes, &g_hash, &v_hash).unwrap();
    assert!(MorphLm::from_bytes_verified(&f32_bytes, &g_hash, &v_hash).is_ok());
    let mut ws_f32 = Workspace::new(&m_f32.config);
    let mut ws_i8 = Workspace::new(&m_i8.config);

    let r0 = [ReadingInput {
        root_id: 2,
        pos_id: 3,
        root_pos_id: 3,
        affixes: &[(4, 2, 1)],
        weight: 1.0,
    }];
    let r1 = [ReadingInput {
        root_id: 3,
        pos_id: 2,
        root_pos_id: 2,
        affixes: &[(2, 3, 9)],
        weight: 1.0,
    }];
    let seq: [&[ReadingInput<'_>]; 2] = [&r0, &r1];
    let masked = [false, true];

    let s_f32 = m_f32.forward_masked_target(&seq, &masked, 1, &mut ws_f32, Backend::Scalar);
    let s_i8 = m_i8.forward_masked_target(&seq, &masked, 1, &mut ws_i8, Backend::Scalar);
    assert!(s_f32.hidden.iter().all(|v| v.is_finite()));
    assert!(s_f32.pos_logits.iter().all(|v| v.is_finite()));
    assert!(s_i8.hidden.iter().all(|v| v.is_finite()));
    assert!(s_i8.pos_logits.iter().all(|v| v.is_finite()));

    let h_cos = cosine_sim(&s_f32.hidden, &s_i8.hidden);
    let p_cos = cosine_sim(&s_f32.pos_logits, &s_i8.pos_logits);
    assert!(h_cos > 0.999, "hidden cosine sim too low: {h_cos}");
    assert!(p_cos > 0.999, "pos_logits cosine sim too low: {p_cos}");

    // Full factored head forward pass checks root/excl/rep finiteness and F32/I8 agreement.
    let force_pos = [3usize, 2usize];
    let force_root = [2usize, 3usize];
    m_f32.forward_readings_full(
        &seq,
        &masked,
        Some(&force_pos),
        Some(&force_root),
        &mut ws_f32,
        Backend::Scalar,
    );
    m_i8.forward_readings_full(
        &seq,
        &masked,
        Some(&force_pos),
        Some(&force_root),
        &mut ws_i8,
        Backend::Scalar,
    );
    assert!(ws_f32.root_logits.iter().all(|v| v.is_finite()));
    assert!(ws_f32.excl_logits.iter().all(|v| v.is_finite()));
    assert!(ws_f32.rep_logits.iter().all(|v| v.is_finite()));
    assert!(ws_i8.root_logits.iter().all(|v| v.is_finite()));
    assert!(ws_i8.excl_logits.iter().all(|v| v.is_finite()));
    assert!(ws_i8.rep_logits.iter().all(|v| v.is_finite()));

    let excl_diff = max_abs_diff(&ws_f32.excl_logits, &ws_i8.excl_logits);
    assert!(
        excl_diff < 0.05,
        "excl_logits max abs diff too large: {excl_diff}"
    );

    // Atomic file export round-trip.
    let dir = tempfile::tempdir().unwrap();
    let out_path = dir.path().join("nested").join("model.i8.pgmlm1");
    let written = export_pgmlm1_file(
        &collapsed,
        &out_path,
        &PgMlm1ExportOptions::new(PgMlm1Dtype::I8PerRow, g_hash, v_hash),
    )
    .expect("file export ok");
    assert_eq!(written, i8_bytes.len());
    assert_eq!(std::fs::read(&out_path).unwrap(), i8_bytes);
}

#[test]
fn export_pgmlm1_without_qk_norm_clears_flag_and_omits_tensors() {
    let mut arch = load_tiny_archive();
    arch.config.qk_norm = false;
    arch.flags &= !pg_train::pgbase1::FLAG_QK_NORM;
    arch.tensors.remove("layer.0.q_norm");
    arch.tensors.remove("layer.0.k_norm");

    let fix = load_collapse_fixture();
    let inv = parity_inventory(&fix);
    let sem_vecs = parity_sem_vecs(&fix);
    let collapsed =
        collapse_pgbase1_to_target(&arch, &inv, &sem_vecs, &CollapseConfig::default()).unwrap();
    let bytes = export_pgmlm1_bytes(
        &collapsed,
        &PgMlm1ExportOptions::new(PgMlm1Dtype::I8PerRow, [0; 32], [0; 32]),
    )
    .unwrap();
    let parsed = Archive::from_bytes(&bytes).unwrap();
    assert_eq!(parsed.config.flags() & FLAG_QK_NORM, 0);
    assert!(!parsed.tensors.contains_key("layer.0.q_norm"));
    assert!(!parsed.tensors.contains_key("layer.0.k_norm"));
    assert!(MorphLm::from_bytes(&bytes).is_ok());
}
