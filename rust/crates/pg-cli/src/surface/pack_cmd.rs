//! `pangloss pack`: build a `.pgpack` container v2 artifact (`#138`).

use std::collections::BTreeMap;
use std::fs;
use std::io::Read;
use std::path::Path;
use std::sync::Arc;

use pg_health::health::HealthReport;
use pg_pack::{
    fingerprint_v2_hex, read_pack_with_limits, replace_morphlm_section_v2,
    replace_morphlm_vocab_section_v2, replace_speller_weights_section_v2,
    replace_training_section_v2, sign, signature, write_pack_v2, LicenseClass, LicenseDeclaration,
    PackLimits, PackManifest, PackV2Sections, RequiredRuntimeFeatures, Tier0AcceptedList,
    DEFAULT_MAX_TEXT_POLICY_BYTES, MANIFEST_SCHEMA_VERSION, MAX_TIER0_WORDS, SECTION_FLAG_GZIP,
};
use pg_parse::ParseOptions;
use pg_service::morpheme_stats::{MorphemeStats, MAX_TYPES_PER_TEXT};
use pg_service::session::{Engine, GrammarIdParts, GrammarSource};
use pg_service::{
    build_pack_metadata, encode_pack_metadata, encode_pack_morpheme_stats_with_words,
    encode_runtime_payload, intern_pack_guids, inventory_digest_of, TextPolicyDelta,
};
use serde_json::json;
use unicode_normalization::UnicodeNormalization;

use crate::cli_error;
use crate::surface::{out, FlagSpec};

/// Flags declared by `pangloss pack`.
pub(crate) const PACK_FLAGS: &[FlagSpec] = &[
    out("destination .pgpack path (required)"),
    FlagSpec {
        name: "--text-policy",
        takes_value: true,
        summary: "optional pangloss-text-policy/v1 TOML document (<= 256 KiB) embedded in MNFT",
    },
    FlagSpec {
        name: "--tier0",
        takes_value: true,
        summary: "optional word list (word or word<TAB>count per line) filtered to accepted forms (<= 10000) for T0AC",
    },
    FlagSpec {
        name: "--training-counts",
        takes_value: true,
        summary: "optional pangloss.morpheme-stats/2 JSON embedded in TRNG (attaches/replaces when input is a .pgpack)",
    },
    FlagSpec {
        name: "--word-counts",
        takes_value: true,
        summary: "optional UTF-8 surface-word counts (word<TAB>count or JSON [[word,count],...]) embedded in TRNG v2; requires --training-counts",
    },
    FlagSpec {
        name: "--corpus-name",
        takes_value: true,
        summary: "optional corpus name recorded in TRNG provenance",
    },
    FlagSpec {
        name: "--corpus-rights",
        takes_value: true,
        summary: "optional rights statement recorded in TRNG provenance",
    },
    FlagSpec {
        name: "--attach-mlm",
        takes_value: true,
        summary: "optional PGMLM1 weights archive embedded in unsigned MLM1 (attaches/replaces when input is a .pgpack)",
    },
    FlagSpec {
        name: "--attach-mlv",
        takes_value: true,
        summary: "optional MLV1 vocabulary index JSON embedded in unsigned MLV1 (attaches/replaces when input is a .pgpack)",
    },
    FlagSpec {
        name: "--attach-weights",
        takes_value: true,
        summary: "optional pangloss-suggest-weights/v1 TOML (<= 256 KiB) embedded in unsigned SWGT (attaches/replaces when input is a .pgpack)",
    },
    FlagSpec {
        name: "--strip-weights",
        takes_value: false,
        summary: "remove unsigned SWGT speller weights from an existing .pgpack v2 container",
    },
    FlagSpec {
        name: "--no-screen",
        takes_value: false,
        summary: "omit the serialized PGCL v1 SCRN cascade section",
    },
    FlagSpec {
        name: "--template-stage",
        takes_value: true,
        summary: "on or off (default off): include template stage when building SCRN",
    },
    FlagSpec {
        name: "--compress",
        takes_value: false,
        summary: "gzip-compress RUNT and SCRN sections with pure-Rust flate2/miniz_oxide",
    },
    FlagSpec {
        name: "--include-wfi-glosses",
        takes_value: false,
        summary: "include opted-in human-approved FieldWorks WfiGloss entries in CatalogLexicon",
    },
    FlagSpec {
        name: "--license-class",
        takes_value: true,
        summary: "optional license classification: open or commercial",
    },
    FlagSpec {
        name: "--license-spdx",
        takes_value: true,
        summary: "optional license identifier (e.g. SPDX string) for MNFT license declaration",
    },
    FlagSpec {
        name: "--sign-key",
        takes_value: true,
        summary: "optional path to a 32-byte raw (or 64-hex-char) Ed25519 signing seed",
    },
    FlagSpec {
        name: "--key-id",
        takes_value: true,
        summary: "optional publisher key identifier recorded in the Ed25519 signature block",
    },
    FlagSpec {
        name: "--json",
        takes_value: false,
        summary: "print a pangloss.pack summary JSON object on stdout",
    },
    crate::diagnostics_out::FLAG,
];

struct PackArgs {
    grammar: String,
    out_path: String,
    text_policy: Option<String>,
    tier0: Option<String>,
    training_counts: Option<String>,
    word_counts: Option<String>,
    corpus_name: Option<String>,
    corpus_rights: Option<String>,
    attach_mlm: Option<String>,
    attach_mlv: Option<String>,
    attach_weights: Option<String>,
    strip_weights: bool,
    no_screen: bool,
    template_stage: bool,
    compress: bool,
    include_wfi_glosses: bool,
    license_class: Option<String>,
    license_spdx: Option<String>,
    sign_key: Option<String>,
    key_id: Option<String>,
    json: bool,
}

fn parse_args(args: &[String]) -> Result<PackArgs, String> {
    let cli = crate::cli_args::parse("pack", args)?;
    let [grammar] = cli.positionals() else {
        return Err(crate::cli_args::usage(
            "pack requires exactly one <grammar> positional argument",
        ));
    };
    let mut out_path = None;
    let mut text_policy = None;
    let mut tier0 = None;
    let mut training_counts = None;
    let mut word_counts = None;
    let mut corpus_name = None;
    let mut corpus_rights = None;
    let mut attach_mlm = None;
    let mut attach_mlv = None;
    let mut attach_weights = None;
    let mut strip_weights = false;
    let mut no_screen = false;
    let mut template_stage = false;
    let mut compress = false;
    let mut include_wfi_glosses = false;
    let mut license_class = None;
    let mut license_spdx = None;
    let mut sign_key = None;
    let mut key_id = None;
    let mut json = false;
    for flag in cli.flags() {
        let value = flag.value.as_deref().unwrap_or_default();
        match flag.name {
            "--out" => out_path = Some(value.to_string()),
            "--text-policy" => text_policy = Some(value.to_string()),
            "--tier0" => tier0 = Some(value.to_string()),
            "--training-counts" => training_counts = Some(value.to_string()),
            "--word-counts" => word_counts = Some(value.to_string()),
            "--corpus-name" => corpus_name = Some(value.to_string()),
            "--corpus-rights" => corpus_rights = Some(value.to_string()),
            "--attach-mlm" => attach_mlm = Some(value.to_string()),
            "--attach-mlv" => attach_mlv = Some(value.to_string()),
            "--attach-weights" => attach_weights = Some(value.to_string()),
            "--strip-weights" => strip_weights = true,
            "--no-screen" => no_screen = true,
            "--template-stage" => {
                template_stage = match value {
                    "on" => true,
                    "off" => false,
                    other => {
                        return Err(crate::cli_args::usage(format!(
                            "invalid --template-stage {other:?}: expected on or off"
                        )));
                    }
                };
            }
            "--compress" => compress = true,
            "--include-wfi-glosses" => include_wfi_glosses = true,
            "--license-class" => license_class = Some(value.to_string()),
            "--license-spdx" => license_spdx = Some(value.to_string()),
            "--sign-key" => sign_key = Some(value.to_string()),
            "--key-id" => key_id = Some(value.to_string()),
            "--json" => json = true,
            other => unreachable!("pack declares no flag {other}"),
        }
    }
    let out_path = out_path.ok_or_else(|| crate::cli_args::usage("--out <path> is required"))?;
    if key_id.is_some() && sign_key.is_none() {
        return Err(crate::cli_args::usage("--key-id requires --sign-key"));
    }
    if license_spdx.is_some() && license_class.is_none() {
        return Err(crate::cli_args::usage(
            "--license-spdx requires --license-class",
        ));
    }
    if no_screen && template_stage {
        return Err(crate::cli_args::usage(
            "--template-stage on cannot be combined with --no-screen",
        ));
    }
    if word_counts.is_some() && training_counts.is_none() {
        return Err(crate::cli_args::usage(
            "--word-counts requires --training-counts",
        ));
    }
    if (corpus_name.is_some() || corpus_rights.is_some()) && training_counts.is_none() {
        return Err(crate::cli_args::usage(
            "--corpus-name and --corpus-rights require --training-counts",
        ));
    }
    if attach_weights.is_some() && strip_weights {
        return Err(crate::cli_args::usage(
            "--attach-weights and --strip-weights cannot be combined",
        ));
    }
    Ok(PackArgs {
        grammar: grammar.to_string(),
        out_path,
        text_policy,
        tier0,
        training_counts,
        word_counts,
        corpus_name,
        corpus_rights,
        attach_mlm,
        attach_mlv,
        attach_weights,
        strip_weights,
        no_screen,
        template_stage,
        compress,
        include_wfi_glosses,
        license_class,
        license_spdx,
        sign_key,
        key_id,
        json,
    })
}

const MAX_TIER0_INPUT_BYTES: u64 = 16 * 1024 * 1024;

fn read_text_policy(path: &str) -> Result<(String, TextPolicyDelta), String> {
    let max = DEFAULT_MAX_TEXT_POLICY_BYTES as u64;
    let stat = fs::metadata(path)
        .map_err(|e| cli_error::bad_request(format!("cannot read --text-policy {path}: {e}")))?;
    if !stat.is_file() {
        return Err(cli_error::bad_request(format!(
            "cannot read --text-policy {path}: it is not a regular file"
        )));
    }
    let file = fs::File::open(path)
        .map_err(|e| cli_error::bad_request(format!("cannot read --text-policy {path}: {e}")))?;
    let mut bytes = Vec::new();
    file.take(max + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| cli_error::bad_request(format!("cannot read --text-policy {path}: {e}")))?;
    if bytes.len() as u64 > max {
        return Err(cli_error::bad_request(format!(
            "--text-policy {path} exceeds {max} bytes"
        )));
    }
    let text = String::from_utf8(bytes).map_err(|e| {
        cli_error::bad_request(format!("--text-policy {path} is not valid UTF-8: {e}"))
    })?;
    let delta = TextPolicyDelta::from_text(&text).map_err(|e| {
        cli_error::bad_request(format!("invalid --text-policy {path}: {}", e.message))
    })?;
    Ok((text, delta))
}

const MAX_SIGN_KEY_BYTES: u64 = 64 * 1024;

fn read_signing_seed(path: &str) -> Result<[u8; 32], String> {
    let stat = fs::metadata(path)
        .map_err(|e| cli_error::bad_request(format!("cannot read --sign-key {path}: {e}")))?;
    if !stat.is_file() {
        return Err(cli_error::bad_request(format!(
            "cannot read --sign-key {path}: it is not a regular file"
        )));
    }
    let file = fs::File::open(path)
        .map_err(|e| cli_error::bad_request(format!("cannot read --sign-key {path}: {e}")))?;
    let mut raw = Vec::new();
    file.take(MAX_SIGN_KEY_BYTES + 1)
        .read_to_end(&mut raw)
        .map_err(|e| cli_error::bad_request(format!("cannot read --sign-key {path}: {e}")))?;
    if raw.len() as u64 > MAX_SIGN_KEY_BYTES {
        return Err(cli_error::bad_request(format!(
            "--sign-key {path} exceeds {MAX_SIGN_KEY_BYTES} bytes"
        )));
    }
    if raw.len() == 32 {
        let mut seed = [0u8; 32];
        seed.copy_from_slice(&raw);
        return Ok(seed);
    }
    let text = std::str::from_utf8(&raw)
        .map_err(|_| cli_error::bad_request("--sign-key must be 32 raw bytes or 64 hex chars"))?
        .trim();
    if text.len() != 64 {
        return Err(cli_error::bad_request(
            "--sign-key must be 32 raw bytes or 64 hex chars",
        ));
    }
    let mut seed = [0u8; 32];
    let bytes = text.as_bytes();
    for i in 0..32 {
        let hi = (bytes[i * 2] as char)
            .to_digit(16)
            .ok_or_else(|| cli_error::bad_request("--sign-key contains invalid hex"))?;
        let lo = (bytes[i * 2 + 1] as char)
            .to_digit(16)
            .ok_or_else(|| cli_error::bad_request("--sign-key contains invalid hex"))?;
        seed[i] = ((hi << 4) | lo) as u8;
    }
    Ok(seed)
}

fn build_tier0(
    grammar: &Arc<pg_grammar::model::Grammar>,
    wordlist_path: &str,
) -> Result<(Vec<u8>, usize), String> {
    let stat = fs::metadata(wordlist_path)
        .map_err(|e| cli_error::bad_request(format!("cannot read --tier0 {wordlist_path}: {e}")))?;
    if !stat.is_file() {
        return Err(cli_error::bad_request(format!(
            "cannot read --tier0 {wordlist_path}: it is not a regular file"
        )));
    }
    let file = fs::File::open(wordlist_path)
        .map_err(|e| cli_error::bad_request(format!("cannot read --tier0 {wordlist_path}: {e}")))?;
    let mut raw = Vec::new();
    file.take(MAX_TIER0_INPUT_BYTES + 1)
        .read_to_end(&mut raw)
        .map_err(|e| cli_error::bad_request(format!("cannot read --tier0 {wordlist_path}: {e}")))?;
    if raw.len() as u64 > MAX_TIER0_INPUT_BYTES {
        return Err(cli_error::bad_request(format!(
            "--tier0 {wordlist_path} exceeds {MAX_TIER0_INPUT_BYTES} bytes"
        )));
    }
    let text = String::from_utf8(raw).map_err(|e| {
        cli_error::bad_request(format!("--tier0 {wordlist_path} is not valid UTF-8: {e}"))
    })?;
    let morpher = pg_parse::EngineConfig::cli().build(Arc::clone(grammar));
    let opts = ParseOptions::default().with_guess_root(false);
    let mut seen = std::collections::BTreeSet::new();
    for line in text.lines() {
        let line = line.trim_end_matches('\r');
        let word = line.split('\t').next().unwrap_or("").trim();
        if word.is_empty() || seen.contains(word) {
            continue;
        }
        let outcome = morpher.parse_word_opts(word, &opts);
        if !outcome.analyses.is_empty() {
            seen.insert(word.to_string());
            if seen.len() >= MAX_TIER0_WORDS {
                break;
            }
        }
    }
    let list = Tier0AcceptedList::from_words(seen, MAX_TIER0_WORDS)
        .map_err(|e| cli_error::bad_request(format!("invalid --tier0 list: {e}")))?;
    let count = list.len();
    Ok((list.encode(), count))
}

fn gzip_bytes(bytes: &[u8]) -> Result<Vec<u8>, String> {
    use std::io::Write;
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    encoder
        .write_all(bytes)
        .map_err(|e| cli_error::typed("internal", format!("gzip compress failed: {e}")))?;
    encoder
        .finish()
        .map_err(|e| cli_error::typed("internal", format!("gzip finish failed: {e}")))
}

fn encode_screen_for_pack(
    layers: &pg_cascade::CascadeLayers,
    screen: &mut pg_cascade::screen::Screen,
    max_screen_bytes: usize,
) -> Vec<u8> {
    let encoded = layers.encode_with_screen(screen);
    if encoded.len() > max_screen_bytes && screen.has_surface_nfa() {
        screen.drop_surface_nfa();
        return layers.encode_with_screen(screen);
    }
    encoded
}

fn build_screen_bytes(
    grammar: &pg_grammar::model::Grammar,
    template_stage: bool,
) -> (
    Option<Vec<u8>>,
    &'static str,
    Vec<pg_pack::BackendAssessment>,
) {
    use pg_foma::cascade_intersect::{
        build_cascade, build_cascade_staged, OpCaps, TemplateStage, FOMA_BUILD_UNITS,
    };
    let skip_stage_for_guess = grammar.guess_roots
        && grammar
            .entries
            .iter()
            .any(|e| e.allomorphs.iter().any(|a| a.is_pattern));
    let mut meter = pg_cascade::BuildMeter::default_limits();
    let result = if template_stage && !skip_stage_for_guess {
        build_cascade_staged(
            grammar,
            false,
            &mut meter,
            FOMA_BUILD_UNITS,
            OpCaps::SCREEN,
            Some(TemplateStage::default()),
        )
        .map(|(layers, _)| layers)
    } else {
        build_cascade(grammar, false, &mut meter).map(|(layers, _)| layers)
    };
    match result {
        Ok(layers) => {
            let screen = (!layers.supplied_roots).then(|| {
                layers.reduced_screen(
                    Default::default(),
                    Default::default(),
                    &mut pg_cascade::BuildMeter::default_limits(),
                    &Default::default(),
                )
            });
            let max_screen_bytes = pg_pack::PackLimits::untrusted_wasm()
                .version
                .max_screen_bytes as usize;
            let encoded = match screen {
                Some(Ok(mut screen)) => {
                    encode_screen_for_pack(&layers, &mut screen, max_screen_bytes)
                }
                _ => layers.encode_bytes(),
            };
            let assessment = pg_pack::BackendAssessment {
                backend: "cascade".to_string(),
                decision: "admit".to_string(),
                status: "accepted".to_string(),
                findings: vec![],
                failed_predicates: vec![],
                shapes: vec![],
                cost_evidence: vec![],
                advice_references: vec![],
                status_detail: None,
            };
            (Some(encoded), "built", vec![assessment])
        }
        Err(err) => {
            let detail = err.text();
            let assessment = pg_pack::BackendAssessment {
                backend: "cascade".to_string(),
                decision: "refuse".to_string(),
                status: "refused".to_string(),
                findings: vec![],
                failed_predicates: vec![],
                shapes: vec![],
                cost_evidence: vec![],
                advice_references: vec![],
                status_detail: Some(detail),
            };
            (None, "refused", vec![assessment])
        }
    }
}

fn build_license(
    class: Option<&str>,
    spdx: Option<&str>,
) -> Result<Option<LicenseDeclaration>, String> {
    let Some(class) = class else {
        return Ok(None);
    };
    let class = match class {
        "open" => LicenseClass::Open,
        "commercial" => LicenseClass::Commercial,
        other => {
            return Err(crate::cli_args::usage(format!(
                "invalid --license-class {other:?}: expected open or commercial"
            )));
        }
    };
    Ok(Some(LicenseDeclaration {
        class,
        identifier: spdx.map(str::to_string),
        text_or_reference: None,
        publisher: None,
    }))
}

fn engine_semver() -> (u32, u32, u32) {
    (
        env!("CARGO_PKG_VERSION_MAJOR").parse().unwrap_or(0),
        env!("CARGO_PKG_VERSION_MINOR").parse().unwrap_or(0),
        env!("CARGO_PKG_VERSION_PATCH").parse().unwrap_or(0),
    )
}

fn is_pgpack_input(path: &str) -> bool {
    if Path::new(path)
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("pgpack"))
    {
        return true;
    }
    let Ok(stat) = fs::metadata(path) else {
        return false;
    };
    if !stat.is_file() {
        return false;
    }
    let Ok(mut file) = fs::File::open(path) else {
        return false;
    };
    let mut magic = [0u8; 8];
    file.read_exact(&mut magic).is_ok() && magic == pg_pack::MAGIC
}

fn read_training_counts(path: &str, max_bytes: u64) -> Result<MorphemeStats, String> {
    let stat = fs::metadata(path).map_err(|e| {
        cli_error::bad_request(format!("cannot read --training-counts {path}: {e}"))
    })?;
    if !stat.is_file() {
        return Err(cli_error::bad_request(format!(
            "cannot read --training-counts {path}: it is not a regular file"
        )));
    }
    let file = fs::File::open(path).map_err(|e| {
        cli_error::bad_request(format!("cannot read --training-counts {path}: {e}"))
    })?;
    let mut bytes = Vec::new();
    file.take(max_bytes.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|e| {
            cli_error::bad_request(format!("cannot read --training-counts {path}: {e}"))
        })?;
    if bytes.len() as u64 > max_bytes {
        return Err(cli_error::bad_request(format!(
            "--training-counts {path} exceeds {max_bytes} bytes"
        )));
    }
    serde_json::from_slice(&bytes)
        .map_err(|e| cli_error::bad_request(format!("invalid --training-counts {path}: {e}")))
}

fn read_word_counts(path: &str, max_bytes: u64) -> Result<Vec<(String, u32)>, String> {
    let stat = fs::metadata(path)
        .map_err(|e| cli_error::bad_request(format!("cannot read --word-counts {path}: {e}")))?;
    if !stat.is_file() {
        return Err(cli_error::bad_request(format!(
            "cannot read --word-counts {path}: it is not a regular file"
        )));
    }
    let file = fs::File::open(path)
        .map_err(|e| cli_error::bad_request(format!("cannot read --word-counts {path}: {e}")))?;
    let mut bytes = Vec::new();
    file.take(max_bytes.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|e| cli_error::bad_request(format!("cannot read --word-counts {path}: {e}")))?;
    if bytes.len() as u64 > max_bytes {
        return Err(cli_error::bad_request(format!(
            "--word-counts {path} exceeds {max_bytes} bytes"
        )));
    }
    let text = String::from_utf8(bytes).map_err(|e| {
        cli_error::bad_request(format!("invalid UTF-8 in --word-counts {path}: {e}"))
    })?;
    let trimmed = text.strip_prefix('\u{feff}').unwrap_or(&text).trim();
    let raw_pairs: Vec<(String, u32)> = if trimmed.starts_with('[') {
        serde_json::from_str(trimmed).map_err(|e| {
            cli_error::bad_request(format!("invalid JSON in --word-counts {path}: {e}"))
        })?
    } else {
        let mut parsed = Vec::new();
        for (idx, line) in trimmed.lines().enumerate() {
            let line = line.strip_suffix('\r').unwrap_or(line);
            if line.is_empty() {
                continue;
            }
            let Some((word, count_str)) = line.split_once('\t') else {
                return Err(cli_error::bad_request(format!(
                    "--word-counts {path} line {}: expected word<TAB>count",
                    idx + 1
                )));
            };
            if count_str.contains('\t') {
                return Err(cli_error::bad_request(format!(
                    "--word-counts {path} line {}: expected exactly two tab-separated fields",
                    idx + 1
                )));
            }
            let count: u32 = count_str.trim().parse().map_err(|e| {
                cli_error::bad_request(format!(
                    "--word-counts {path} line {}: invalid count {count_str:?}: {e}",
                    idx + 1
                ))
            })?;
            parsed.push((word.to_string(), count));
        }
        parsed
    };
    let mut merged: BTreeMap<String, u32> = BTreeMap::new();
    for (word, count) in raw_pairs {
        if word.is_empty() {
            return Err(cli_error::bad_request(format!(
                "--word-counts {path} contains an empty word"
            )));
        }
        if count == 0 {
            return Err(cli_error::bad_request(format!(
                "--word-counts {path} entry {word:?} has count 0"
            )));
        }
        let nfc: String = word.nfc().collect();
        if !merged.contains_key(&nfc) && merged.len() >= MAX_TYPES_PER_TEXT {
            return Err(cli_error::bad_request(format!(
                "--word-counts {path} exceeds limit of {MAX_TYPES_PER_TEXT} distinct words"
            )));
        }
        let slot = merged.entry(nfc.clone()).or_insert(0);
        *slot = slot.checked_add(count).ok_or_else(|| {
            cli_error::bad_request(format!(
                "--word-counts {path} count overflow for word {nfc:?}"
            ))
        })?;
    }
    if merged.is_empty() {
        return Err(cli_error::bad_request(format!(
            "--word-counts {path} must not be empty"
        )));
    }
    Ok(merged.into_iter().collect())
}

fn encode_bounded_training(
    stats: &MorphemeStats,
    corpus_name: Option<String>,
    corpus_rights: Option<String>,
    grammar_id: Option<String>,
    semantic_hash: Option<String>,
    word_counts: Option<&[(String, u32)]>,
    max_bytes: u64,
) -> Result<Vec<u8>, String> {
    let bytes = encode_pack_morpheme_stats_with_words(
        stats,
        corpus_name,
        corpus_rights,
        grammar_id,
        semantic_hash,
        word_counts,
    )
    .map_err(|e| cli_error::bad_request(format!("invalid --training-counts: {e}")))?;
    if bytes.len() as u64 > max_bytes {
        return Err(cli_error::bad_request(format!(
            "encoded TRNG envelope ({} bytes) exceeds limit of {max_bytes} bytes",
            bytes.len()
        )));
    }
    Ok(bytes)
}

fn write_atomic(out_path: &str, bytes: &[u8]) -> Result<(), String> {
    let out = Path::new(out_path);
    let parent = match out.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };
    fs::create_dir_all(parent).map_err(|e| {
        cli_error::typed(
            "output_unwritable",
            format!("cannot create directory {}: {e}", parent.display()),
        )
    })?;
    let mut tmp = tempfile::NamedTempFile::new_in(parent).map_err(|e| {
        cli_error::typed(
            "output_unwritable",
            format!("cannot create temp file in {}: {e}", parent.display()),
        )
    })?;
    std::io::Write::write_all(&mut tmp, bytes).map_err(|e| {
        cli_error::typed("output_unwritable", format!("cannot write {out_path}: {e}"))
    })?;
    tmp.persist(out).map_err(|e| {
        cli_error::typed(
            "output_unwritable",
            format!("cannot finalize {out_path}: {}", e.error),
        )
    })?;
    Ok(())
}

fn read_bounded_file(flag: &str, path: &str, max_bytes: u64) -> Result<Vec<u8>, String> {
    let stat = fs::metadata(path)
        .map_err(|e| cli_error::bad_request(format!("cannot read {flag} {path}: {e}")))?;
    if !stat.is_file() {
        return Err(cli_error::bad_request(format!(
            "cannot read {flag} {path}: it is not a regular file"
        )));
    }
    let file = fs::File::open(path)
        .map_err(|e| cli_error::bad_request(format!("cannot read {flag} {path}: {e}")))?;
    let mut bytes = Vec::new();
    file.take(max_bytes.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|e| cli_error::bad_request(format!("cannot read {flag} {path}: {e}")))?;
    if bytes.len() as u64 > max_bytes {
        return Err(cli_error::bad_request(format!(
            "{flag} {path} exceeds {max_bytes} bytes"
        )));
    }
    Ok(bytes)
}

fn read_mlv_bytes(path: &str, max_bytes: u64) -> Result<Vec<u8>, String> {
    let bytes = read_bounded_file("--attach-mlv", path, max_bytes)?;
    pg_service::ranking::MorphLmVocab::from_json_bytes(&bytes)
        .map_err(|e| cli_error::bad_request(format!("invalid --attach-mlv {path}: {e}")))?;
    Ok(bytes)
}

fn read_speller_weights(path: &str, max_bytes: u64) -> Result<Vec<u8>, String> {
    let bytes = read_bounded_file("--attach-weights", path, max_bytes)?;
    let text = std::str::from_utf8(&bytes).map_err(|e| {
        cli_error::bad_request(format!("invalid UTF-8 in --attach-weights {path}: {e}"))
    })?;
    pg_service::suggest_weights::SuggestWeights::from_text(text).map_err(|e| {
        cli_error::bad_request(format!("invalid --attach-weights {path}: {}", e.message))
    })?;
    Ok(bytes)
}

fn attach_training_to_pgpack(parsed: PackArgs) -> Result<(), String> {
    if parsed.training_counts.is_none()
        && parsed.attach_mlm.is_none()
        && parsed.attach_mlv.is_none()
        && parsed.attach_weights.is_none()
        && !parsed.strip_weights
    {
        return Err(crate::cli_args::usage(
            "when <grammar> is an existing .pgpack, pass --training-counts, --attach-mlm, --attach-mlv, --attach-weights, and/or --strip-weights",
        ));
    }
    if parsed.text_policy.is_some()
        || parsed.tier0.is_some()
        || parsed.no_screen
        || parsed.template_stage
        || parsed.compress
        || parsed.license_class.is_some()
        || parsed.license_spdx.is_some()
        || parsed.sign_key.is_some()
        || parsed.key_id.is_some()
    {
        return Err(crate::cli_args::usage(
            "attaching unsigned sections to an existing .pgpack preserves its manifest and signature; omit pack-build flags",
        ));
    }

    let limits = PackLimits::untrusted_native();
    let stat = fs::metadata(&parsed.grammar)
        .map_err(|e| cli_error::bad_request(format!("cannot read {}: {e}", parsed.grammar)))?;
    if !stat.is_file() {
        return Err(cli_error::bad_request(format!(
            "cannot read {}: it is not a regular file",
            parsed.grammar
        )));
    }
    if stat.len() > limits.version.max_total_bytes {
        return Err(cli_error::bad_request(format!(
            "input pack {} ({} bytes) exceeds limit of {} bytes",
            parsed.grammar,
            stat.len(),
            limits.version.max_total_bytes
        )));
    }
    let file = fs::File::open(&parsed.grammar)
        .map_err(|e| cli_error::bad_request(format!("cannot read {}: {e}", parsed.grammar)))?;
    let mut existing = Vec::new();
    file.take(limits.version.max_total_bytes.saturating_add(1))
        .read_to_end(&mut existing)
        .map_err(|e| cli_error::bad_request(format!("cannot read {}: {e}", parsed.grammar)))?;
    if existing.len() as u64 > limits.version.max_total_bytes {
        return Err(cli_error::bad_request(format!(
            "input pack {} exceeds limit of {} bytes",
            parsed.grammar, limits.version.max_total_bytes
        )));
    }

    let read = read_pack_with_limits(&existing, limits)
        .map_err(|e| cli_error::bad_request(format!("invalid input .pgpack: {e}")))?;
    let mut updated = existing;
    let mut inventory_match: Option<bool> = None;
    let bundle =
        if parsed.training_counts.is_some() || parsed.attach_mlm.is_some() {
            Some(pg_service::decode_pack_bundle(&read, &limits).map_err(|e| {
                cli_error::bad_request(format!("invalid input .pgpack payload: {e}"))
            })?)
        } else {
            None
        };

    if let Some(training_path) = parsed.training_counts.as_deref() {
        let stats = read_training_counts(training_path, limits.version.max_training_bytes)?;
        let word_counts = parsed
            .word_counts
            .as_deref()
            .map(|p| read_word_counts(p, limits.version.max_training_bytes))
            .transpose()?;
        let bundle = bundle
            .as_ref()
            .expect("bundle decoded for --training-counts");
        let matches = inventory_digest_of(&bundle.grammar).map_err(|e| {
            cli_error::bad_request(format!(
                "cannot compute grammar inventory digest for --training-counts: {e}"
            ))
        })? == stats.inventory_digest;
        inventory_match = Some(matches);
        let semantic_hash = Some(bundle.source.semantic_hash.clone());
        let training_bytes = encode_bounded_training(
            &stats,
            parsed.corpus_name,
            parsed.corpus_rights,
            Some(read.manifest.grammar_id.clone()),
            semantic_hash,
            word_counts.as_deref(),
            limits.version.max_training_bytes,
        )?;
        updated = replace_training_section_v2(&updated, Some(&training_bytes), limits)
            .map_err(|e| cli_error::bad_request(format!("cannot update TRNG section: {e}")))?;
    }
    if let Some(mlm_path) = parsed.attach_mlm.as_deref() {
        let mlm_bytes =
            read_bounded_file("--attach-mlm", mlm_path, limits.version.max_morphlm_bytes)?;
        let bundle = bundle.as_ref().expect("bundle decoded for --attach-mlm");
        pg_service::verify_morphlm_bytes(&mlm_bytes, &bundle.source.semantic_hash, &bundle.grammar)
            .map_err(|e| cli_error::bad_request(format!("invalid --attach-mlm {mlm_path}: {e}")))?;
        updated = replace_morphlm_section_v2(&updated, Some(&mlm_bytes), limits)
            .map_err(|e| cli_error::bad_request(format!("cannot update MLM1 section: {e}")))?;
    }
    if let Some(mlv_path) = parsed.attach_mlv.as_deref() {
        let mlv_bytes = read_mlv_bytes(mlv_path, limits.version.max_morphlm_vocab_bytes)?;
        updated = replace_morphlm_vocab_section_v2(&updated, Some(&mlv_bytes), limits)
            .map_err(|e| cli_error::bad_request(format!("cannot update MLV1 section: {e}")))?;
    }
    if let Some(weights_path) = parsed.attach_weights.as_deref() {
        if read.container_version != 2 {
            return Err(cli_error::bad_request(
                "--attach-weights requires a container v2 .pgpack",
            ));
        }
        let weights_bytes =
            read_speller_weights(weights_path, limits.version.max_speller_weights_bytes)?;
        updated = replace_speller_weights_section_v2(&updated, Some(&weights_bytes), limits)
            .map_err(|e| cli_error::bad_request(format!("cannot update SWGT section: {e}")))?;
    }
    if parsed.strip_weights {
        if read.container_version != 2 {
            return Err(cli_error::bad_request(
                "--strip-weights requires a container v2 .pgpack",
            ));
        }
        updated = replace_speller_weights_section_v2(&updated, None, limits)
            .map_err(|e| cli_error::bad_request(format!("cannot strip SWGT section: {e}")))?;
    }

    let updated_read = read_pack_with_limits(&updated, limits)
        .map_err(|e| cli_error::typed("internal", format!("updated .pgpack failed check: {e}")))?;
    write_atomic(&parsed.out_path, &updated)?;

    if !parsed.json && inventory_match == Some(false) {
        crate::surface::notice(
            "pangloss pack: TRNG inventoryDigest does not match the pack grammar; runtime will report mismatch",
        );
    }

    if parsed.json {
        let mut sections = json!({
            "runtimeBytes": updated_read.runtime_payload.len(),
            "metaBytes": updated_read.meta_payload.as_ref().map_or(0, Vec::len),
            "screenBytes": updated_read.screen_payload.as_ref().map_or(0, Vec::len),
            "tier0Bytes": updated_read.tier0_payload.as_ref().map_or(0, Vec::len),
            "trainingBytes": updated_read.training_payload.as_ref().map_or(0, Vec::len),
            "compressed": updated_read.runtime_flags & SECTION_FLAG_GZIP != 0
                || updated_read.screen_flags & SECTION_FLAG_GZIP != 0,
        });
        if let Some(mlm) = &updated_read.morphlm_payload {
            sections["morphlmBytes"] = json!(mlm.len());
        }
        if let Some(mlv) = &updated_read.morphlm_vocab_payload {
            sections["morphlmVocabBytes"] = json!(mlv.len());
        }
        if let Some(swgt) = &updated_read.speller_weights_payload {
            sections["spellerWeightsBytes"] = json!(swgt.len());
        }
        let mut summary = json!({
            "schema": "pangloss.pack",
            "schemaVersion": 1,
            "grammarId": updated_read.manifest.grammar_id,
            "containerVersion": updated_read.container_version,
            "out": parsed.out_path,
            "totalBytes": updated.len(),
            "sections": sections,
            "hasTextPolicy": updated_read.manifest.text_policy.is_some(),
            "hasTrainingCounts": updated_read.training_payload.is_some(),
            "signed": updated_read.manifest.signature.is_some(),
            "signatureState": updated_read.signature_state,
        });
        if let Some(matches) = inventory_match {
            summary["trainingInventoryMatch"] = json!(matches);
        }
        if updated_read.morphlm_payload.is_some() {
            summary["hasMorphLm"] = json!(true);
        }
        if updated_read.morphlm_vocab_payload.is_some() {
            summary["hasMorphLmVocab"] = json!(true);
        }
        if updated_read.speller_weights_payload.is_some() {
            summary["hasSpellerWeights"] = json!(true);
        }
        println!(
            "{}",
            serde_json::to_string_pretty(&summary).expect("pack summary serializes")
        );
    }

    Ok(())
}

pub(crate) fn run_pack(args: &[String]) -> Result<(), String> {
    let parsed = parse_args(args)?;
    if is_pgpack_input(&parsed.grammar) {
        return attach_training_to_pgpack(parsed);
    }
    if parsed.strip_weights {
        return Err(crate::cli_args::usage(
            "--strip-weights requires an existing .pgpack input",
        ));
    }
    let limits = PackLimits::untrusted_native();
    let training_stats = parsed
        .training_counts
        .as_deref()
        .map(|p| read_training_counts(p, limits.version.max_training_bytes))
        .transpose()?;
    let word_counts = parsed
        .word_counts
        .as_deref()
        .map(|p| read_word_counts(p, limits.version.max_training_bytes))
        .transpose()?;
    let morphlm_payload = parsed
        .attach_mlm
        .as_deref()
        .map(|p| read_bounded_file("--attach-mlm", p, limits.version.max_morphlm_bytes))
        .transpose()?;
    let morphlm_vocab_payload = parsed
        .attach_mlv
        .as_deref()
        .map(|p| read_mlv_bytes(p, limits.version.max_morphlm_vocab_bytes))
        .transpose()?;
    let speller_weights_payload = parsed
        .attach_weights
        .as_deref()
        .map(|p| read_speller_weights(p, limits.version.max_speller_weights_bytes))
        .transpose()?;
    let text_policy_pair = parsed
        .text_policy
        .as_deref()
        .map(read_text_policy)
        .transpose()?;
    let license = build_license(
        parsed.license_class.as_deref(),
        parsed.license_spdx.as_deref(),
    )?;
    let signing_seed = parsed
        .sign_key
        .as_deref()
        .map(read_signing_seed)
        .transpose()?;

    let loaded = crate::load_grammar_impl_with_wfi_glosses(
        &parsed.grammar,
        true,
        crate::StatsIdentityRequest::None,
        parsed.include_wfi_glosses,
    )
    .map_err(|e| e.into_command_error())?;
    let metadata = loaded
        .metadata
        .ok_or_else(|| "rich trace metadata was not captured".to_string())?;
    let text_policy = match text_policy_pair {
        Some((text, delta)) => {
            if let Some(lang) = delta.language.as_deref() {
                let matches = metadata.vernacular_writing_systems.is_empty()
                    || metadata
                        .vernacular_writing_systems
                        .iter()
                        .any(|tag| tag.eq_ignore_ascii_case(lang));
                if !matches {
                    return Err(cli_error::bad_request(format!(
                        "--text-policy language {lang:?} does not match grammar vernacular writing systems ({})",
                        metadata.vernacular_writing_systems.join(", ")
                    )));
                }
            }
            Some(text)
        }
        None => None,
    };
    let source = GrammarSource {
        semantic_hash: metadata
            .grammar_hash
            .clone()
            .ok_or_else(|| "grammar hash was not captured".to_string())?,
        writing_system_digest: metadata.writing_system_digest.clone(),
    };
    if let (Some(mlm_path), Some(mlm_bytes)) =
        (parsed.attach_mlm.as_deref(), morphlm_payload.as_deref())
    {
        pg_service::verify_morphlm_bytes(mlm_bytes, &source.semantic_hash, &loaded.grammar)
            .map_err(|e| cli_error::bad_request(format!("invalid --attach-mlm {mlm_path}: {e}")))?;
    }
    let engine = Engine {
        version: env!("CARGO_PKG_VERSION").to_string(),
        build: pg_service::ENGINE_BUILD.to_string(),
    };
    let grammar_id = GrammarIdParts::new(&source, &engine).id();

    let pg_service::EncodedRuntime {
        bytes: raw_runtime,
        catalog,
    } = encode_runtime_payload(&loaded.grammar)
        .map_err(|e| cli_error::typed("internal", e.to_string()))?;
    let pack_meta = build_pack_metadata(grammar_id.clone(), &source, &metadata, catalog);
    let raw_meta = encode_pack_metadata(&pack_meta)
        .map_err(|e| cli_error::typed("internal", e.to_string()))?;
    // The container checks stored sizes; the loader holds the expanded JSON to the same limits.
    for (section, len, limit) in [
        (
            "RUNT",
            raw_runtime.len(),
            limits.version.max_runtime_payload_bytes,
        ),
        ("META", raw_meta.len(), limits.version.max_meta_bytes),
    ] {
        if len as u64 > limit {
            return Err(cli_error::bad_request(format!(
                ".pgpack fails untrusted_native limits: {section} holds {len} bytes, over {limit}"
            )));
        }
    }
    let (raw_runtime, raw_meta) = intern_pack_guids(&raw_runtime, &raw_meta)
        .map_err(|e| cli_error::typed("internal", e.to_string()))?;
    let (runtime_payload, runtime_flags) = if parsed.compress {
        (gzip_bytes(&raw_runtime)?, SECTION_FLAG_GZIP)
    } else {
        (raw_runtime, 0)
    };
    let (meta_payload, meta_flags) = if parsed.compress {
        (gzip_bytes(&raw_meta)?, SECTION_FLAG_GZIP)
    } else {
        (raw_meta, 0)
    };

    let (tier0_payload, tier0_words) = match parsed.tier0.as_deref() {
        Some(path) => {
            let (bytes, count) = build_tier0(&loaded.grammar, path)?;
            (Some(bytes), count)
        }
        None => (None, 0),
    };

    let (raw_screen, screen_status, backend_assessments) = if parsed.no_screen {
        (None, "omitted", vec![])
    } else {
        build_screen_bytes(&loaded.grammar, parsed.template_stage)
    };
    let (screen_payload, screen_flags) = match raw_screen {
        Some(bytes) if parsed.compress => (Some(gzip_bytes(&bytes)?), SECTION_FLAG_GZIP),
        Some(bytes) => (Some(bytes), 0),
        None => (None, 0),
    };

    let (training_payload, training_inventory_match) = match training_stats.as_ref() {
        Some(stats) => {
            let matches = inventory_digest_of(&loaded.grammar).map_err(|e| {
                cli_error::bad_request(format!(
                    "cannot compute grammar inventory digest for --training-counts: {e}"
                ))
            })? == stats.inventory_digest;
            let bytes = encode_bounded_training(
                stats,
                parsed.corpus_name,
                parsed.corpus_rights,
                Some(grammar_id.clone()),
                Some(source.semantic_hash.clone()),
                word_counts.as_deref(),
                limits.version.max_training_bytes,
            )?;
            (Some(bytes), Some(matches))
        }
        None => (None, None),
    };

    let foma_payload: &[u8] = &[];
    let package_fingerprint = fingerprint_v2_hex(
        &runtime_payload,
        foma_payload,
        Some(&meta_payload),
        screen_payload.as_deref(),
        tier0_payload.as_deref(),
    );

    let mut manifest = PackManifest {
        manifest_schema_version: MANIFEST_SCHEMA_VERSION,
        grammar_id: grammar_id.clone(),
        package_fingerprint,
        required_runtime_features: RequiredRuntimeFeatures {
            payload_format_version: pg_service::RUNTIME_PAYLOAD_FORMAT_VERSION,
            runtime_operations: vec![],
            foma_feature_level: 1,
            hc_port_semver: engine_semver(),
            extensions: vec![],
        },
        fst_health: HealthReport::new(vec![]),
        backend_assessments,
        license,
        created_by: format!("pangloss/{}", env!("CARGO_PKG_VERSION")),
        created_at: String::new(),
        text_policy,
        signature: None,
    };

    if let Some(seed) = &signing_seed {
        let unsigned = manifest.to_canonical_json();
        let message = signature::domain_separated_signed_bytes_v2(
            pg_pack::CONTAINER_VERSION,
            unsigned.as_bytes(),
            &runtime_payload,
            runtime_flags,
            foma_payload,
            Some(&meta_payload),
            meta_flags,
            screen_payload.as_deref(),
            screen_flags,
            tier0_payload.as_deref(),
        );
        manifest.signature = Some(sign(seed, &message, parsed.key_id));
    }

    let signed = manifest.signature.is_some();
    let pack_bytes = write_pack_v2(
        &manifest,
        &PackV2Sections {
            runtime_payload: &runtime_payload,
            runtime_flags,
            foma_payload,
            meta_payload: Some(&meta_payload),
            meta_flags,
            screen_payload: screen_payload.as_deref(),
            screen_flags,
            tier0_payload: tier0_payload.as_deref(),
            training_payload: training_payload.as_deref(),
            morphlm_payload: morphlm_payload.as_deref(),
            morphlm_vocab_payload: morphlm_vocab_payload.as_deref(),
            speller_weights_payload: speller_weights_payload.as_deref(),
        },
    )
    .map_err(|e| cli_error::bad_request(format!("cannot write .pgpack: {e}")))?;

    read_pack_with_limits(&pack_bytes, limits).map_err(|e| {
        let hint = if parsed.compress {
            "retry without --compress"
        } else {
            "try --compress"
        };
        cli_error::bad_request(format!(
            ".pgpack fails untrusted_native limits ({hint}): {e}"
        ))
    })?;

    write_atomic(&parsed.out_path, &pack_bytes)?;

    if !parsed.json && screen_status == "refused" {
        crate::surface::notice(
            "pangloss pack: SCRN cascade build was refused; pack written without SCRN",
        );
    }
    if !parsed.json && training_inventory_match == Some(false) {
        crate::surface::notice(
            "pangloss pack: TRNG inventoryDigest does not match the packed grammar; runtime will report mismatch",
        );
    }

    if parsed.json {
        let mut sections = json!({
            "runtimeBytes": runtime_payload.len(),
            "metaBytes": meta_payload.len(),
            "screenBytes": screen_payload.as_ref().map_or(0, Vec::len),
            "tier0Bytes": tier0_payload.as_ref().map_or(0, Vec::len),
            "compressed": parsed.compress,
        });
        if let Some(trng) = &training_payload {
            sections["trainingBytes"] = json!(trng.len());
        }
        if let Some(mlm) = &morphlm_payload {
            sections["morphlmBytes"] = json!(mlm.len());
        }
        if let Some(mlv) = &morphlm_vocab_payload {
            sections["morphlmVocabBytes"] = json!(mlv.len());
        }
        if let Some(swgt) = &speller_weights_payload {
            sections["spellerWeightsBytes"] = json!(swgt.len());
        }
        let mut summary = json!({
            "schema": "pangloss.pack",
            "schemaVersion": 1,
            "grammarId": grammar_id,
            "containerVersion": pg_pack::CONTAINER_VERSION,
            "out": parsed.out_path,
            "totalBytes": pack_bytes.len(),
            "sections": sections,
            "tier0Words": tier0_words,
            "screenStatus": screen_status,
            "hasTextPolicy": manifest.text_policy.is_some(),
            "signed": signed,
        });
        if training_payload.is_some() {
            summary["hasTrainingCounts"] = json!(true);
            summary["trainingInventoryMatch"] = json!(training_inventory_match);
        }
        if morphlm_payload.is_some() {
            summary["hasMorphLm"] = json!(true);
        }
        if morphlm_vocab_payload.is_some() {
            summary["hasMorphLmVocab"] = json!(true);
        }
        if speller_weights_payload.is_some() {
            summary["hasSpellerWeights"] = json!(true);
        }
        println!(
            "{}",
            serde_json::to_string_pretty(&summary).expect("pack summary serializes")
        );
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::encode_screen_for_pack;
    use pg_cascade::layer::{Input, NfaBuilder, Output};
    use pg_cascade::screen::SurfaceBuildCaps;
    use pg_cascade::{BuildMeter, CascadeLayers, Interrupt};

    #[test]
    fn encode_screen_for_pack_keeps_within_limit_and_drops_surface_over_limit() {
        let mut meter = BuildMeter::default_limits();
        let mut b = NfaBuilder::new("l0", 4, &mut meter);
        b.add_state(false).unwrap();
        b.add_state(true).unwrap();
        b.set_start(0);
        b.add_arc(0, Input::Eps, Output::Tok(0), 1, &[], 0, 0)
            .unwrap();
        let layers = CascadeLayers {
            layers: vec![b.finish()],
            names: vec!["l0".to_string()],
            phonology: Vec::new(),
            char_ids: std::collections::BTreeMap::from([('a', 0)]),
            supplied_roots: false,
        };
        let mut screen = layers
            .reduced_screen(
                Default::default(),
                Default::default(),
                &mut BuildMeter::default_limits(),
                &Interrupt::never(),
            )
            .expect("builds screen");
        assert!(screen.has_surface_nfa());

        let with_surface = layers.encode_with_screen(&screen);
        let kept = encode_screen_for_pack(&layers, &mut screen, with_surface.len());
        assert_eq!(kept, with_surface);
        assert!(screen.has_surface_nfa());

        let dropped = encode_screen_for_pack(&layers, &mut screen, with_surface.len() - 1);
        assert!(!screen.has_surface_nfa());
        assert_eq!(dropped, layers.encode_with_screen(&screen));
        assert!(dropped.len() < with_surface.len());

        // Re-adding surface succeeds to verify the helper only dropped the optional NFA.
        assert!(screen
            .add_surface_nfa(SurfaceBuildCaps::default(), &Interrupt::never())
            .unwrap());
    }
}
