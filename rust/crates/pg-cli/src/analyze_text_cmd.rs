//! `analyze-text`: prints `pg_analyzer::analyze_text` as JSON; format in `docs/text-analysis-format.md`.

use pg_analyzer::{
    AnalyzeOptions, DictionaryIdentity, DictionaryPack, LanguagePack, ProfileInput, TextInput,
    TextRequest,
};
use pg_service::{GrammarSource, LoadReport, Session};
use std::time::Duration;

pub(crate) fn run_analyze_text(args: &[String]) -> Result<(), String> {
    let parsed = crate::cli_args::parse("analyze-text", args)?;
    let mut pack_args: Vec<(String, String)> = Vec::new();
    let mut dictionary_args: Vec<(String, String)> = Vec::new();
    let mut work_cap = crate::DEFAULT_WORK_CAP;
    let mut word_mem_cap = Some(pg_parse::morpher::DEFAULT_WORD_MEM_CAP_BYTES);
    let mut timeout = None;
    let mut options = AnalyzeOptions::default();
    for flag in parsed.flags() {
        let v = flag.value.as_deref().unwrap_or_default();
        let integer = |what: &str| {
            v.parse()
                .map_err(|_| crate::cli_error::usage(format!("{what} must be an integer")))
        };
        match flag.name {
            "--pack" => {
                let (language, path) = v
                    .split_once('=')
                    .filter(|(l, p)| !l.is_empty() && !p.is_empty())
                    .ok_or(format!("--pack expects <language>=<grammar>, got {v}"))?;
                pack_args.push((language.into(), path.into()));
            }
            "--dictionary" => dictionary_args.push(parse_dictionary_arg(v)?),
            "--max-suggestion-chars" => {
                options.max_suggestion_chars = Some(integer("--max-suggestion-chars")?);
            }
            "--work-cap" => work_cap = crate::parse_work_cap(v)?,
            "--word-mem-cap-mib" => word_mem_cap = crate::parse_word_mem_cap(v)?,
            "--word-timeout-ms" => {
                timeout = Some(Duration::from_millis(v.parse().map_err(|_| {
                    crate::cli_error::usage("--word-timeout-ms must be an integer")
                })?));
            }
            "--max-checked-occurrences" => {
                options.max_checked_occurrences = Some(integer("--max-checked-occurrences")?);
            }
            "--all-readings" => options.all_readings = true,
            "--max-alternatives" => options.max_alternatives = Some(integer("--max-alternatives")?),
            _ => {}
        }
    }
    let profile_path = parsed
        .value("--profile")
        .ok_or_else(|| crate::cli_args::usage("--profile is required"))?;
    let text_paths = parsed.positionals();
    if text_paths.is_empty() {
        return Err(crate::cli_args::usage("give at least one <text-file>"));
    }

    let profile_text =
        std::fs::read_to_string(profile_path).map_err(|e| format!("read {profile_path}: {e}"))?;
    let profile = if profile_path.ends_with(".json") {
        ProfileInput::Json(&profile_text)
    } else {
        ProfileInput::Ldml {
            identity: profile_path,
            xml: &profile_text,
        }
    };

    let mut grammars = Vec::new();
    for (language, path) in &pack_args {
        let bytes = std::fs::read(path).map_err(|e| format!("read {path}: {e}"))?;
        let (grammar, warnings) = crate::load_grammar(path)?;
        crate::grammar_health::echo_load_warnings(&warnings);
        grammars.push((
            language,
            path,
            crate::stats_manifest::sha256_hex(&bytes),
            grammar,
        ));
    }
    let sessions: Vec<Session> = grammars
        .iter()
        .map(|(_, _, sha, grammar)| {
            Session::open(
                std::sync::Arc::clone(grammar),
                GrammarSource {
                    semantic_hash: sha.clone(),
                    writing_system_digest: None,
                },
                crate::engine_config(work_cap, word_mem_cap, timeout),
                LoadReport::default(),
            )
        })
        .collect();
    let packs: Vec<LanguagePack<'_>> = grammars
        .iter()
        .zip(&sessions)
        .map(|((language, path, sha, _), session)| LanguagePack {
            language: (*language).clone(),
            source_id: (*path).clone(),
            source_sha256: sha.clone(),
            checker: session,
        })
        .collect();

    let dictionaries = dictionary_args
        .iter()
        .map(|(language, prefix)| load_dictionary(language, prefix))
        .collect::<Result<Vec<_>, _>>()?;

    let contents: Vec<String> = text_paths
        .iter()
        .map(|p| std::fs::read_to_string(p).map_err(|e| format!("read {p}: {e}")))
        .collect::<Result<_, _>>()?;
    let texts: Vec<TextInput<'_>> = text_paths
        .iter()
        .zip(&contents)
        .map(|(path, text)| TextInput {
            id: path.as_str().into(),
            text,
            styles: &[],
        })
        .collect();

    let result = pg_analyzer::analyze_text(&TextRequest {
        profile,
        packs: &packs,
        dictionaries: &dictionaries,
        texts: &texts,
        options,
    })?;
    let json = serde_json::to_string_pretty(&result).map_err(|e| e.to_string())?;
    println!("{json}");
    Ok(())
}

/// One `--dictionary <language>=<prefix>` value, shared by `analyze-text` and `serve`.
pub(crate) fn parse_dictionary_arg(value: &str) -> Result<(String, String), String> {
    let (language, prefix) = value
        .split_once('=')
        .filter(|(l, p)| !l.is_empty() && !p.is_empty())
        .ok_or(format!(
            "--dictionary expects <language>=<prefix>, got {value}"
        ))?;
    Ok((language.into(), prefix.into()))
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct DictionaryManifest {
    version: String,
    licence: String,
    /// A newline-separated word list, relative to the manifest.
    #[serde(default)]
    word_list: Option<String>,
    max_edit_distance: Option<usize>,
}

/// Loads `<prefix>.aff`, `.dic` and `.pgdict.json`; the identity hash covers the bytes of all of them and of a word list, since the manifest sets `maxEditDistance`.
pub(crate) fn load_dictionary(language: &str, prefix: &str) -> Result<DictionaryPack, String> {
    let read = |path: &str| std::fs::read(path).map_err(|e| format!("read {path}: {e}"));
    let text = |bytes: Vec<u8>, path: &str| {
        String::from_utf8(bytes).map_err(|_| format!("{path} is not UTF-8"))
    };
    let (aff_path, dic_path) = (format!("{prefix}.aff"), format!("{prefix}.dic"));
    let manifest_path = format!("{prefix}.pgdict.json");
    let manifest_bytes = read(&manifest_path)?;
    let manifest: DictionaryManifest =
        serde_json::from_slice(&manifest_bytes).map_err(|e| format!("{manifest_path}: {e}"))?;
    let (aff, dic) = (read(&aff_path)?, read(&dic_path)?);
    let mut hashed = [aff.as_slice(), dic.as_slice(), manifest_bytes.as_slice()].concat();
    let mut words = Vec::new();
    if let Some(name) = &manifest.word_list {
        let list_path = std::path::Path::new(&manifest_path)
            .with_file_name(name)
            .display()
            .to_string();
        let list = read(&list_path)?;
        hashed.extend_from_slice(&list);
        words = text(list, &list_path)?
            .lines()
            .map(str::trim)
            .filter(|w| !w.is_empty())
            .map(str::to_owned)
            .collect();
    }
    let identity = DictionaryIdentity {
        language: language.into(),
        source_id: prefix.into(),
        source_sha256: crate::stats_manifest::sha256_hex(&hashed),
        version: manifest.version,
        licence: manifest.licence,
    };
    let pack = DictionaryPack::new(identity, &text(aff, &aff_path)?, &text(dic, &dic_path)?)?
        .with_word_list(words);
    Ok(match manifest.max_edit_distance {
        Some(bound) => pack.with_max_edit_distance(bound),
        None => pack,
    })
}
