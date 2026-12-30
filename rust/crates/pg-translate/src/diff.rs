//! Deterministic diff between word translation readings produced before and after an edit.

use serde::Serialize;

use crate::{Reading, Translation};

/// Classification of one word's translation readings between two runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ChangeKind {
    Unchanged,
    Changed,
    Gained,
    Lost,
}

impl ChangeKind {
    /// Lowercase wire label for text and TSV reports.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Unchanged => "unchanged",
            Self::Changed => "changed",
            Self::Gained => "gained",
            Self::Lost => "lost",
        }
    }
}

/// Summary counts across every word compared in a translation diff.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiffSummary {
    pub total: usize,
    pub unchanged: usize,
    pub changed: usize,
    pub gained: usize,
    pub lost: usize,
}

impl DiffSummary {
    /// Records one word's classification.
    pub fn record(&mut self, kind: ChangeKind) {
        self.total += 1;
        match kind {
            ChangeKind::Unchanged => self.unchanged += 1,
            ChangeKind::Changed => self.changed += 1,
            ChangeKind::Gained => self.gained += 1,
            ChangeKind::Lost => self.lost += 1,
        }
    }
}

/// One word whose translation readings changed, were gained, or were lost.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WordChange {
    pub word: String,
    pub kind: ChangeKind,
    pub before: Vec<Reading>,
    pub after: Vec<Reading>,
}

/// Deterministic report over a word list; unchanged words are omitted from `changes`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TranslationDiffReport {
    pub summary: DiffSummary,
    pub changes: Vec<WordChange>,
}

/// Classifies the change between two reading lists.
pub fn classify_readings(before: &[Reading], after: &[Reading]) -> ChangeKind {
    match (before.is_empty(), after.is_empty()) {
        (true, true) => ChangeKind::Unchanged,
        (true, false) => ChangeKind::Gained,
        (false, true) => ChangeKind::Lost,
        (false, false) if before == after => ChangeKind::Unchanged,
        (false, false) => ChangeKind::Changed,
    }
}

/// Classifies the change between two complete translations, including truncation and left-out rows.
pub fn classify_translation(before: &Translation, after: &Translation) -> ChangeKind {
    match (before.readings.is_empty(), after.readings.is_empty()) {
        (true, false) => ChangeKind::Gained,
        (false, true) => ChangeKind::Lost,
        _ if before == after => ChangeKind::Unchanged,
        _ => ChangeKind::Changed,
    }
}

/// Builds a deterministic diff report from `(word, before, after)` pairs.
///
/// Unchanged words are counted in `summary.unchanged` and omitted from `changes`.
/// Changed words are sorted stably by `word`.
pub fn diff_translations(
    items: impl IntoIterator<Item = (String, Translation, Translation)>,
) -> TranslationDiffReport {
    let mut summary = DiffSummary::default();
    let mut changes = Vec::new();
    for (word, before, after) in items {
        let kind = classify_translation(&before, &after);
        summary.record(kind);
        if kind != ChangeKind::Unchanged {
            changes.push(WordChange {
                word,
                kind,
                before: before.readings,
                after: after.readings,
            });
        }
    }
    changes.sort_by(|a, b| a.word.cmp(&b.word));
    TranslationDiffReport { summary, changes }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{LeftOut, LeftOutReason, Source};

    fn reading(text: &str, source: Source) -> Reading {
        Reading {
            text: text.to_string(),
            source,
            analyses: vec![0],
            senses: vec!["s1".to_string()],
            uncertain: Vec::new(),
            not_said: Vec::new(),
            dropped: Vec::new(),
            per_analysis: Vec::new(),
            explain: None,
        }
    }

    fn translation(readings: Vec<Reading>) -> Translation {
        Translation {
            readings,
            #[cfg(not(target_family = "wasm"))]
            ir_readings: Vec::new(),
            left_out: Vec::new(),
            truncated: false,
        }
    }

    #[test]
    fn classifies_unchanged_changed_gained_and_lost() {
        let a = reading("plank", Source::Entry);
        let b = reading("board", Source::Entry);
        assert_eq!(classify_readings(&[], &[]), ChangeKind::Unchanged);
        assert_eq!(
            classify_readings(std::slice::from_ref(&a), std::slice::from_ref(&a)),
            ChangeKind::Unchanged
        );
        assert_eq!(
            classify_readings(&[], std::slice::from_ref(&a)),
            ChangeKind::Gained
        );
        assert_eq!(
            classify_readings(std::slice::from_ref(&a), &[]),
            ChangeKind::Lost
        );
        assert_eq!(classify_readings(&[a], &[b]), ChangeKind::Changed);
    }

    #[test]
    fn diff_translations_omits_unchanged_and_sorts_deterministically() {
        let plank = reading("plank", Source::Entry);
        let board = reading("board", Source::Entry);
        let song = reading("I sang", Source::Composed);
        let items = vec![
            (
                "same".to_string(),
                translation(vec![plank.clone()]),
                translation(vec![plank.clone()]),
            ),
            (
                "zed".to_string(),
                translation(vec![plank.clone()]),
                translation(vec![board.clone()]),
            ),
            (
                "alpha".to_string(),
                translation(Vec::new()),
                translation(vec![song.clone()]),
            ),
            (
                "mid".to_string(),
                translation(vec![plank.clone()]),
                translation(Vec::new()),
            ),
            (
                "empty".to_string(),
                translation(Vec::new()),
                translation(Vec::new()),
            ),
        ];
        let report = diff_translations(items);
        assert_eq!(
            report.summary,
            DiffSummary {
                total: 5,
                unchanged: 2,
                changed: 1,
                gained: 1,
                lost: 1,
            }
        );
        let keys: Vec<(&str, ChangeKind)> = report
            .changes
            .iter()
            .map(|c| (c.word.as_str(), c.kind))
            .collect();
        assert_eq!(
            keys,
            vec![
                ("alpha", ChangeKind::Gained),
                ("mid", ChangeKind::Lost),
                ("zed", ChangeKind::Changed),
            ]
        );
        assert_eq!(report.changes[0].after, vec![song]);
        assert_eq!(report.changes[1].before, vec![plank.clone()]);
        assert_eq!(report.changes[2].before, vec![plank]);
        assert_eq!(report.changes[2].after, vec![board]);
    }

    #[test]
    fn detects_left_out_and_truncation_changes_with_identical_readings() {
        let r = reading("plank", Source::Entry);
        let before = translation(vec![r.clone()]);
        let mut after = translation(vec![r]);
        after.left_out.push(LeftOut {
            analysis: 1,
            why: LeftOutReason::Literal,
        });
        assert_eq!(classify_translation(&before, &after), ChangeKind::Changed);
        let mut trunc = before.clone();
        trunc.truncated = true;
        assert_eq!(classify_translation(&before, &trunc), ChangeKind::Changed);
    }
}
