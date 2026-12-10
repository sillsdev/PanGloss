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

#[cfg(test)]
mod tests {
    use crate::SpellingStatus::{Correct, Incorrect};

    #[test]
    fn a_project_with_both_statuses_lists_the_decided_wordforms_only() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../pg-service/tests/data/check-spelling.fwdata");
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
