use crate::xml::RawGraph;
use crate::{SpellingStatus, WordformSpelling};

/// FieldWorks' `SpellingStatus` values: 0 undecided, 1 incorrect, 2 correct.
fn status_of(value: i64) -> Option<SpellingStatus> {
    match value {
        1 => Some(SpellingStatus::Incorrect),
        2 => Some(SpellingStatus::Correct),
        _ => None,
    }
}

/// The wordforms a person marked correct or incorrect, by their form in the default vernacular writing system, sorted by form. Undecided wordforms, and wordforms with no form in that writing system, are left out.
pub(crate) fn extract(
    graph: &RawGraph,
    vernacular_writing_systems: &[String],
) -> Vec<WordformSpelling> {
    let Some(default_ws) = vernacular_writing_systems.first() else {
        return Vec::new();
    };
    let mut marked: Vec<WordformSpelling> = graph
        .by_class("WfiWordform")
        .filter_map(|wordform| {
            let status = status_of(wordform.node.val_int("SpellingStatus")?)?;
            let form = wordform
                .node
                .ws_forms("Form")
                .into_iter()
                .find(|form| form.ws == *default_ws)?
                .form;
            Some(WordformSpelling { form, status })
        })
        .collect();
    marked.sort_by(|a, b| a.form.cmp(&b.form));
    marked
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
