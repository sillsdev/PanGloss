//! CLI handlers for `pg-train collapse` and `pg-train finetune` (`PGBASE1` -> `TargetC43` -> `PGMLM1` v1).

use std::fs;

use pg_morphlm::{Backend, MorphLm, Precision, ReadingInput, Workspace};
use pg_train::finetune::{train_finetune, FinetuneConfig, TargetSequence};
use pg_train::pgbase1::{
    collapse_pgbase1_to_target, export_pgmlm1_file, feature_seeded_morphs, validate_pgbase1_file,
    AffixComposeMode, CollapseConfig, PgMlm1Dtype, PgMlm1ExportOptions, TargetInventory,
    TargetMorph, TargetPos, TargetSlot,
};
use serde::Deserialize;
use serde_json::json;

use crate::{read_text_capped, to_json, CliFailure, MAX_CORPUS_BYTES, MAX_JSON_BYTES};

const MAX_INVENTORY_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TargetPosJson {
    key: String,
    #[serde(default)]
    upos_id_override: Option<usize>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TargetMorphJson {
    key: String,
    #[serde(default)]
    gloss: String,
    #[serde(default)]
    slot_name: String,
    #[serde(default)]
    feat_ids_override: Option<Vec<usize>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TargetSlotJson {
    key: String,
    #[serde(default)]
    uslot_id_override: Option<usize>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TargetInventoryJson {
    pos: Vec<TargetPosJson>,
    roots: Vec<String>,
    #[serde(default)]
    morphs: Vec<TargetMorphJson>,
    #[serde(default)]
    slots: Vec<TargetSlotJson>,
    #[serde(default)]
    excl_slices: Vec<(usize, usize)>,
    #[serde(default)]
    excl_slot_morphs: Vec<Vec<usize>>,
    #[serde(default)]
    rep_morphs: Vec<usize>,
    #[serde(default)]
    ord_map: Option<Vec<usize>>,
    #[serde(default)]
    sem_vecs: Option<Vec<Option<Vec<f32>>>>,
}

#[derive(Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
struct CollapseConfigJson {
    max_seq_len: Option<usize>,
    seed: Option<u64>,
    min_ufeat_count: Option<u64>,
    leipzig_seed: Option<bool>,
    affix_compose: Option<String>,
    unmapped_std: Option<f32>,
    tie_jitter_std: Option<f32>,
    use_ufeat_counts: Option<bool>,
    ufeat_counts_override: Option<Vec<u64>>,
}

impl CollapseConfigJson {
    fn into_config(self) -> Result<CollapseConfig, CliFailure> {
        let mut cfg = CollapseConfig::default();
        if let Some(v) = self.max_seq_len {
            cfg.max_seq_len = v;
        }
        if let Some(v) = self.seed {
            cfg.seed = v;
        }
        if let Some(v) = self.min_ufeat_count {
            cfg.min_ufeat_count = v;
        }
        if let Some(v) = self.leipzig_seed {
            cfg.leipzig_seed = v;
        }
        if let Some(mode) = self.affix_compose {
            cfg.affix_compose = Some(match mode.as_str() {
                "inv_sqrt" => AffixComposeMode::InvSqrt,
                "sum" => AffixComposeMode::Sum,
                "mean" => AffixComposeMode::Mean,
                other => {
                    return Err(CliFailure::usage(format!(
                        "invalid affix_compose {other:?} (expected inv_sqrt, sum, or mean)"
                    )));
                }
            });
        }
        if let Some(v) = self.unmapped_std {
            cfg.unmapped_std = v;
        }
        if let Some(v) = self.tie_jitter_std {
            cfg.tie_jitter_std = v;
        }
        if let Some(v) = self.use_ufeat_counts {
            cfg.use_ufeat_counts = v;
        }
        cfg.ufeat_counts_override = self.ufeat_counts_override;
        Ok(cfg)
    }
}

struct ParsedTransferFlags<'a> {
    pairs: Vec<(&'a str, &'a str)>,
    verify: bool,
}

fn parse_transfer_flags<'a>(
    args: &'a [String],
    allowed_pairs: &[&str],
) -> Result<ParsedTransferFlags<'a>, CliFailure> {
    let mut pairs = Vec::new();
    let mut verify = false;
    let mut i = 0;
    while i < args.len() {
        let key = args[i].as_str();
        if key == "--verify" {
            if verify {
                return Err(CliFailure::usage("duplicate flag: --verify"));
            }
            verify = true;
            i += 1;
            continue;
        }
        if !key.starts_with("--") {
            return Err(CliFailure::usage(format!(
                "unexpected positional argument: {key}"
            )));
        }
        if !allowed_pairs.contains(&key) {
            return Err(CliFailure::usage(format!("unknown flag: {key}")));
        }
        let Some(value) = args.get(i + 1) else {
            return Err(CliFailure::usage(format!("flag {key} requires a value")));
        };
        if pairs.iter().any(|(k, _)| *k == key) {
            return Err(CliFailure::usage(format!("duplicate flag: {key}")));
        }
        pairs.push((key, value.as_str()));
        i += 2;
    }
    Ok(ParsedTransferFlags { pairs, verify })
}

fn get_opt<'a>(pairs: &[(&'a str, &'a str)], name: &str) -> Option<&'a str> {
    pairs.iter().find(|(k, _)| *k == name).map(|(_, v)| *v)
}

fn get_req<'a>(pairs: &[(&'a str, &'a str)], name: &str) -> Result<&'a str, CliFailure> {
    get_opt(pairs, name).ok_or_else(|| CliFailure::usage(format!("missing required flag: {name}")))
}

fn parse_quant(raw: Option<&str>) -> Result<PgMlm1Dtype, CliFailure> {
    match raw.unwrap_or("i8") {
        "i8" => Ok(PgMlm1Dtype::I8PerRow),
        "f32" => Ok(PgMlm1Dtype::F32),
        other => Err(CliFailure::usage(format!(
            "invalid --quant value {other:?} (expected f32 or i8)"
        ))),
    }
}

fn parse_hex32(raw: Option<&str>, flag: &str) -> Result<[u8; 32], CliFailure> {
    let Some(text) = raw else {
        return Ok([0u8; 32]);
    };
    let hex = text.trim().strip_prefix("sha256:").unwrap_or(text.trim());
    if hex.len() != 64 {
        return Err(CliFailure::usage(format!(
            "{flag} must be a 64-hex SHA-256 digest (optional sha256: prefix)"
        )));
    }
    let bytes = hex.as_bytes();
    let mut out = [0u8; 32];
    for i in 0..32 {
        let hi = hex_nibble(bytes[2 * i]).ok_or_else(|| {
            CliFailure::usage(format!("{flag} contains non-hex digit at {}", 2 * i))
        })?;
        let lo = hex_nibble(bytes[2 * i + 1]).ok_or_else(|| {
            CliFailure::usage(format!("{flag} contains non-hex digit at {}", 2 * i + 1))
        })?;
        out[i] = (hi << 4) | lo;
    }
    Ok(out)
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

type SemVecList = Vec<Option<Vec<f32>>>;

fn load_inventory_and_sem(
    inv_path: &str,
    sem_path: Option<&str>,
) -> Result<(TargetInventory, SemVecList), CliFailure> {
    let text = read_text_capped(inv_path, MAX_INVENTORY_BYTES)?;
    let dto: TargetInventoryJson = serde_json::from_str(&text)
        .map_err(|e| CliFailure::runtime(format!("parse {inv_path}: {e}")))?;

    let n_roots = dto.roots.len();
    let sem_vecs = match (sem_path, dto.sem_vecs) {
        (Some(sp), _) => {
            let sem_text = read_text_capped(sp, MAX_INVENTORY_BYTES)?;
            serde_json::from_str(&sem_text)
                .map_err(|e| CliFailure::runtime(format!("parse {sp}: {e}")))?
        }
        (None, Some(inline)) => inline,
        (None, None) => vec![None; n_roots],
    };

    let inv = TargetInventory {
        pos: dto
            .pos
            .into_iter()
            .map(|p| TargetPos {
                key: p.key,
                upos_id_override: p.upos_id_override,
            })
            .collect(),
        roots: dto.roots,
        morphs: dto
            .morphs
            .into_iter()
            .map(|m| TargetMorph {
                key: m.key,
                gloss: m.gloss,
                slot_name: m.slot_name,
                feat_ids_override: m.feat_ids_override,
            })
            .collect(),
        slots: dto
            .slots
            .into_iter()
            .map(|s| TargetSlot {
                key: s.key,
                uslot_id_override: s.uslot_id_override,
            })
            .collect(),
        excl_slices: dto.excl_slices,
        excl_slot_morphs: dto.excl_slot_morphs,
        rep_morphs: dto.rep_morphs,
        ord_map: dto.ord_map,
    };
    Ok((inv, sem_vecs))
}

fn load_collapse_cfg(path: Option<&str>) -> Result<CollapseConfig, CliFailure> {
    match path {
        Some(p) => {
            let text = read_text_capped(p, MAX_JSON_BYTES)?;
            let dto: CollapseConfigJson = serde_json::from_str(&text)
                .map_err(|e| CliFailure::runtime(format!("parse {p}: {e}")))?;
            dto.into_config()
        }
        None => Ok(CollapseConfig::default()),
    }
}

fn verify_pgmlm1_file(
    out_path: &str,
    dtype: PgMlm1Dtype,
    g_hash: &[u8; 32],
    v_hash: &[u8; 32],
) -> Result<serde_json::Value, CliFailure> {
    let bytes = fs::read(out_path)
        .map_err(|e| CliFailure::runtime(format!("verify read {out_path}: {e}")))?;
    let arch = pg_morphlm::Archive::from_bytes(&bytes)
        .map_err(|e| CliFailure::runtime(format!("verify PGMLM1: {e}")))?;
    if arch.grammar_hash != *g_hash {
        return Err(CliFailure::runtime("verify PGMLM1 grammar_hash mismatch"));
    }
    if arch.vocab_hash != *v_hash {
        return Err(CliFailure::runtime("verify PGMLM1 vocab_hash mismatch"));
    }
    let prec = match dtype {
        PgMlm1Dtype::I8PerRow => Precision::I8,
        PgMlm1Dtype::F32 => Precision::F32,
    };
    let model = MorphLm::from_archive_owned(arch, prec)
        .map_err(|e| CliFailure::runtime(format!("verify PGMLM1 load: {e}")))?;
    let mut ws = Workspace::new(&model.config);
    let r0 = [ReadingInput {
        root_id: 0,
        pos_id: 0,
        root_pos_id: 0,
        affixes: &[],
        weight: 1.0,
    }];
    let seq: [&[ReadingInput<'_>]; 1] = [&r0];
    let masked = [true];
    model.forward_readings_full(
        &seq,
        &masked,
        Some(&[0]),
        Some(&[0]),
        &mut ws,
        Backend::Scalar,
    );
    if !ws.x[..model.config.d_model].iter().all(|v| v.is_finite())
        || !ws.pos_logits.iter().all(|v| v.is_finite())
        || !ws.root_logits.iter().all(|v| v.is_finite())
        || !ws.excl_logits.iter().all(|v| v.is_finite())
        || !ws.rep_logits.iter().all(|v| v.is_finite())
    {
        return Err(CliFailure::runtime(
            "verify PGMLM1 produced non-finite smoke output",
        ));
    }
    Ok(json!({
        "verified": true,
        "d_model": model.config.d_model,
        "n_layers": model.config.n_layers,
        "n_heads": model.config.n_heads,
        "d_ff": model.config.d_ff,
        "n_roots": model.config.n_roots,
        "n_pos": model.config.n_pos,
        "n_morph": model.config.n_morph,
        "n_excl_logits": model.config.n_excl_logits,
        "n_rep": model.config.n_rep,
        "flags": model.config.flags(),
    }))
}

pub(crate) fn run_collapse(args: &[String]) -> Result<String, CliFailure> {
    let parsed = parse_transfer_flags(
        args,
        &[
            "--base",
            "--inventory",
            "--out",
            "--quant",
            "--sem-vecs",
            "--grammar-hash",
            "--vocab-hash",
            "--config",
        ],
    )?;
    let base_path = get_req(&parsed.pairs, "--base")?;
    let inv_path = get_req(&parsed.pairs, "--inventory")?;
    let out_path = get_req(&parsed.pairs, "--out")?;
    let dtype = parse_quant(get_opt(&parsed.pairs, "--quant"))?;
    let g_hash = parse_hex32(get_opt(&parsed.pairs, "--grammar-hash"), "--grammar-hash")?;
    let v_hash = parse_hex32(get_opt(&parsed.pairs, "--vocab-hash"), "--vocab-hash")?;
    let cfg = load_collapse_cfg(get_opt(&parsed.pairs, "--config"))?;
    let (inv, sem_vecs) = load_inventory_and_sem(inv_path, get_opt(&parsed.pairs, "--sem-vecs"))?;

    let archive = validate_pgbase1_file(base_path)
        .map_err(|e| CliFailure::runtime(format!("load {base_path}: {e}")))?;
    let collapsed = collapse_pgbase1_to_target(&archive, &inv, &sem_vecs, &cfg)
        .map_err(|e| CliFailure::runtime(format!("collapse: {e}")))?;
    let bytes_written = export_pgmlm1_file(
        &collapsed,
        out_path,
        &PgMlm1ExportOptions::new(dtype, g_hash, v_hash),
    )
    .map_err(|e| CliFailure::runtime(format!("export {out_path}: {e}")))?;

    let verify_info = if parsed.verify {
        Some(verify_pgmlm1_file(out_path, dtype, &g_hash, &v_hash)?)
    } else {
        None
    };

    to_json(&json!({
        "status": "collapsed",
        "out": out_path,
        "bytes": bytes_written,
        "quant": match dtype { PgMlm1Dtype::F32 => "f32", PgMlm1Dtype::I8PerRow => "i8" },
        "stats": {
            "n_active_ufeat": collapsed.stats.n_active_ufeat,
            "n_masked_ufeat": collapsed.stats.n_masked_ufeat,
            "n_mapped_morphs": collapsed.stats.n_mapped_morphs,
            "n_unmapped_morphs": collapsed.stats.n_unmapped_morphs,
            "n_collision_morphs": collapsed.stats.n_collision_morphs,
            "n_roots_with_sem": collapsed.stats.n_roots_with_sem,
            "n_roots_without_sem": collapsed.stats.n_roots_without_sem,
        },
        "verify": verify_info,
    }))
}

pub(crate) fn run_finetune(args: &[String]) -> Result<String, CliFailure> {
    let parsed = parse_transfer_flags(
        args,
        &[
            "--base",
            "--inventory",
            "--corpus",
            "--out",
            "--quant",
            "--sem-vecs",
            "--grammar-hash",
            "--vocab-hash",
            "--collapse-config",
            "--config",
        ],
    )?;
    let base_path = get_req(&parsed.pairs, "--base")?;
    let inv_path = get_req(&parsed.pairs, "--inventory")?;
    let corpus_path = get_req(&parsed.pairs, "--corpus")?;
    let out_path = get_req(&parsed.pairs, "--out")?;
    let dtype = parse_quant(get_opt(&parsed.pairs, "--quant"))?;
    let g_hash = parse_hex32(get_opt(&parsed.pairs, "--grammar-hash"), "--grammar-hash")?;
    let v_hash = parse_hex32(get_opt(&parsed.pairs, "--vocab-hash"), "--vocab-hash")?;
    let collapse_cfg = load_collapse_cfg(get_opt(&parsed.pairs, "--collapse-config"))?;
    let ft_cfg: FinetuneConfig = match get_opt(&parsed.pairs, "--config") {
        Some(p) => {
            let text = read_text_capped(p, MAX_JSON_BYTES)?;
            serde_json::from_str(&text)
                .map_err(|e| CliFailure::runtime(format!("parse {p}: {e}")))?
        }
        None => FinetuneConfig::default(),
    };

    let (inv, sem_vecs) = load_inventory_and_sem(inv_path, get_opt(&parsed.pairs, "--sem-vecs"))?;
    let corpus_text = read_text_capped(corpus_path, MAX_CORPUS_BYTES)?;
    let mut sequences = Vec::new();
    for (idx, line) in corpus_text.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let seq: TargetSequence = serde_json::from_str(trimmed).map_err(|e| {
            CliFailure::runtime(format!("parse {corpus_path} line {}: {e}", idx + 1))
        })?;
        sequences.push(seq);
    }

    let archive = validate_pgbase1_file(base_path)
        .map_err(|e| CliFailure::runtime(format!("load {base_path}: {e}")))?;
    let collapsed = collapse_pgbase1_to_target(&archive, &inv, &sem_vecs, &collapse_cfg)
        .map_err(|e| CliFailure::runtime(format!("collapse: {e}")))?;
    let seeded_mask = if inv.morphs.is_empty() {
        None
    } else {
        Some(
            feature_seeded_morphs(&archive, &inv, &collapse_cfg)
                .map_err(|e| CliFailure::runtime(format!("seed mask: {e}")))?,
        )
    };

    let (adapted, result) = train_finetune(
        &collapsed,
        inv.excl_slices,
        &sequences,
        seeded_mask.as_deref(),
        &ft_cfg,
    )
    .map_err(|e| CliFailure::runtime(format!("finetune: {e}")))?;

    let bytes_written = export_pgmlm1_file(
        &adapted,
        out_path,
        &PgMlm1ExportOptions::new(dtype, g_hash, v_hash),
    )
    .map_err(|e| CliFailure::runtime(format!("export {out_path}: {e}")))?;

    let verify_info = if parsed.verify {
        Some(verify_pgmlm1_file(out_path, dtype, &g_hash, &v_hash)?)
    } else {
        None
    };

    to_json(&json!({
        "status": "finetuned",
        "out": out_path,
        "bytes": bytes_written,
        "quant": match dtype { PgMlm1Dtype::F32 => "f32", PgMlm1Dtype::I8PerRow => "i8" },
        "steps": result.steps.len(),
        "initial_loss": result.initial_loss,
        "final_loss": result.final_loss,
        "frozen_roots": result.frozen_roots,
        "frozen_morphs": result.frozen_morphs,
        "unseen_root_bias": result.unseen_root_bias,
        "verify": verify_info,
    }))
}
