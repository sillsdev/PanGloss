//! `pangloss pack`: build a `.pgpack` container v2 artifact (`#138`).

use std::fs;
use std::io::Read;
use std::path::Path;
use std::sync::Arc;

use pg_health::health::HealthReport;
use pg_pack::{
    fingerprint_v2_hex, sign, signature, write_pack_v2, LicenseClass, LicenseDeclaration,
    PackManifest, PackV2Sections, RequiredRuntimeFeatures, Tier0AcceptedList,
    DEFAULT_MAX_TEXT_POLICY_BYTES, MANIFEST_SCHEMA_VERSION, MAX_TIER0_WORDS, SECTION_FLAG_GZIP,
};
use pg_parse::ParseOptions;
use pg_service::session::{Engine, GrammarIdParts, GrammarSource};
use pg_service::{
    build_pack_metadata, encode_pack_metadata, encode_runtime_payload, TextPolicyDelta,
};
use serde_json::json;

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
    no_screen: bool,
    template_stage: bool,
    compress: bool,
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
    let mut no_screen = false;
    let mut template_stage = false;
    let mut compress = false;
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
    Ok(PackArgs {
        grammar: grammar.to_string(),
        out_path,
        text_policy,
        tier0,
        no_screen,
        template_stage,
        compress,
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

#[cfg(feature = "foma-tools")]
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
    let mut meter = pg_cascade::BuildMeter::default_limits();
    let result = if template_stage {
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
            let encoded = layers.encode_bytes();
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

#[cfg(not(feature = "foma-tools"))]
fn build_screen_bytes(
    _grammar: &pg_grammar::model::Grammar,
    _template_stage: bool,
) -> (
    Option<Vec<u8>>,
    &'static str,
    Vec<pg_pack::BackendAssessment>,
) {
    let assessment = pg_pack::BackendAssessment {
        backend: "cascade".to_string(),
        decision: "refuse".to_string(),
        status: "missing".to_string(),
        findings: vec![],
        failed_predicates: vec![],
        shapes: vec![],
        cost_evidence: vec![],
        advice_references: vec![],
        status_detail: Some("built without foma-tools".to_string()),
    };
    (None, "unavailable", vec![assessment])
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

pub(crate) fn run_pack(args: &[String]) -> Result<(), String> {
    let parsed = parse_args(args)?;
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

    let loaded = crate::load_grammar_impl(&parsed.grammar, true, crate::StatsIdentityRequest::None)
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
    let engine = Engine {
        version: env!("CARGO_PKG_VERSION").to_string(),
        build: pg_service::ENGINE_BUILD.to_string(),
    };
    let grammar_id = GrammarIdParts::new(&source, &engine).id();

    let pg_service::EncodedRuntime {
        bytes: raw_runtime,
        sense_glosses,
        entry_citation_forms,
    } = encode_runtime_payload(&loaded.grammar)
        .map_err(|e| cli_error::typed("internal", e.to_string()))?;
    let (runtime_payload, runtime_flags) = if parsed.compress {
        (gzip_bytes(&raw_runtime)?, SECTION_FLAG_GZIP)
    } else {
        (raw_runtime, 0)
    };

    let pack_meta = build_pack_metadata(
        grammar_id.clone(),
        &source,
        &metadata,
        sense_glosses,
        entry_citation_forms,
    );
    let meta_payload = encode_pack_metadata(&pack_meta)
        .map_err(|e| cli_error::typed("internal", e.to_string()))?;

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
            screen_payload: screen_payload.as_deref(),
            screen_flags,
            tier0_payload: tier0_payload.as_deref(),
            training_payload: None,
        },
    )
    .map_err(|e| cli_error::bad_request(format!("cannot write .pgpack: {e}")))?;

    if parsed.compress {
        pg_pack::read_pack_with_limits(&pack_bytes, pg_pack::PackLimits::untrusted_native())
            .map_err(|e| {
                cli_error::bad_request(format!(
                    "compressed .pgpack fails untrusted_native limits (retry without --compress): {e}"
                ))
            })?;
    }

    let out_path = Path::new(&parsed.out_path);
    let parent = match out_path.parent() {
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
    std::io::Write::write_all(&mut tmp, &pack_bytes).map_err(|e| {
        cli_error::typed(
            "output_unwritable",
            format!("cannot write {}: {e}", parsed.out_path),
        )
    })?;
    tmp.persist(out_path).map_err(|e| {
        cli_error::typed(
            "output_unwritable",
            format!("cannot finalize {}: {}", parsed.out_path, e.error),
        )
    })?;

    if !parsed.json && screen_status == "refused" {
        crate::surface::notice(
            "pangloss pack: SCRN cascade build was refused; pack written without SCRN",
        );
    }

    if parsed.json {
        let summary = json!({
            "schema": "pangloss.pack",
            "schemaVersion": 1,
            "grammarId": grammar_id,
            "containerVersion": pg_pack::CONTAINER_VERSION,
            "out": parsed.out_path,
            "totalBytes": pack_bytes.len(),
            "sections": {
                "runtimeBytes": runtime_payload.len(),
                "metaBytes": meta_payload.len(),
                "screenBytes": screen_payload.as_ref().map_or(0, Vec::len),
                "tier0Bytes": tier0_payload.as_ref().map_or(0, Vec::len),
                "compressed": parsed.compress,
            },
            "tier0Words": tier0_words,
            "screenStatus": screen_status,
            "hasTextPolicy": manifest.text_policy.is_some(),
            "signed": signed,
        });
        println!(
            "{}",
            serde_json::to_string_pretty(&summary).expect("pack summary serializes")
        );
    }

    Ok(())
}
