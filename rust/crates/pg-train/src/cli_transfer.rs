//! CLI handlers for `pg-train collapse` and `pg-train finetune` (`PGBASE1` -> `TargetC43` -> `PGMLM1` v1).

use std::fs;
use std::io::Write;
use std::sync::atomic::{AtomicU64, Ordering};

use pg_morphlm::{Backend, MorphLm, Precision, ReadingInput, Workspace};
use pg_pack::{read_pack_with_limits, PackLimits, ReadPack};
use pg_train::finetune::{train_finetune_with_dev, FinetuneConfig, TargetSequence};
use pg_train::pgbase1::{
    collapse_pgbase1_to_target, export_pgmlm1_bytes, feature_seeded_morphs, validate_pgbase1_file,
    AffixComposeMode, CollapseConfig, PgMlm1Dtype, PgMlm1ExportOptions, TargetInventory,
    TargetMorph, TargetPos, TargetSlot,
};
use pg_train::pgpack_embed::{
    build_mlv1_and_hash, decode_hex_32, embed_mlm1_and_mlv1_from_read,
    read_pack_grammar_hash_from_read,
};
use serde::Deserialize;
use serde_json::json;

use crate::{
    max_pack_bytes, read_file_capped, read_text_capped, same_output_path, to_json, CliFailure,
    MAX_CORPUS_BYTES, MAX_JSON_BYTES,
};

const MAX_INVENTORY_BYTES: u64 = 64 * 1024 * 1024;
const MAX_TMP_STEM_BYTES: usize = 120;
static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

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
    decode_hex_32(text.trim()).ok_or_else(|| {
        CliFailure::usage(format!(
            "{flag} must be a 64-hex SHA-256 digest (optional sha256: prefix)"
        ))
    })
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

fn verify_pgmlm1_bytes(
    bytes: &[u8],
    dtype: PgMlm1Dtype,
    g_hash: &[u8; 32],
    v_hash: &[u8; 32],
) -> Result<serde_json::Value, CliFailure> {
    let arch = pg_morphlm::Archive::from_bytes(bytes)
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

fn load_sequences_jsonl(path: &str) -> Result<Vec<TargetSequence>, CliFailure> {
    let text = read_text_capped(path, MAX_CORPUS_BYTES)?;
    let mut seqs = Vec::new();
    for (idx, line) in text.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let seq: TargetSequence = serde_json::from_str(trimmed)
            .map_err(|e| CliFailure::runtime(format!("parse {path} line {}: {e}", idx + 1)))?;
        seqs.push(seq);
    }
    Ok(seqs)
}

fn truncate_utf8(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut end = max_bytes;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

pub(crate) fn write_bytes_atomic(path: &str, bytes: &[u8]) -> Result<(), CliFailure> {
    let p = std::path::Path::new(path);
    if let Some(parent) = p.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)
                .map_err(|e| CliFailure::runtime(format!("mkdir {}: {e}", parent.display())))?;
        }
    }
    let raw_stem = p.file_name().and_then(|n| n.to_str()).unwrap_or("out");
    let stem = truncate_utf8(raw_stem, MAX_TMP_STEM_BYTES);
    let seq = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let tmp_path = p.with_file_name(format!(".{stem}.{}.{seq}.tmp", std::process::id()));
    let write_res = (|| -> std::io::Result<()> {
        let mut f = fs::File::create(&tmp_path)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        drop(f);
        fs::rename(&tmp_path, p)?;
        Ok(())
    })();
    if let Err(e) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(CliFailure::runtime(format!("write {path}: {e}")));
    }
    Ok(())
}

pub(crate) fn check_output_paths(
    outputs: &[(&str, Option<&str>)],
    inputs: &[(&str, Option<&str>)],
) -> Result<(), CliFailure> {
    let present: Vec<(&str, &str)> = outputs
        .iter()
        .filter_map(|&(flag, opt)| opt.map(|p| (flag, p)))
        .collect();
    for i in 0..present.len() {
        for j in (i + 1)..present.len() {
            if same_output_path(present[i].1, present[j].1) {
                return Err(CliFailure::usage(format!(
                    "{} and {} must not refer to the same path",
                    present[i].0, present[j].0
                )));
            }
        }
        for &(in_flag, in_opt) in inputs {
            if let Some(in_p) = in_opt {
                if same_output_path(present[i].1, in_p) {
                    return Err(CliFailure::usage(format!(
                        "{} must not overwrite input {}",
                        present[i].0, in_flag
                    )));
                }
            }
        }
    }
    Ok(())
}

struct ResolvedStamps {
    g_hash: [u8; 32],
    v_hash: [u8; 32],
    v_src: &'static str,
    mlv1_bytes: Vec<u8>,
    read_pack: Option<ReadPack>,
}

fn resolve_stamps_and_pack(
    pairs: &[(&str, &str)],
    inv: &TargetInventory,
    g_hash_flag: Option<[u8; 32]>,
    v_hash_flag: Option<[u8; 32]>,
) -> Result<ResolvedStamps, CliFailure> {
    let read_pack = match get_opt(pairs, "--pack") {
        Some(p) => {
            let bytes = read_file_capped(p, max_pack_bytes())?;
            let read = read_pack_with_limits(&bytes, PackLimits::untrusted_native())
                .map_err(|e| CliFailure::runtime(format!("read {p}: {e}")))?;
            Some(read)
        }
        None => None,
    };
    let g_hash = match g_hash_flag {
        Some(h) => h,
        None => match &read_pack {
            Some(read) => read_pack_grammar_hash_from_read(read).map_err(|e| {
                CliFailure::runtime(format!("derive grammar_hash from --pack: {e}"))
            })?,
            None => [0u8; 32],
        },
    };
    let (mlv1_bytes, _mlv1_sha256) =
        build_mlv1_and_hash(inv).map_err(|e| CliFailure::runtime(format!("build MLV1: {e}")))?;
    let (v_hash, v_src) = match v_hash_flag {
        Some(h) => (h, "flag"),
        None => ([0u8; 32], "zero"),
    };
    Ok(ResolvedStamps {
        g_hash,
        v_hash,
        v_src,
        mlv1_bytes,
        read_pack,
    })
}

fn build_embedded_pack(
    out_pack: Option<&str>,
    read_pack: Option<&ReadPack>,
    mlm1_bytes: &[u8],
    mlv1_bytes: &[u8],
) -> Result<Option<Vec<u8>>, CliFailure> {
    let Some(op) = out_pack else {
        return Ok(None);
    };
    let read =
        read_pack.ok_or_else(|| CliFailure::usage("--out-pack requires --pack <in.pgpack>"))?;
    let embedded = embed_mlm1_and_mlv1_from_read(read, mlm1_bytes, mlv1_bytes)
        .map_err(|e| CliFailure::runtime(format!("embed MLM1/MLV1 into {op}: {e}")))?;
    Ok(Some(embedded))
}

struct PendingOutputs<'a> {
    out_path: Option<&'a str>,
    out_pack: Option<&'a str>,
    emit_mlv1: Option<&'a str>,
    report_path: Option<&'a str>,
    mlm1_bytes: &'a [u8],
    embedded_pack: Option<&'a [u8]>,
    mlv1_bytes: &'a [u8],
    report_json: Option<&'a str>,
}

fn commit_outputs(o: PendingOutputs<'_>) -> Result<(), CliFailure> {
    if let Some(p) = o.out_path {
        write_bytes_atomic(p, o.mlm1_bytes)?;
    }
    if let Some(p) = o.emit_mlv1 {
        write_bytes_atomic(p, o.mlv1_bytes)?;
    }
    if let (Some(op), Some(bytes)) = (o.out_pack, o.embedded_pack) {
        write_bytes_atomic(op, bytes)?;
    }
    if let (Some(rp), Some(json_text)) = (o.report_path, o.report_json) {
        write_bytes_atomic(rp, json_text.as_bytes())?;
    }
    Ok(())
}

pub(crate) fn run_collapse(args: &[String]) -> Result<String, CliFailure> {
    let parsed = parse_transfer_flags(
        args,
        &[
            "--base",
            "--inventory",
            "--out",
            "--pack",
            "--out-pack",
            "--emit-mlv1",
            "--quant",
            "--sem-vecs",
            "--grammar-hash",
            "--vocab-hash",
            "--config",
        ],
    )?;
    let base_path = get_req(&parsed.pairs, "--base")?;
    let inv_path = get_req(&parsed.pairs, "--inventory")?;
    let out_path = get_opt(&parsed.pairs, "--out");
    let out_pack = get_opt(&parsed.pairs, "--out-pack");
    let emit_mlv1 = get_opt(&parsed.pairs, "--emit-mlv1");
    if out_path.is_none() && out_pack.is_none() {
        return Err(CliFailure::usage(
            "expected at least one of --out <path.pgmlm1> or --out-pack <path.pgpack>",
        ));
    }
    if out_pack.is_some() && get_opt(&parsed.pairs, "--pack").is_none() {
        return Err(CliFailure::usage("--out-pack requires --pack <in.pgpack>"));
    }
    if out_pack.is_some() && get_opt(&parsed.pairs, "--vocab-hash").is_none() {
        return Err(CliFailure::usage(
            "--out-pack requires explicit --vocab-hash matching inventory_digest_of(grammar)",
        ));
    }
    let pack_opt = get_opt(&parsed.pairs, "--pack");
    check_output_paths(
        &[
            ("--out", out_path),
            ("--out-pack", out_pack),
            ("--emit-mlv1", emit_mlv1),
        ],
        &[
            ("--base", Some(base_path)),
            ("--inventory", Some(inv_path)),
            ("--sem-vecs", get_opt(&parsed.pairs, "--sem-vecs")),
            ("--config", get_opt(&parsed.pairs, "--config")),
        ],
    )?;
    check_output_paths(
        &[("--out", out_path), ("--emit-mlv1", emit_mlv1)],
        &[("--pack", pack_opt)],
    )?;
    let dtype = parse_quant(get_opt(&parsed.pairs, "--quant"))?;
    let g_hash_flag = get_opt(&parsed.pairs, "--grammar-hash")
        .map(|raw| parse_hex32(Some(raw), "--grammar-hash"))
        .transpose()?;
    let v_hash_flag = get_opt(&parsed.pairs, "--vocab-hash")
        .map(|raw| parse_hex32(Some(raw), "--vocab-hash"))
        .transpose()?;
    let cfg = load_collapse_cfg(get_opt(&parsed.pairs, "--config"))?;
    let (inv, sem_vecs) = load_inventory_and_sem(inv_path, get_opt(&parsed.pairs, "--sem-vecs"))?;
    let ResolvedStamps {
        g_hash,
        v_hash,
        v_src,
        mlv1_bytes,
        read_pack,
    } = resolve_stamps_and_pack(&parsed.pairs, &inv, g_hash_flag, v_hash_flag)?;

    let archive = validate_pgbase1_file(base_path)
        .map_err(|e| CliFailure::runtime(format!("load {base_path}: {e}")))?;
    let collapsed = collapse_pgbase1_to_target(&archive, &inv, &sem_vecs, &cfg)
        .map_err(|e| CliFailure::runtime(format!("collapse: {e}")))?;
    let mlm1_bytes =
        export_pgmlm1_bytes(&collapsed, &PgMlm1ExportOptions::new(dtype, g_hash, v_hash))
            .map_err(|e| CliFailure::runtime(format!("export PGMLM1: {e}")))?;
    let embedded_pack =
        build_embedded_pack(out_pack, read_pack.as_ref(), &mlm1_bytes, &mlv1_bytes)?;
    let verify_info = if parsed.verify {
        Some(verify_pgmlm1_bytes(&mlm1_bytes, dtype, &g_hash, &v_hash)?)
    } else {
        None
    };
    commit_outputs(PendingOutputs {
        out_path,
        out_pack,
        emit_mlv1,
        report_path: None,
        mlm1_bytes: &mlm1_bytes,
        embedded_pack: embedded_pack.as_deref(),
        mlv1_bytes: &mlv1_bytes,
        report_json: None,
    })?;

    to_json(&json!({
        "status": "collapsed",
        "out": out_path,
        "out_pack": out_pack,
        "out_pack_bytes": embedded_pack.as_ref().map(Vec::len),
        "emit_mlv1": emit_mlv1,
        "mlv1_bytes": mlv1_bytes.len(),
        "vocab_hash_source": v_src,
        "bytes": mlm1_bytes.len(),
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
            "--dev",
            "--report",
            "--out",
            "--pack",
            "--out-pack",
            "--emit-mlv1",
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
    let out_path = get_opt(&parsed.pairs, "--out");
    let out_pack = get_opt(&parsed.pairs, "--out-pack");
    let emit_mlv1 = get_opt(&parsed.pairs, "--emit-mlv1");
    let report_path = get_opt(&parsed.pairs, "--report");
    if out_path.is_none() && out_pack.is_none() {
        return Err(CliFailure::usage(
            "expected at least one of --out <path.pgmlm1> or --out-pack <path.pgpack>",
        ));
    }
    if out_pack.is_some() && get_opt(&parsed.pairs, "--pack").is_none() {
        return Err(CliFailure::usage("--out-pack requires --pack <in.pgpack>"));
    }
    if out_pack.is_some() && get_opt(&parsed.pairs, "--vocab-hash").is_none() {
        return Err(CliFailure::usage(
            "--out-pack requires explicit --vocab-hash matching inventory_digest_of(grammar)",
        ));
    }
    let pack_opt = get_opt(&parsed.pairs, "--pack");
    check_output_paths(
        &[
            ("--out", out_path),
            ("--out-pack", out_pack),
            ("--emit-mlv1", emit_mlv1),
            ("--report", report_path),
        ],
        &[
            ("--base", Some(base_path)),
            ("--inventory", Some(inv_path)),
            ("--corpus", Some(corpus_path)),
            ("--dev", get_opt(&parsed.pairs, "--dev")),
            ("--sem-vecs", get_opt(&parsed.pairs, "--sem-vecs")),
            (
                "--collapse-config",
                get_opt(&parsed.pairs, "--collapse-config"),
            ),
            ("--config", get_opt(&parsed.pairs, "--config")),
        ],
    )?;
    check_output_paths(
        &[
            ("--out", out_path),
            ("--emit-mlv1", emit_mlv1),
            ("--report", report_path),
        ],
        &[("--pack", pack_opt)],
    )?;
    let dtype = parse_quant(get_opt(&parsed.pairs, "--quant"))?;
    let g_hash_flag = get_opt(&parsed.pairs, "--grammar-hash")
        .map(|raw| parse_hex32(Some(raw), "--grammar-hash"))
        .transpose()?;
    let v_hash_flag = get_opt(&parsed.pairs, "--vocab-hash")
        .map(|raw| parse_hex32(Some(raw), "--vocab-hash"))
        .transpose()?;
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
    let ResolvedStamps {
        g_hash,
        v_hash,
        v_src,
        mlv1_bytes,
        read_pack,
    } = resolve_stamps_and_pack(&parsed.pairs, &inv, g_hash_flag, v_hash_flag)?;
    let sequences = load_sequences_jsonl(corpus_path)?;
    let dev_sequences = match get_opt(&parsed.pairs, "--dev") {
        Some(dp) => Some(load_sequences_jsonl(dp)?),
        None => None,
    };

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

    let (adapted, result) = train_finetune_with_dev(
        &collapsed,
        inv.excl_slices,
        &sequences,
        dev_sequences.as_deref(),
        seeded_mask.as_deref(),
        &ft_cfg,
    )
    .map_err(|e| CliFailure::runtime(format!("finetune: {e}")))?;

    let report_json = match report_path {
        Some(_) => Some(to_json(&result)?),
        None => None,
    };
    let mlm1_bytes =
        export_pgmlm1_bytes(&adapted, &PgMlm1ExportOptions::new(dtype, g_hash, v_hash))
            .map_err(|e| CliFailure::runtime(format!("export PGMLM1: {e}")))?;
    let embedded_pack =
        build_embedded_pack(out_pack, read_pack.as_ref(), &mlm1_bytes, &mlv1_bytes)?;
    let verify_info = if parsed.verify {
        Some(verify_pgmlm1_bytes(&mlm1_bytes, dtype, &g_hash, &v_hash)?)
    } else {
        None
    };
    commit_outputs(PendingOutputs {
        out_path,
        out_pack,
        emit_mlv1,
        report_path,
        mlm1_bytes: &mlm1_bytes,
        embedded_pack: embedded_pack.as_deref(),
        mlv1_bytes: &mlv1_bytes,
        report_json: report_json.as_deref(),
    })?;

    to_json(&json!({
        "status": "finetuned",
        "out": out_path,
        "out_pack": out_pack,
        "out_pack_bytes": embedded_pack.as_ref().map(Vec::len),
        "emit_mlv1": emit_mlv1,
        "mlv1_bytes": mlv1_bytes.len(),
        "vocab_hash_source": v_src,
        "report": report_path,
        "bytes": mlm1_bytes.len(),
        "quant": match dtype { PgMlm1Dtype::F32 => "f32", PgMlm1Dtype::I8PerRow => "i8" },
        "steps": result.steps.len(),
        "initial_loss": result.initial_loss,
        "final_loss": result.final_loss,
        "best_step": result.best_step,
        "best_dev_loss": result.best_dev_loss,
        "stopped_early": result.stopped_early,
        "frozen_roots": result.frozen_roots,
        "frozen_morphs": result.frozen_morphs,
        "unseen_root_bias": result.unseen_root_bias,
        "verify": verify_info,
    }))
}
