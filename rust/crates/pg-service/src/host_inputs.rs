//! What a host assembles before it opens a session, owned once so `pangloss serve` and the browser read the same
//! documents the same way: HermitCrab XML as a [`GrammarInput`], a Hunspell dictionary from its bytes, and the
//! refusal of `.pgpack` files whose embedded text policies disagree.

use pg_analyzer::{DictionaryIdentity, DictionaryPack};
use pg_parse::EngineConfig;
use serde::Deserialize;

use crate::envelope::{ErrorBody, ErrorCode};
use crate::pack_payload::LoadedPackBundle;
use crate::session::{GrammarSource, LoadReport};
use crate::session_slot::{sha256_hex, GrammarInput};

impl GrammarInput {
    /// A grammar slot on HermitCrab XML (the document's text), as [`Session::open_hc_xml`](crate::Session::open_hc_xml)
    /// reads it; `language_override` is the explicit language tag of a multi-grammar session.
    pub fn from_hc_xml(
        xml: &str,
        config: EngineConfig,
        language_override: Option<String>,
    ) -> Result<Self, pg_load::LoadRefusal> {
        let loaded = pg_load::load(
            pg_load::Source::HcXml(xml),
            &pg_load::LoadOptions::default(),
        )?;
        let diagnostics: Vec<_> = loaded
            .diagnostics
            .iter()
            .map(pg_grammar::grammar_health::diagnostic::GrammarHealthDiagnostic::from_import_warning)
            .collect();
        Ok(GrammarInput {
            grammar: loaded.grammar,
            source: GrammarSource {
                semantic_hash: sha256_hex(xml.as_bytes()),
                writing_system_digest: None,
            },
            config,
            report: LoadReport {
                load_ms: (loaded.import_elapsed + loaded.compile_elapsed).as_millis() as u64,
                diagnostics: serde_json::to_value(&diagnostics).expect("diagnostics serialize"),
                ..LoadReport::default()
            },
            language_override,
        })
    }
}

/// The `<prefix>.pgdict.json` manifest of a dictionary pack.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DictionaryManifest {
    version: String,
    licence: String,
    /// The name of a newline-separated word list that travels with the manifest.
    #[serde(default)]
    word_list: Option<String>,
    max_edit_distance: Option<usize>,
}

/// A Hunspell dictionary pack from its four documents: `aff`, `dic`, the `.pgdict.json` manifest and, when the
/// manifest names one, the word list's text. The identity hash covers the bytes of all of them, since the manifest
/// sets `maxEditDistance`; `source_id` names the pack in `ready.dictionaries[].sourceId` (a file prefix on the CLI).
///
/// A word list given when the manifest names none, or missing when it does, is an error: neither could act.
pub fn load_dictionary_pack(
    language: &str,
    source_id: &str,
    aff: &str,
    dic: &str,
    manifest_json: &str,
    word_list: Option<&str>,
) -> Result<DictionaryPack, String> {
    let manifest: DictionaryManifest =
        serde_json::from_str(manifest_json).map_err(|e| format!("pgdict manifest: {e}"))?;
    let mut hashed = [aff.as_bytes(), dic.as_bytes(), manifest_json.as_bytes()].concat();
    let mut words = Vec::new();
    match (&manifest.word_list, word_list) {
        (Some(_), Some(list)) => {
            hashed.extend_from_slice(list.as_bytes());
            words = list
                .lines()
                .map(str::trim)
                .filter(|w| !w.is_empty())
                .map(str::to_owned)
                .collect();
        }
        (Some(name), None) => {
            return Err(format!(
                "the pgdict manifest names word list {name:?} but none was supplied"
            ));
        }
        (None, Some(_)) => {
            return Err(
                "a word list was supplied but the pgdict manifest names none (word_list)".into(),
            );
        }
        (None, None) => {}
    }
    let identity = DictionaryIdentity {
        language: language.into(),
        source_id: source_id.into(),
        source_sha256: sha256_hex(&hashed),
        version: manifest.version,
        licence: manifest.licence,
    };
    let pack = DictionaryPack::new(identity, aff, dic)?.with_word_list(words);
    Ok(match manifest.max_edit_distance {
        Some(bound) => pack.with_max_edit_distance(bound),
        None => pack,
    })
}

/// Errors when the embedded `text_policy` documents differ: the session holds one policy, so a host with no explicit policy cannot choose between them.
pub fn refuse_conflicting_text_policies<'a>(
    bundles: impl IntoIterator<Item = &'a LoadedPackBundle>,
) -> Result<(), ErrorBody> {
    let mut seen: Option<&str> = None;
    for bundle in bundles {
        let Some(policy) = bundle.text_policy.as_deref() else {
            continue;
        };
        match seen {
            None => seen = Some(policy),
            Some(previous) if previous == policy => {}
            Some(_) => {
                return Err(ErrorBody::new(
                    ErrorCode::BadRequest,
                    "multiple .pgpack grammars carry conflicting embedded text_policy documents; pass a single --text-policy override or align the packs",
                ));
            }
        }
    }
    Ok(())
}
