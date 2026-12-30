//! Deterministic translation change report comparing two grammars over a word list.

use std::sync::Arc;

use pg_grammar::model::Grammar;
use pg_parse::EngineConfig;
use pg_translate::{ChangeKind, DiffSummary};
use serde::Serialize;

use crate::session::{GrammarSource, LoadReport, Session};
use crate::translation::{
    BatchTranslateOptions, BatchTranslator, TranslationAnswer, TranslationMode,
};

/// Output schema identifier for `pangloss translate-diff --json`.
pub const SCHEMA: &str = "pangloss.translate-diff";
/// Current schema version for `pangloss.translate-diff`.
pub const SCHEMA_VERSION: u32 = 1;

/// Options controlling how each word is translated during a diff run.
#[derive(Debug, Clone, Copy)]
pub struct DiffOptions<'a> {
    pub gloss_language: Option<&'a str>,
    pub mode: TranslationMode,
    pub name: bool,
    pub include_wfi_glosses: bool,
}

impl Default for DiffOptions<'_> {
    fn default() -> Self {
        Self {
            gloss_language: None,
            mode: TranslationMode::Basic,
            name: false,
            include_wfi_glosses: false,
        }
    }
}

/// One word whose translation answer changed, gained readings, or lost readings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WordTranslationChange {
    pub word: String,
    pub kind: ChangeKind,
    pub before: TranslationAnswer,
    pub after: TranslationAnswer,
}

/// Deterministic comparison of word translations between two grammars or packs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GrammarTranslationDiff {
    pub schema: &'static str,
    pub schema_version: u32,
    pub before_grammar_id: String,
    pub after_grammar_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before_translation_revision: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after_translation_revision: Option<String>,
    pub summary: DiffSummary,
    pub changes: Vec<WordTranslationChange>,
}

/// Classifies the change between two service translation answers.
pub fn classify_answer(before: &TranslationAnswer, after: &TranslationAnswer) -> ChangeKind {
    match (before.readings.is_empty(), after.readings.is_empty()) {
        (true, false) => ChangeKind::Gained,
        (false, true) => ChangeKind::Lost,
        _ if before == after => ChangeKind::Unchanged,
        _ => ChangeKind::Changed,
    }
}

/// Compares word translations across two loaded sessions over `words`.
///
/// Unchanged words are counted in `summary.unchanged` and omitted from `changes`.
/// Changed words are sorted stably by `word` so repeated runs produce identical output.
pub fn diff_sessions(
    before: &Session,
    after: &Session,
    words: &[String],
    options: DiffOptions<'_>,
) -> GrammarTranslationDiff {
    let before_grammar = before.grammar();
    let after_grammar = after.grammar();
    let before_morpher = before.parse_morpher();
    let after_morpher = after.parse_morpher();
    let before_translator = BatchTranslator::of(before_grammar);
    let after_translator = BatchTranslator::of(after_grammar);
    let mode = if options.mode.is_enabled() {
        options.mode
    } else {
        TranslationMode::Basic
    };
    let opts = BatchTranslateOptions {
        gloss_language: options.gloss_language,
        mode,
        name: options.name,
        include_wfi_glosses: options.include_wfi_glosses,
    };

    let mut summary = DiffSummary::default();
    let mut changes = Vec::new();
    for word in words {
        let before_outcome = before_morpher.parse_word(word);
        let after_outcome = after_morpher.parse_word(word);
        let before_answer =
            before_translator.translate(before_grammar, word, &before_outcome, opts);
        let after_answer = after_translator.translate(after_grammar, word, &after_outcome, opts);
        let kind = classify_answer(&before_answer, &after_answer);
        summary.record(kind);
        if kind != ChangeKind::Unchanged {
            changes.push(WordTranslationChange {
                word: word.clone(),
                kind,
                before: before_answer,
                after: after_answer,
            });
        }
    }
    changes.sort_by(|a, b| a.word.cmp(&b.word));

    GrammarTranslationDiff {
        schema: SCHEMA,
        schema_version: SCHEMA_VERSION,
        before_grammar_id: before.grammar_id().to_string(),
        after_grammar_id: after.grammar_id().to_string(),
        before_translation_revision: before_grammar
            .lexicon_catalog
            .as_ref()
            .and_then(|c| c.translation_revision.clone()),
        after_translation_revision: after_grammar
            .lexicon_catalog
            .as_ref()
            .and_then(|c| c.translation_revision.clone()),
        summary,
        changes,
    }
}

/// Compares word translations across two compiled grammars using the given engine configuration.
pub fn diff_grammars(
    before: &Arc<Grammar>,
    after: &Arc<Grammar>,
    words: &[String],
    config: EngineConfig,
    options: DiffOptions<'_>,
) -> GrammarTranslationDiff {
    let open = |grammar: &Arc<Grammar>, label: &str| {
        Session::open(
            Arc::clone(grammar),
            GrammarSource {
                semantic_hash: label.to_string(),
                writing_system_digest: None,
            },
            config,
            LoadReport::default(),
        )
    };
    let before_session = open(before, "before");
    let after_session = open(after, "after");
    diff_sessions(&before_session, &after_session, words, options)
}

/// Formats a compact deterministic text report (summary header plus one TSV row per changed word).
pub fn format_text_report(diff: &GrammarTranslationDiff) -> String {
    let mut out = format!(
        "total={}\tunchanged={}\tchanged={}\tgained={}\tlost={}\n",
        diff.summary.total,
        diff.summary.unchanged,
        diff.summary.changed,
        diff.summary.gained,
        diff.summary.lost
    );
    for change in &diff.changes {
        let before = join_readings(&change.before);
        let after = join_readings(&change.after);
        out.push_str(&format!(
            "{}\t{}\t{}\t{}\n",
            change.kind.as_str(),
            change.word,
            before,
            after
        ));
    }
    out
}

fn join_readings(answer: &TranslationAnswer) -> String {
    if answer.readings.is_empty() {
        return "-".to_string();
    }
    answer
        .readings
        .iter()
        .map(|r| r.text.as_str())
        .collect::<Vec<_>>()
        .join(" | ")
}
