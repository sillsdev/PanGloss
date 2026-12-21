//! `analyze-text`: prints `pg_analyzer::analyze_text` as JSON; format in `docs/text-analysis-format.md`.

use pg_analyzer::{
    AnalyzeOptions, DictionaryPack, LanguagePack, ProfileInput, TextInput, TextRequest,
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

/// Loads `<prefix>.aff`, `.dic` and `.pgdict.json` (and the word list the manifest names, beside it); the pack is built by `pg_service::load_dictionary_pack`, the one reader of a dictionary's documents that `serve` and the browser share.
pub(crate) fn load_dictionary(language: &str, prefix: &str) -> Result<DictionaryPack, String> {
    let read = |path: &str| {
        std::fs::read(path)
            .map_err(|e| format!("read {path}: {e}"))
            .and_then(|bytes| String::from_utf8(bytes).map_err(|_| format!("{path} is not UTF-8")))
    };
    let (aff_path, dic_path) = (format!("{prefix}.aff"), format!("{prefix}.dic"));
    let manifest_path = format!("{prefix}.pgdict.json");
    let manifest = read(&manifest_path)?;
    // A manifest that is not JSON is named by its path here, before any other file is read; its fields are checked by `load_dictionary_pack`.
    let list_name = serde_json::from_str::<serde_json::Value>(&manifest)
        .map_err(|e| format!("{manifest_path}: {e}"))?
        .get("word_list")
        .and_then(|name| name.as_str().map(str::to_owned));
    let (aff, dic) = (read(&aff_path)?, read(&dic_path)?);
    let list = match list_name {
        Some(name) => {
            let list_path = std::path::Path::new(&manifest_path)
                .with_file_name(name)
                .display()
                .to_string();
            Some(read(&list_path)?)
        }
        None => None,
    };
    pg_service::load_dictionary_pack(language, prefix, &aff, &dic, &manifest, list.as_deref())
}

#[cfg(test)]
mod dictionary_manifest_tests {
    use super::load_dictionary;

    #[test]
    fn a_manifest_that_is_not_json_is_named_by_its_path_before_any_other_file_is_read() {
        let dir = tempfile::tempdir().unwrap();
        let prefix = dir.path().join("xx").display().to_string();
        std::fs::write(format!("{prefix}.pgdict.json"), "{ not json").unwrap();
        // No `.aff` or `.dic` exists: the manifest's own syntax is what is reported.
        let message = load_dictionary("xx", &prefix)
            .err()
            .expect("a bad manifest is refused");
        assert!(
            message.starts_with(&format!("{prefix}.pgdict.json: ")),
            "{message}"
        );
    }
}
