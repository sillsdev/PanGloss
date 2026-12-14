use pg_snapshot::{FwClass, FwObjectRef, Warning};

use crate::xml::RawGraph;
use crate::{SpellingStatus, WordformSpelling, WordformSpellings};

/// FieldWorks' `SpellingStatus` values: 0 undecided, 1 incorrect, 2 correct. `Ok(None)` is undecided; `Err` is a value this crate has no meaning for.
fn status_of(value: i64) -> Result<Option<SpellingStatus>, i64> {
    match value {
        0 => Ok(None),
        1 => Ok(Some(SpellingStatus::Incorrect)),
        2 => Ok(Some(SpellingStatus::Correct)),
        other => Err(other),
    }
}

fn wordform_subject(wordform: &crate::xml::Record) -> FwObjectRef {
    FwObjectRef::new(FwClass::from_wire(wordform.class))
        .guid(wordform.guid.to_string())
        .source_class(wordform.class)
        .field("SpellingStatus")
}

/// The wordforms a person marked correct or incorrect, by their form in the default vernacular writing system, sorted by form, with a warning for each mark that could not be read and each form marked both ways. Undecided wordforms (status 0) are left out silently.
pub(crate) fn extract(
    graph: &RawGraph,
    vernacular_writing_systems: &[String],
) -> (WordformSpellings, Vec<Warning>) {
    let mut warnings = Vec::new();
    let Some(default_ws) = vernacular_writing_systems.first() else {
        if graph
            .by_class("WfiWordform")
            .any(|w| w.node.val_int("SpellingStatus").is_some_and(|v| v != 0))
        {
            warnings.push(Warning::new(
                super::codes::MISSING_REQUIRED_FIELD,
                "spelling: the project lists no vernacular writing system, so no wordform spelling mark was read.",
            ));
        }
        return (
            WordformSpellings {
                project_guid: project_guid(graph),
                marks: Vec::new(),
            },
            warnings,
        );
    };
    let mut marked: Vec<WordformSpelling> = Vec::new();
    for wordform in graph.by_class("WfiWordform") {
        let Some(value) = wordform.node.val_int("SpellingStatus") else {
            continue;
        };
        let status = match status_of(value) {
            Ok(Some(status)) => status,
            Ok(None) => continue,
            Err(other) => {
                warnings.push(
                    Warning::new(
                        super::codes::UNRECOGNIZED_ENUM_VALUE,
                        format!(
                            "spelling: wordform {} has SpellingStatus {other}, which is not 0, 1 or 2; its mark was ignored.",
                            wordform.guid
                        ),
                    )
                    .with_subject(wordform_subject(wordform)),
                );
                continue;
            }
        };
        let Some(form) = wordform
            .node
            .ws_forms("Form")
            .into_iter()
            .find(|form| form.ws == *default_ws)
        else {
            warnings.push(
                Warning::new(
                    super::codes::MISSING_REQUIRED_FIELD,
                    format!(
                        "spelling: wordform {} is marked but has no form in the default vernacular writing system '{default_ws}'; its mark was ignored.",
                        wordform.guid
                    ),
                )
                .with_subject(wordform_subject(wordform)),
            );
            continue;
        };
        marked.push(WordformSpelling {
            form: form.form,
            status,
        });
    }
    marked.sort_by(|a, b| a.form.cmp(&b.form));
    warn_on_conflicting_marks(&marked, &mut warnings);
    (
        WordformSpellings {
            project_guid: project_guid(graph),
            marks: marked,
        },
        warnings,
    )
}

/// The guid of the project's `LangProject` record, lowercase as the file writes it.
fn project_guid(graph: &RawGraph) -> Option<String> {
    graph
        .by_class("LangProject")
        .next()
        .map(|record| record.guid.to_string())
}

/// One warning per form marked both correct and incorrect, comparing the written form and its lowercase in NFD. The check still resolves such a form to incorrect.
fn warn_on_conflicting_marks(marked: &[WordformSpelling], warnings: &mut Vec<Warning>) {
    use std::collections::BTreeMap;
    use unicode_normalization::UnicodeNormalization;
    let mut by_key: BTreeMap<String, (bool, bool)> = BTreeMap::new();
    for entry in marked {
        let key: String = entry.form.nfd().collect::<String>().to_lowercase();
        let seen = by_key.entry(key).or_default();
        match entry.status {
            SpellingStatus::Correct => seen.0 = true,
            SpellingStatus::Incorrect => seen.1 = true,
        }
    }
    for (key, (correct, incorrect)) in by_key {
        if correct && incorrect {
            warnings.push(Warning::new(
                super::codes::CONFLICTING_SPELLING_MARKS,
                format!(
                    "spelling: the form '{key}' is marked both correct and incorrect (after case folding); the check treats it as incorrect."
                ),
            ));
        }
    }
}

/// The crate's own fixture project with four wordforms added: correct, incorrect, undecided, incorrect.
#[cfg(test)]
fn project_with_wordforms() -> String {
    let base = include_str!("../../tests/data/fixture.fwdata");
    let wordform = |n: u32, form: &str, status: u8| {
        format!(
            "<rt class=\"WfiWordform\" guid=\"00000000-0000-0000-0000-00000000080{n}\">\n<Checksum val=\"0\" />\n<Form>\n<AUni ws=\"fx\">{form}</AUni>\n</Form>\n<SpellingStatus val=\"{status}\" />\n</rt>\n"
        )
    };
    let extra = [
        wordform(1, "e\u{301}de\u{301}", 2),
        wordform(2, "tad\u{e9}", 1),
        wordform(3, "d\u{e9}", 0),
        wordform(4, "qq", 1),
    ]
    .concat();
    base.replace("</languageproject>", &format!("{extra}</languageproject>"))
}

#[cfg(test)]
mod tests {
    use crate::SpellingStatus::{Correct, Incorrect};

    #[test]
    fn a_project_with_both_statuses_lists_the_decided_wordforms_only() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("p.fwdata");
        std::fs::write(&path, super::project_with_wordforms()).unwrap();
        for lean in [false, true] {
            let (_, report) = if lean {
                crate::import_file_lean(&path)
            } else {
                crate::import_file(&path)
            }
            .unwrap();
            let listed: Vec<_> = report
                .wordform_spellings
                .iter()
                .map(|w| (w.form.as_str(), w.status))
                .collect();
            // Sorted by form; the undecided wordform is absent.
            assert_eq!(
                listed,
                [
                    ("e\u{301}de\u{301}", Correct),
                    ("qq", Incorrect),
                    ("tad\u{e9}", Incorrect)
                ],
                "lean={lean}"
            );
        }
    }
}

#[cfg(test)]
mod warning_tests {
    use crate::SpellingStatus::{Correct, Incorrect};

    fn wordform(n: u32, ws: &str, form: &str, status: &str) -> String {
        format!(
            "<rt class=\"WfiWordform\" guid=\"00000000-0000-0000-0000-00000000090{n}\">\n<Checksum val=\"0\" />\n<Form>\n<AUni ws=\"{ws}\">{form}</AUni>\n</Form>\n<SpellingStatus val=\"{status}\" />\n</rt>\n"
        )
    }

    fn import(extra: &str) -> crate::ImportReport {
        let base = include_str!("../../tests/data/fixture.fwdata");
        let text = base.replace("</languageproject>", &format!("{extra}</languageproject>"));
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("p.fwdata");
        std::fs::write(&path, text).unwrap();
        crate::import_file_lean(&path).unwrap().1
    }

    fn spelling_warnings(report: &crate::ImportReport) -> Vec<&pg_snapshot::Warning> {
        report
            .warnings
            .iter()
            .filter(|w| w.message.starts_with("spelling:"))
            .collect()
    }

    #[test]
    fn an_unknown_status_warns_and_undecided_stays_silent() {
        let report = import(&format!(
            "{}{}{}",
            wordform(1, "fx", "aa", "3"),
            wordform(2, "fx", "bb", "0"),
            wordform(3, "fx", "cc", "2"),
        ));
        let warned = spelling_warnings(&report);
        assert_eq!(warned.len(), 1, "{warned:?}");
        assert_eq!(warned[0].code, "fwdata.unrecognized-enum-value");
        assert!(warned[0].message.contains("SpellingStatus 3"));
        let listed: Vec<_> = report
            .wordform_spellings
            .iter()
            .map(|w| (w.form.as_str(), w.status))
            .collect();
        assert_eq!(listed, [("cc", Correct)]);
    }

    #[test]
    fn a_marked_wordform_with_no_default_vernacular_form_warns() {
        let report = import(&format!(
            "{}{}",
            wordform(1, "zz", "aa", "1"),
            wordform(2, "zz", "bb", "0"),
        ));
        let warned = spelling_warnings(&report);
        assert_eq!(warned.len(), 1, "{warned:?}");
        assert_eq!(warned[0].code, "fwdata.missing-required-field");
        assert!(warned[0]
            .message
            .contains("no form in the default vernacular"));
        assert!(report.wordform_spellings.is_empty());
    }

    #[test]
    fn a_form_marked_both_ways_warns_once_and_stays_listed_both_ways() {
        let report = import(&format!(
            "{}{}{}",
            wordform(1, "fx", "Cat", "2"),
            wordform(2, "fx", "cat", "1"),
            wordform(3, "fx", "dog", "2"),
        ));
        let warned = spelling_warnings(&report);
        assert_eq!(warned.len(), 1, "{warned:?}");
        assert_eq!(warned[0].code, "fwdata.conflicting-spelling-marks");
        let listed: Vec<_> = report
            .wordform_spellings
            .iter()
            .map(|w| (w.form.as_str(), w.status))
            .collect();
        assert_eq!(
            listed,
            [("Cat", Correct), ("cat", Incorrect), ("dog", Correct)]
        );
    }

    #[test]
    fn an_empty_vernacular_list_warns_once_for_the_project() {
        use crate::xml::parse_fwdata;
        let text = include_str!("../../tests/data/fixture.fwdata").replace(
            "</languageproject>",
            &format!(
                "{}{}</languageproject>",
                wordform(1, "fx", "aa", "1"),
                wordform(2, "fx", "bb", "2")
            ),
        );
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("p.fwdata");
        std::fs::write(&path, text).unwrap();
        let graph = parse_fwdata(&path).unwrap();
        let (marks, warnings) = super::extract(&graph, &[]);
        assert!(marks.is_empty());
        assert_eq!(warnings.len(), 1);
        assert_eq!(warnings[0].code, "fwdata.missing-required-field");
        let (_, none) = super::extract(&graph, &["fx".to_string()]);
        assert!(none.is_empty());
    }
}

#[cfg(test)]
mod identity_tests {
    #[test]
    fn spelling_status_is_no_part_of_the_snapshot_or_the_grammar_hash() {
        let text = super::project_with_wordforms();
        let stripped: String = text
            .lines()
            .filter(|line| !line.contains("<SpellingStatus"))
            .map(|line| format!("{line}\n"))
            .collect();
        assert_ne!(text.len(), stripped.len());
        let dir = tempfile::tempdir().unwrap();
        let mut snapshots = Vec::new();
        for (name, body) in [("a", &text), ("b", &stripped)] {
            let sub = dir.path().join(name);
            std::fs::create_dir_all(&sub).unwrap();
            let file = sub.join("p.fwdata");
            std::fs::write(&file, body).unwrap();
            snapshots.push(crate::import_file_lean(&file).unwrap().0);
        }
        assert!(snapshots[0] == snapshots[1], "snapshot differs");
        assert_eq!(snapshots[0].grammar_hash(), snapshots[1].grammar_hash());
    }
}
