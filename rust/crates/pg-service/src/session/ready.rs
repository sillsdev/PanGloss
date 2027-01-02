//! The `ready` announcement record, writing-system metadata, and spelling-source labels.

use serde::Serialize;
use serde_json::Value;

use super::{Engine, GrammarIdParts, LoadTiming, Session};
use crate::envelope::{Limits, Op, SCHEMA, SCHEMA_VERSION};
use crate::rich_trace::TraceMetadata;
use crate::session_slot::{
    compute_multi_inputs_stamp, FailedGrammarEntry, GrammarEntry, ReadyStampInputs,
};

impl Session {
    /// The `ready` record: the first line a server writes.
    pub fn ready(&self) -> Ready {
        let lists = self.word_lists();
        let lexicon_hashes: Vec<String> = (0..self.grammars.len())
            .map(|i| self.overlay.lexicon_content_hash_of(i))
            .collect();
        let hash_refs: Vec<&str> = lexicon_hashes.iter().map(String::as_str).collect();
        let empty_marks = crate::SpellingMarks::default();
        let policy_stamps = self.overlay.text_policy_stamps();
        let policy_refs: Vec<Option<&str>> = policy_stamps.iter().map(Option::as_deref).collect();
        let inputs_stamp = compute_multi_inputs_stamp(
            &self.static_inputs_hash,
            &empty_marks,
            &lists,
            &hash_refs,
            &policy_refs,
        );
        let grammars = if self.grammars.len() > 1 {
            self.grammars
                .iter()
                .enumerate()
                .map(|(i, slot)| {
                    let mut entry = slot.entry(
                        i == 0,
                        &empty_marks,
                        &lists,
                        &lexicon_hashes[i],
                        !self.script_inventory_of(i).is_empty(),
                        policy_refs[i],
                    );
                    entry.training_counts = self.training_report_of(i);
                    entry
                })
                .collect()
        } else {
            Vec::new()
        };
        let slot_stamps = if self.grammars.len() > 1 {
            self.grammars
                .iter()
                .zip(&lexicon_hashes)
                .map(|(slot, hash)| {
                    (
                        slot.static_inputs_hash.clone(),
                        slot.bound_languages.clone(),
                        hash.clone(),
                    )
                })
                .collect()
        } else {
            Vec::new()
        };
        let stamp_inputs = ReadyStampInputs {
            static_hash: self.static_inputs_hash.clone(),
            lists,
            lexicon_hashes,
            slot_stamps,
            text_policy_sha256s: policy_stamps,
        };
        let primary = &self.grammars[0];
        let capabilities: Vec<String> = Op::NAMES
            .iter()
            .copied()
            .filter(|name| self.screen_enabled || *name != "screen")
            .chain((!self.dictionaries.is_empty()).then_some("dictionaries"))
            .chain((self.grammars.len() > 1).then_some("multiGrammar"))
            .chain([pg_parse::COMPOUND_SPLIT_CAPABILITY])
            .map(str::to_string)
            .collect();
        Ready {
            type_: ReadyType::Ready,
            schema: SCHEMA.to_string(),
            schema_version: SCHEMA_VERSION,
            load_ms: self.grammars.iter().map(|g| g.report.load_ms).sum(),
            diagnostics: primary.diagnostics(),
            engine: self.engine.clone(),
            grammar_id: primary.grammar_id.clone(),
            grammar_id_parts: primary.grammar_id_parts.clone(),
            language_name: pg_lexicon::lexicon_grammar_name(&primary.grammar),
            config_hash: self.config_hash.clone(),
            inputs_stamp,
            capabilities,
            limits: self.ceilings,
            suggest_staging: SuggestStaging::recommended(),
            writing_systems: WritingSystems::from_metadata(&primary.report.metadata),
            has_script_inventory: !self.script_inventory_of(0).is_empty(),
            dictionaries: self
                .dictionaries
                .iter()
                .map(|pack| {
                    let identity = pack.identity();
                    DictionaryEntry {
                        language: identity.language.clone(),
                        source_id: identity.source_id.clone(),
                        source_sha256: identity.source_sha256.clone(),
                        version: identity.version.clone(),
                        licence: identity.licence.clone(),
                    }
                })
                .collect(),
            grammars,
            failed_grammars: Vec::new(),
            spelling_marks: Vec::new(),
            timing: primary.report.timing,
            training_counts: self.training_report_of(0),
            stamp_inputs,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum ReadyType {
    Ready,
}

/// The first line of a session. Hosts gate on `capabilities`, and check `schema` and `schemaVersion` before anything else.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct Ready {
    #[serde(rename = "type")]
    pub type_: ReadyType,
    pub schema: String,
    pub schema_version: u32,
    pub load_ms: u64,
    /// The load's diagnostics, `pangloss.diagnostics`.
    pub diagnostics: Value,
    pub engine: Engine,
    /// The loaded primary grammar's identity, `pg1:<semantic>:<writing systems>:<engine build>`.
    pub grammar_id: String,
    /// The three parts of `grammarId`, so a host can tell which one changed.
    pub grammar_id_parts: GrammarIdParts,
    /// The canonical `Language.Name` that `lexicon` validates `grammarName` against; omitted when the grammar has no name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language_name: Option<String>,
    /// A hash of the effective session options that change an answer. The same value is echoed on every result.
    pub config_hash: String,
    /// Opaque content stamp of every session input that `check` answers depend on.
    pub inputs_stamp: String,
    #[serde(skip)]
    #[cfg_attr(feature = "schema", schemars(skip))]
    pub(crate) stamp_inputs: ReadyStampInputs,
    /// The ops this server answers. One entry per `op` the contract defines and this adapter serves.
    pub capabilities: Vec<String>,
    /// The per-word ceilings every request runs under.
    pub limits: Limits,
    /// The `suggest` staging PanGloss recommends an app asks for, as `firstAnswerMs` and `timeoutMs`.
    pub suggest_staging: SuggestStaging,
    /// The primary project's current vernacular and analysis writing systems, for display. Not part of `grammarId`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub writing_systems: Option<WritingSystems>,
    /// Whether the primary grammar's script inventory holds at least one letter.
    #[serde(rename = "hasScriptInventory")]
    pub has_script_inventory: bool,
    /// The Hunspell packs this session holds, one per language, in load order; absent when it holds none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dictionaries: Vec<DictionaryEntry>,
    /// All grammars held by this session in load order (`grammars[0]` is primary). Omitted when the session holds only one grammar.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub grammars: Vec<GrammarEntry>,
    /// Grammars that failed to load during startup; omitted when every grammar loaded.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub failed_grammars: Vec<FailedGrammarEntry>,
    /// The spelling-marks documents the service holds, one per language, in the order given; absent when it holds none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub spelling_marks: Vec<crate::SpellingMarksEntry>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timing: Option<LoadTiming>,
    /// Training-text morpheme counts status for the primary grammar; omitted when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub training_counts: Option<crate::morpheme_stats::TrainingCountsReport>,
}

/// The staging of a `suggest` request that PanGloss recommends: the first answer at `firstAnswerMs`, the final one by `timeoutMs`.
#[derive(Debug, Clone, Copy, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct SuggestStaging {
    pub first_answer_ms: u64,
    pub timeout_ms: u64,
}

impl SuggestStaging {
    fn recommended() -> Self {
        use crate::ops::suggest::stage::{RECOMMENDED_FIRST_ANSWER_MS, RECOMMENDED_TIMEOUT_MS};
        Self {
            first_answer_ms: RECOMMENDED_FIRST_ANSWER_MS,
            timeout_ms: RECOMMENDED_TIMEOUT_MS,
        }
    }
}

/// One Hunspell pack a session holds, as its manifest names it.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct DictionaryEntry {
    /// The language tag the pack answers for.
    pub language: String,
    /// Where the pack was loaded from (the `--dictionary` prefix).
    pub source_id: String,
    /// SHA-256 hex of the pack's bytes (`.aff`, `.dic` and the word list).
    pub source_sha256: String,
    /// The pack's version, from its manifest.
    pub version: String,
    /// The pack's licence, from its manifest, for a host to show.
    pub licence: String,
}

/// Which kind of resource answered a check: the language's one spelling source.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum Source {
    /// The loaded grammar.
    Grammar,
    /// A Hunspell dictionary pack.
    Dictionary,
    /// A person's FieldWorks `SpellingStatus` on the wordform, which outranks the grammar.
    Fieldworks,
    /// A person's accepted or ignored word (`wordLists`), which outranks the grammar.
    Wordlist,
    /// A text policy's `[non_word_rules]` match.
    Policy,
}

/// The project's writing systems in project order, the first of each list marked `default`.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct WritingSystems {
    pub vernacular: Vec<WritingSystemEntry>,
    pub analysis: Vec<WritingSystemEntry>,
}

/// Script direction of a writing system.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum Direction {
    Ltr,
    Rtl,
}

/// One writing system; `direction`, `defaultFont`, `exemplar`, `auxiliary` and `punctuation` are absent for a tag with no LDML (or absent LDML elements).
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct WritingSystemEntry {
    pub tag: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub direction: Option<Direction>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_font: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exemplar: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auxiliary: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub punctuation: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default: Option<bool>,
}

impl WritingSystems {
    /// `None` when the grammar has no project writing systems (a HermitCrab XML grammar).
    pub(crate) fn from_metadata(metadata: &TraceMetadata) -> Option<Self> {
        if metadata.vernacular_writing_systems.is_empty()
            && metadata.analysis_writing_systems.is_empty()
        {
            return None;
        }
        let list = |tags: &[String]| -> Vec<WritingSystemEntry> {
            tags.iter()
                .enumerate()
                .map(|(index, tag)| {
                    let ldml = metadata.writing_systems.iter().find(|ws| ws.tag == *tag);
                    WritingSystemEntry {
                        tag: tag.clone(),
                        direction: ldml.and_then(|ws| ws.direction).map(|d| match d {
                            pg_snapshot::Direction::Ltr => Direction::Ltr,
                            pg_snapshot::Direction::Rtl => Direction::Rtl,
                        }),
                        default_font: ldml.and_then(|ws| ws.default_font.clone()),
                        exemplar: ldml.and_then(|ws| ws.exemplar.clone()),
                        auxiliary: ldml.and_then(|ws| ws.auxiliary.clone()),
                        punctuation: ldml.and_then(|ws| ws.punctuation.clone()),
                        default: (index == 0).then_some(true),
                    }
                })
                .collect()
        };
        Some(Self {
            vernacular: list(&metadata.vernacular_writing_systems),
            analysis: list(&metadata.analysis_writing_systems),
        })
    }
}

#[cfg(test)]
mod writing_system_tests {
    use super::*;

    #[test]
    fn writing_systems_emit_exemplars_when_present_and_omit_when_absent() {
        let metadata = TraceMetadata {
            vernacular_writing_systems: vec!["fx".into()],
            analysis_writing_systems: vec!["en".into()],
            writing_systems: vec![
                pg_snapshot::WritingSystem {
                    tag: "fx".into(),
                    direction: Some(pg_snapshot::Direction::Ltr),
                    default_font: Some("Charis".into()),
                    exemplar: Some(vec!["a".into(), "b".into(), "ch".into()]),
                    auxiliary: Some(vec!["q".into()]),
                    punctuation: Some(vec![",".into(), ".".into()]),
                },
                pg_snapshot::WritingSystem {
                    tag: "en".into(),
                    direction: Some(pg_snapshot::Direction::Ltr),
                    default_font: None,
                    exemplar: None,
                    auxiliary: None,
                    punctuation: None,
                },
            ],
            ..Default::default()
        };

        let json = serde_json::to_value(WritingSystems::from_metadata(&metadata).unwrap()).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "vernacular": [
                    {
                        "tag": "fx",
                        "direction": "ltr",
                        "defaultFont": "Charis",
                        "exemplar": ["a", "b", "ch"],
                        "auxiliary": ["q"],
                        "punctuation": [",", "."],
                        "default": true
                    }
                ],
                "analysis": [
                    {
                        "tag": "en",
                        "direction": "ltr",
                        "default": true
                    }
                ]
            })
        );
    }
}
