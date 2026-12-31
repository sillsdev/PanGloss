//! Per-grammar identity hashes, language binding, segmentation, and `ready.grammars` entries.

use std::sync::Arc;

use pg_analyzer::{DictionaryPack, SegmentationProfile};
use pg_grammar::model::Grammar;
use pg_parse::EngineConfig;
use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::envelope::{ErrorBody, ErrorCode, Limits};
use crate::grammar_runtime::GrammarRuntime;
use crate::rich_trace::TraceMetadata;
use crate::session::{
    Engine, GrammarIdParts, GrammarSource, LoadReport, LoadTiming, Ready, WritingSystems,
};

/// One grammar supplied to [`crate::Session::open_multi`].
pub struct GrammarInput {
    pub grammar: Arc<Grammar>,
    pub source: GrammarSource,
    pub config: EngineConfig,
    pub report: LoadReport,
    /// Explicit language tag (`--grammar <lang>=<path>`), overriding the grammar's vernacular writing systems.
    pub language_override: Option<String>,
}

/// One grammar resident in a multi-grammar session (`ready.grammars[]`).
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct GrammarEntry {
    /// `pg1:<semantic>:<writingSystems>:<engineBuild>`.
    pub grammar_id: String,
    pub grammar_id_parts: GrammarIdParts,
    /// The canonical `Language.Name` that `lexicon` validates `grammarName` against; omitted when the grammar has no name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language_name: Option<String>,
    /// Ordered language tags bound to this grammar (explicit `--grammar` tag or project vernacular writing systems).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub languages: Vec<String>,
    /// True on the primary grammar (`grammars[0]`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<bool>,
    /// Per-grammar `configHash`.
    pub config_hash: String,
    /// Per-grammar `inputsStamp` covering this grammar, its lexicon, and its spelling marks / word lists.
    pub inputs_stamp: String,
    /// This grammar's writing systems, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub writing_systems: Option<WritingSystems>,
    pub has_script_inventory: bool,
    pub diagnostics: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timing: Option<LoadTiming>,
    /// Training-text morpheme counts status for this grammar; omitted when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub training_counts: Option<crate::morpheme_stats::TrainingCountsReport>,
}

/// The writing systems a `segment` request may name, each with the profile that decides its word-forming characters.
pub(crate) struct Segmentation {
    /// Vernacular tags then analysis tags, the default first. Empty for a grammar with no writing systems.
    pub(crate) systems: Vec<(String, SegmentationProfile)>,
    /// What a grammar with no writing systems answers with: the Unicode word categories alone.
    pub(crate) baseline: SegmentationProfile,
    /// The default vernacular writing system (or explicit override). `None` for an unlabelled grammar with no writing systems.
    pub(crate) vernacular: Option<String>,
}

impl Segmentation {
    pub(crate) fn new(metadata: &TraceMetadata, language_override: Option<&str>) -> Self {
        let baseline = SegmentationProfile::from_word_forming("unicode-14", []);
        let mut systems: Vec<(String, SegmentationProfile)> = Vec::new();
        let exemplar_profile = |tag: &str| {
            if !metadata.exemplar_characters.is_empty() {
                SegmentationProfile::from_word_forming(
                    &format!("writing-system:{tag}"),
                    metadata.exemplar_characters.iter().flat_map(|e| e.chars()),
                )
            } else {
                baseline.clone()
            }
        };
        if let Some(tag) = language_override {
            systems.push((tag.to_string(), exemplar_profile(tag)));
        }
        let vern = if language_override.is_some() {
            &[][..]
        } else {
            metadata.vernacular_writing_systems.as_slice()
        };
        let tags = vern.iter().chain(&metadata.analysis_writing_systems);
        for (i, tag) in tags.enumerate() {
            if systems
                .iter()
                .any(|(known, _)| known.eq_ignore_ascii_case(tag))
            {
                continue;
            }
            // Only the default vernacular writing system's LDML exemplars are in the snapshot.
            let profile = if i == 0
                && language_override.is_none()
                && !metadata.vernacular_writing_systems.is_empty()
                && !metadata.exemplar_characters.is_empty()
            {
                exemplar_profile(tag)
            } else {
                baseline.clone()
            };
            systems.push((tag.clone(), profile));
        }
        let vernacular = language_override
            .map(str::to_string)
            .or_else(|| metadata.vernacular_writing_systems.first().cloned());
        Self {
            systems,
            baseline,
            vernacular,
        }
    }
}

/// One grammar that failed to load during startup (`ready.failedGrammars[]`).
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct FailedGrammarEntry {
    /// The grammar path passed on the command line (`--project` or `--grammar`).
    pub path: String,
    /// The `grammarId` when the grammar decoded far enough to compute one before failing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grammar_id: Option<String>,
    /// Ordered language tags requested or discovered for this grammar.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub languages: Vec<String>,
    /// Error code for the failure (`grammar_load_failed`).
    pub code: String,
    /// Human-readable reason the grammar failed to load.
    pub message: String,
}

impl Engine {
    /// The current compiled engine version and build string.
    pub fn current() -> Self {
        Self {
            version: env!("CARGO_PKG_VERSION").to_string(),
            build: crate::ENGINE_BUILD.to_string(),
        }
    }
}

#[derive(Debug, Clone, Default)]
pub(crate) struct ReadyStampInputs {
    pub(crate) static_hash: String,
    pub(crate) lists: crate::HeldWordLists,
    pub(crate) lexicon_hashes: Vec<String>,
    pub(crate) slot_stamps: Vec<(String, Vec<String>, String)>,
    pub(crate) text_policy_sha256s: Vec<Option<String>>,
}

impl Ready {
    /// This record for a service that holds `marks`: it lists them, adds the `spellingMarks` capability and updates `inputsStamp` (and per-grammar stamps when multi-grammar).
    pub fn with_spelling_marks(mut self, marks: &crate::SpellingMarks) -> Self {
        if !marks.is_empty() {
            self.capabilities.push("spellingMarks".to_string());
            self.spelling_marks = marks.entries();
            let refs: Vec<&str> = self
                .stamp_inputs
                .lexicon_hashes
                .iter()
                .map(String::as_str)
                .collect();
            let policy_refs: Vec<Option<&str>> = self
                .stamp_inputs
                .text_policy_sha256s
                .iter()
                .map(Option::as_deref)
                .collect();
            self.inputs_stamp = compute_multi_inputs_stamp(
                &self.stamp_inputs.static_hash,
                marks,
                &self.stamp_inputs.lists,
                &refs,
                &policy_refs,
            );
            for (i, (entry, (static_hash, bound_languages, lexicon_hash))) in self
                .grammars
                .iter_mut()
                .zip(&self.stamp_inputs.slot_stamps)
                .enumerate()
            {
                entry.inputs_stamp = compute_slot_inputs_stamp(
                    static_hash,
                    bound_languages,
                    marks,
                    &self.stamp_inputs.lists,
                    lexicon_hash,
                    policy_refs.get(i).copied().flatten(),
                );
            }
        }
        self
    }

    /// Records grammars that failed to load during startup; empty leaves `failedGrammars` omitted.
    pub fn with_failed_grammars(mut self, failed_grammars: Vec<FailedGrammarEntry>) -> Self {
        self.failed_grammars = failed_grammars;
        self
    }
}

/// Validates that one compiled grammar can build its parser without panicking.
pub fn check_grammar_loadable(grammar: &Grammar, grammar_id: &str) -> Result<(), String> {
    grammar
        .final_template_prune_facts()
        .map(|_| ())
        .map_err(|e| format!("grammar {grammar_id} cannot build its parser: {e}"))
}

/// Ordered, case-insensitive-deduped bound tags; an explicit override replaces vernacular writing systems.
pub fn compute_bound_languages(
    metadata: &TraceMetadata,
    language_override: Option<&str>,
) -> Vec<String> {
    if let Some(lang) = language_override {
        return vec![lang.to_string()];
    }
    let mut out: Vec<String> = Vec::new();
    for tag in &metadata.vernacular_writing_systems {
        if !out
            .iter()
            .any(|existing| existing.eq_ignore_ascii_case(tag))
        {
            out.push(tag.clone());
        }
    }
    out
}

/// Validates ADR 0020 uniqueness; refuses unlabelled grammars when `grammars.len() > 1`.
pub(crate) fn validate_grammar_bindings(grammars: &[GrammarRuntime]) -> Result<(), ErrorBody> {
    if grammars.is_empty() {
        return Err(ErrorBody::new(
            ErrorCode::BadRequest,
            "at least one grammar is required",
        ));
    }
    if grammars.len() > 1 {
        let mut seen: Vec<(&str, usize)> = Vec::new();
        for (idx, slot) in grammars.iter().enumerate() {
            if slot.bound_languages.is_empty() {
                return Err(ErrorBody::new(
                    ErrorCode::BadRequest,
                    format!(
                        "grammar {} ({}) has no writing systems; in a multi-grammar session give it an explicit tag with --grammar <language>=<path>",
                        idx, slot.grammar_id
                    ),
                )
                .with_field("reason", "language_required")
                .with_field("grammarId", slot.grammar_id.as_str()));
            }
            for lang in &slot.bound_languages {
                if seen.iter().any(|(prev, _)| prev.eq_ignore_ascii_case(lang)) {
                    return Err(ErrorBody::new(
                        ErrorCode::BadRequest,
                        format!(
                            "language {lang:?} already has a spelling source (another grammar); a language has one source, a grammar or a dictionary, never both"
                        ),
                    )
                    .with_field("language", lang.as_str()));
                }
                seen.push((lang.as_str(), idx));
            }
        }
    }
    Ok(())
}

/// The session options that change an answer, hashed into `configHash` (single-grammar shape).
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ConfigIdentity<'a> {
    pub(crate) limits: &'a Limits,
    pub(crate) guess_roots: bool,
    pub(crate) remove_redundant_deletion_unapplications: bool,
    /// Present only when a configuration sets what no host request can: an experiment switch, a capture cap or the final-template override.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) engine_overrides: Option<String>,
    /// The packs the session holds (language and content hash); absent with none, so a session without packs keeps its hash.
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    pub(crate) dictionaries: Vec<(String, &'a str)>,
}

/// Multi-grammar `configHash` identity (used only when `grammars.len() > 1`).
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct MultiConfigIdentity<'a> {
    limits: &'a Limits,
    grammars: Vec<(&'a str, &'a str, Vec<String>)>,
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    dictionaries: Vec<(String, &'a str)>,
}

/// The packs as (lowercased language, content hash) sorted, so the hash does not depend on `--dictionary` order.
pub(crate) fn packs_by_language(packs: &[DictionaryPack]) -> Vec<(String, &str)> {
    let mut named: Vec<(String, &str)> = packs
        .iter()
        .map(|p| {
            (
                p.identity().language.to_ascii_lowercase(),
                p.identity().source_sha256.as_str(),
            )
        })
        .collect();
    named.sort();
    named
}

pub(crate) fn hash_config(identity: &ConfigIdentity<'_>) -> String {
    let config_bytes = serde_json::to_vec(identity).expect("config identity serializes");
    Sha256::digest(config_bytes)
        .iter()
        .take(8)
        .map(|b| format!("{b:02x}"))
        .collect()
}

pub(crate) fn hash_session_config(
    ceilings: &Limits,
    grammars: &[GrammarRuntime],
    dictionaries: &[DictionaryPack],
) -> String {
    if grammars.len() == 1 {
        let g = &grammars[0];
        return hash_config(&ConfigIdentity {
            limits: ceilings,
            guess_roots: g.config.guess.unwrap_or(g.grammar.guess_roots),
            remove_redundant_deletion_unapplications: g.config.redundant_deletions.unwrap_or(true),
            engine_overrides: g.config.identity_overrides(),
            dictionaries: packs_by_language(dictionaries),
        });
    }
    let mut entries: Vec<(&str, &str, Vec<String>)> = grammars
        .iter()
        .map(|g| {
            let mut langs: Vec<String> = g
                .bound_languages
                .iter()
                .map(|l| l.to_ascii_lowercase())
                .collect();
            langs.sort();
            (g.grammar_id.as_str(), g.config_hash.as_str(), langs)
        })
        .collect();
    entries.sort();
    let identity = MultiConfigIdentity {
        limits: ceilings,
        grammars: entries,
        dictionaries: packs_by_language(dictionaries),
    };
    let config_bytes = serde_json::to_vec(&identity).expect("multi config identity serializes");
    Sha256::digest(config_bytes)
        .iter()
        .take(8)
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Static session inputs that affect `check` answers, hashed once per session open/dictionary attach.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct StaticCheckInputs<'a> {
    grammar_id: &'a str,
    config_hash: &'a str,
    check_language: Option<&'a str>,
    exemplar_characters: Vec<&'a str>,
    dictionaries: Vec<(&'a str, &'a str)>,
}

pub(crate) fn compute_static_inputs_hash(
    grammar_id: &str,
    config_hash: &str,
    segmentation: &Segmentation,
    metadata: &TraceMetadata,
    dictionaries: &[DictionaryPack],
) -> String {
    let mut exemplar_characters: Vec<&str> = metadata
        .exemplar_characters
        .iter()
        .map(String::as_str)
        .collect();
    exemplar_characters.sort_unstable();
    exemplar_characters.dedup();
    let mut dicts: Vec<(&str, &str)> = dictionaries
        .iter()
        .map(|pack| {
            let id = pack.identity();
            (id.language.as_str(), id.source_sha256.as_str())
        })
        .collect();
    dicts.sort_by(|a, b| {
        a.0.to_ascii_lowercase()
            .cmp(&b.0.to_ascii_lowercase())
            .then_with(|| a.cmp(b))
    });
    let inputs = StaticCheckInputs {
        grammar_id,
        config_hash,
        check_language: segmentation.vernacular.as_deref(),
        exemplar_characters,
        dictionaries: dicts,
    };
    sha256_hex(&serde_json::to_vec(&inputs).expect("static check inputs serialize"))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct MultiStaticCheckInputs<'a> {
    config_hash: &'a str,
    grammars: Vec<&'a str>,
    dictionaries: Vec<(&'a str, &'a str)>,
}

pub(crate) fn compute_session_static_inputs_hash(
    config_hash: &str,
    grammars: &[GrammarRuntime],
    dictionaries: &[DictionaryPack],
) -> String {
    if grammars.len() == 1 {
        let g = &grammars[0];
        return compute_static_inputs_hash(
            &g.grammar_id,
            config_hash,
            &g.segmentation,
            &g.report.metadata,
            dictionaries,
        );
    }
    let mut dicts: Vec<(&str, &str)> = dictionaries
        .iter()
        .map(|pack| {
            let id = pack.identity();
            (id.language.as_str(), id.source_sha256.as_str())
        })
        .collect();
    dicts.sort_by(|a, b| {
        a.0.to_ascii_lowercase()
            .cmp(&b.0.to_ascii_lowercase())
            .then_with(|| a.cmp(b))
    });
    let inputs = MultiStaticCheckInputs {
        config_hash,
        grammars: grammars
            .iter()
            .map(|g| g.static_inputs_hash.as_str())
            .collect(),
        dictionaries: dicts,
    };
    sha256_hex(&serde_json::to_vec(&inputs).expect("multi static check inputs serialize"))
}

/// All session inputs that a `check` answer depends on, combined into the opaque `inputsStamp`.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CheckInputsIdentity<'a> {
    static_hash: &'a str,
    spelling_marks: Vec<(String, String)>,
    word_lists: Vec<(&'a str, &'a str)>,
    lexicon_hash: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    text_policy_sha256: Option<&'a str>,
}

pub(crate) fn compute_inputs_stamp(
    static_hash: &str,
    marks: &crate::SpellingMarks,
    lists: &crate::HeldWordLists,
    lexicon_hash: &str,
    text_policy_sha256: Option<&str>,
) -> String {
    let mut spelling_marks: Vec<(String, String)> = marks
        .entries()
        .into_iter()
        .map(|entry| (entry.language, entry.source_sha256))
        .collect();
    spelling_marks.sort_by(|a, b| {
        a.0.to_ascii_lowercase()
            .cmp(&b.0.to_ascii_lowercase())
            .then_with(|| a.cmp(b))
    });
    let identity = CheckInputsIdentity {
        static_hash,
        spelling_marks,
        word_lists: lists.entries(),
        lexicon_hash,
        text_policy_sha256,
    };
    sha256_hex(&serde_json::to_vec(&identity).expect("check inputs identity serializes"))
}

pub(crate) fn compute_slot_inputs_stamp(
    slot_static_hash: &str,
    bound_languages: &[String],
    marks: &crate::SpellingMarks,
    lists: &crate::HeldWordLists,
    lexicon_hash: &str,
    text_policy_sha256: Option<&str>,
) -> String {
    let belongs = |lang: &str| {
        bound_languages.is_empty()
            || bound_languages
                .iter()
                .any(|bound| bound.eq_ignore_ascii_case(lang))
    };
    let mut spelling_marks: Vec<(String, String)> = marks
        .entries()
        .into_iter()
        .filter(|entry| belongs(&entry.language))
        .map(|entry| (entry.language, entry.source_sha256))
        .collect();
    spelling_marks.sort_by(|a, b| {
        a.0.to_ascii_lowercase()
            .cmp(&b.0.to_ascii_lowercase())
            .then_with(|| a.cmp(b))
    });
    let word_lists: Vec<(&str, &str)> = lists
        .entries()
        .into_iter()
        .filter(|(lang, _)| belongs(lang))
        .collect();
    let identity = CheckInputsIdentity {
        static_hash: slot_static_hash,
        spelling_marks,
        word_lists,
        lexicon_hash,
        text_policy_sha256,
    };
    sha256_hex(&serde_json::to_vec(&identity).expect("slot check inputs identity serializes"))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct MultiCheckInputsIdentity<'a> {
    static_hash: &'a str,
    spelling_marks: Vec<(String, String)>,
    word_lists: Vec<(&'a str, &'a str)>,
    lexicon_hashes: Vec<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    text_policy_sha256: Option<&'a str>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    text_policy_sha256s: Vec<Option<&'a str>>,
}

pub(crate) fn compute_multi_inputs_stamp(
    static_hash: &str,
    marks: &crate::SpellingMarks,
    lists: &crate::HeldWordLists,
    lexicon_hashes: &[&str],
    text_policy_sha256s: &[Option<&str>],
) -> String {
    if lexicon_hashes.len() == 1 {
        let single_policy = text_policy_sha256s.first().copied().flatten();
        return compute_inputs_stamp(static_hash, marks, lists, lexicon_hashes[0], single_policy);
    }
    let mut spelling_marks: Vec<(String, String)> = marks
        .entries()
        .into_iter()
        .map(|entry| (entry.language, entry.source_sha256))
        .collect();
    spelling_marks.sort_by(|a, b| {
        a.0.to_ascii_lowercase()
            .cmp(&b.0.to_ascii_lowercase())
            .then_with(|| a.cmp(b))
    });
    let any_policy = text_policy_sha256s.iter().any(Option::is_some);
    let identity = MultiCheckInputsIdentity {
        static_hash,
        spelling_marks,
        word_lists: lists.entries(),
        lexicon_hashes: lexicon_hashes.to_vec(),
        text_policy_sha256: None,
        text_policy_sha256s: if any_policy {
            text_policy_sha256s.to_vec()
        } else {
            Vec::new()
        },
    };
    sha256_hex(&serde_json::to_vec(&identity).expect("multi check inputs identity serializes"))
}

/// Validates that a policy document's optional `language` matches the target grammar slot's language(s).
pub(crate) fn validate_slot_text_policy_language(
    session: &crate::Session,
    slot_idx: usize,
    delta: &crate::text_policy::TextPolicyDelta,
) -> Result<(), ErrorBody> {
    let Some(lang) = delta.language.as_deref() else {
        return Ok(());
    };
    if session.is_multi_grammar() {
        let slot = &session.grammars[slot_idx];
        if !slot.matches_language(lang) {
            return Err(ErrorBody::new(
                ErrorCode::BadRequest,
                format!(
                    "text policy language {lang:?} does not match grammar {} ({})",
                    slot.grammar_id,
                    slot.bound_languages.join(", ")
                ),
            )
            .with_field("language", lang)
            .with_field("reason", "language"));
        }
        return Ok(());
    }
    if session.spelling_source(lang).is_none() {
        return Err(ErrorBody::new(
            ErrorCode::BadRequest,
            format!(
                "text policy language {lang:?} does not match session ({})",
                session.spelling_sources_description()
            ),
        )
        .with_field("language", lang)
        .with_field("reason", "language"));
    }
    Ok(())
}

/// Resolves the target grammar slot for a startup workspace policy document.
pub(crate) fn resolve_workspace_policy_slots(
    session: &crate::Session,
    delta: &crate::text_policy::TextPolicyDelta,
) -> Result<Vec<usize>, ErrorBody> {
    if !session.is_multi_grammar() {
        validate_slot_text_policy_language(session, 0, delta)?;
        return Ok(vec![0]);
    }
    let Some(lang) = delta.language.as_deref() else {
        return Ok((0..session.grammar_count()).collect());
    };
    if let Some(idx) = session
        .grammars
        .iter()
        .position(|g| g.matches_language(lang))
    {
        return Ok(vec![idx]);
    }
    Err(ErrorBody::new(
        ErrorCode::BadRequest,
        format!(
            "text policy language {lang:?} does not match session ({})",
            session.spelling_sources_description()
        ),
    )
    .with_field("language", lang)
    .with_field("reason", "language"))
}

pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}
