//! Lossless comment-preserving patcher for `pangloss-word-lists/v2` documents: validates input and edits, splices only affected array spans via `toml_patch`, and re-parses with [`WordListsDocument::from_text`].

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::envelope::{ErrorBody, ErrorCode};
use crate::toml_patch::{
    apply_edits, decode_scalar_string, detect_eol, plan_string_array_edits, restore_bom, strip_bom,
    ParsedToml, SpanEdit, ValueSpan,
};
use crate::word_lists::{nfd, toml_string, WordListsDocument};

/// Which list inside a `pangloss-word-lists/v2` document an edit targets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub enum WordListName {
    Accepted,
    Ignored,
    AcceptWithoutSuggest,
}

impl WordListName {
    fn as_key(self) -> &'static str {
        match self {
            WordListName::Accepted => "accepted",
            WordListName::Ignored => "ignored",
            WordListName::AcceptWithoutSuggest => "accept_without_suggest",
        }
    }
}

/// How `add` handles a word already present (under NFD) in the opposite list.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub enum WordListConflict {
    /// Remove NFD-equivalent entries from the opposite list and add to the target list (matches Vern's `withWords`).
    #[default]
    Move,
    /// Leave entries already in the opposite list untouched (matches Vern's `mergeAccepted`).
    Skip,
}

/// One atomic edit in a `wordLists` `mode: "patch"` request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(
    tag = "op",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum WordListEdit {
    Add {
        list: WordListName,
        words: Vec<String>,
        #[serde(default)]
        on_conflict: WordListConflict,
    },
    Remove {
        list: WordListName,
        words: Vec<String>,
    },
}

/// Result of patching a `pangloss-word-lists/v2` document.
#[derive(Debug, Clone)]
pub(crate) struct PatchedWordLists {
    pub document: WordListsDocument,
    pub text: String,
    pub document_changed: bool,
}

fn refuse(message: impl Into<String>) -> ErrorBody {
    ErrorBody::new(ErrorCode::BadRequest, message)
}

fn validate_language_tag(language: &str) -> Result<(), ErrorBody> {
    if language.trim().is_empty() {
        return Err(refuse("word lists: \"language\" is empty").with_field("language", ""));
    }
    if language != language.trim() {
        return Err(refuse(format!(
            "word lists: \"language\" {language:?} has leading or trailing white space"
        ))
        .with_field("language", language));
    }
    Ok(())
}

fn validate_word(language: &str, list: WordListName, word: &str) -> Result<String, ErrorBody> {
    if word.is_empty() || word.chars().any(char::is_whitespace) {
        return Err(refuse(format!(
            "word lists for {language:?}: {word:?} in {:?} is not a single word (an entry is not empty and holds no whitespace)",
            list.as_key()
        ))
        .with_field("language", language));
    }
    Ok(nfd(word))
}

type LogicalLists = (BTreeSet<String>, BTreeSet<String>, BTreeSet<String>);

fn apply_logical_edits(
    language: &str,
    initial_accepted: &BTreeSet<String>,
    initial_ignored: &BTreeSet<String>,
    initial_no_suggest: &BTreeSet<String>,
    edits: &[WordListEdit],
) -> Result<LogicalLists, ErrorBody> {
    let mut accepted = initial_accepted.clone();
    let mut ignored = initial_ignored.clone();
    let mut no_suggest = initial_no_suggest.clone();

    for edit in edits {
        match edit {
            WordListEdit::Add {
                list,
                words,
                on_conflict,
            } => {
                for raw in words {
                    let word = validate_word(language, *list, raw)?;
                    let (target, other_a, other_b) = match list {
                        WordListName::Accepted => (&mut accepted, &mut ignored, &mut no_suggest),
                        WordListName::Ignored => (&mut ignored, &mut accepted, &mut no_suggest),
                        WordListName::AcceptWithoutSuggest => {
                            (&mut no_suggest, &mut accepted, &mut ignored)
                        }
                    };
                    let in_other = other_a.contains(&word) || other_b.contains(&word);
                    if in_other {
                        if *on_conflict == WordListConflict::Move {
                            other_a.remove(&word);
                            other_b.remove(&word);
                            target.insert(word);
                        }
                    } else {
                        target.insert(word);
                    }
                }
            }
            WordListEdit::Remove { list, words } => {
                for raw in words {
                    let word = validate_word(language, *list, raw)?;
                    let target = match list {
                        WordListName::Accepted => &mut accepted,
                        WordListName::Ignored => &mut ignored,
                        WordListName::AcceptWithoutSuggest => &mut no_suggest,
                    };
                    target.remove(&word);
                }
            }
        }
    }

    Ok((accepted, ignored, no_suggest))
}

fn find_table_header_start(body: &str, table: &str) -> Option<usize> {
    let header = format!("[{table}]");
    let mut offset = 0usize;
    for line in body.split_inclusive('\n') {
        if line.trim() == header {
            return Some(offset);
        }
        offset += line.len();
    }
    None
}

/// Applies `edits` to an optional word-lists TOML document, creating a fresh canonical document for `language` when `input` is absent or blank and preserving comments/layout/CRLF/BOM otherwise.
pub(crate) fn patch_word_lists(
    input: Option<&str>,
    language: Option<&str>,
    edits: &[WordListEdit],
) -> Result<PatchedWordLists, ErrorBody> {
    if edits.is_empty() {
        return Err(refuse(
            "mode \"patch\" requires a non-empty \"edits\" array",
        ));
    }

    let existing = input.filter(|text| !strip_bom(text).1.trim().is_empty());
    let Some(raw_text) = existing else {
        let Some(lang) = language else {
            return Err(refuse(
                "word lists: creating a new document requires \"language\"",
            ));
        };
        validate_language_tag(lang)?;
        let empty = BTreeSet::new();
        let (accepted, ignored, no_suggest) =
            apply_logical_edits(lang, &empty, &empty, &empty, edits)?;
        let doc = WordListsDocument::from_lists(
            lang,
            accepted.iter().map(String::as_str),
            ignored.iter().map(String::as_str),
        )?
        .with_accept_without_suggest(no_suggest.iter().map(String::as_str))?;
        let text = doc.to_file_text();
        let empty_overrides = BTreeMap::new();
        let verified = verify_round_trip(
            &text,
            lang,
            &accepted,
            &ignored,
            &no_suggest,
            &empty_overrides,
        )?;
        return Ok(PatchedWordLists {
            document: verified,
            text,
            document_changed: true,
        });
    };

    // Validate full document semantics and TOML shape first so #1586 line/column errors stay intact.
    let initial = WordListsDocument::from_text(raw_text)?;
    if let Some(req_lang) = language {
        validate_language_tag(req_lang)?;
        if !initial.language.eq_ignore_ascii_case(req_lang) {
            return Err(refuse(format!(
                "word lists: request \"language\" {req_lang:?} does not match document \"language\" {:?}",
                initial.language
            ))
            .with_field("language", req_lang));
        }
    }

    let initial_accepted: BTreeSet<String> = initial.accepted.iter().cloned().collect();
    let initial_ignored: BTreeSet<String> = initial.ignored.iter().cloned().collect();
    let initial_no_suggest: BTreeSet<String> =
        initial.accept_without_suggest.iter().cloned().collect();
    let initial_overrides = initial.overrides.clone();
    let (target_accepted, target_ignored, target_no_suggest) = apply_logical_edits(
        &initial.language,
        &initial_accepted,
        &initial_ignored,
        &initial_no_suggest,
        edits,
    )?;

    if target_accepted == initial_accepted
        && target_ignored == initial_ignored
        && target_no_suggest == initial_no_suggest
    {
        return Ok(PatchedWordLists {
            document: initial,
            text: raw_text.to_string(),
            document_changed: false,
        });
    }

    let (has_bom, body) = strip_bom(raw_text);
    let eol = detect_eol(body);
    let parsed = ParsedToml::parse("word lists", body)?;

    let mut span_edits = Vec::new();
    for (key, init_set, target_set) in [
        ("accepted", &initial_accepted, &target_accepted),
        ("ignored", &initial_ignored, &target_ignored),
        (
            "accept_without_suggest",
            &initial_no_suggest,
            &target_no_suggest,
        ),
    ] {
        let removed_words: BTreeSet<&str> = init_set
            .difference(target_set)
            .map(String::as_str)
            .collect();
        let inserts: Vec<(String, String)> = target_set
            .difference(init_set)
            .map(|w| (w.clone(), toml_string(w)))
            .collect();
        if removed_words.is_empty() && inserts.is_empty() {
            continue;
        }
        let Some(entry) = parsed
            .entries
            .iter()
            .find(|e| e.table.is_empty() && e.key_path.len() == 1 && e.key_path[0] == key)
        else {
            if key == "accept_without_suggest" && removed_words.is_empty() {
                let mut block = String::new();
                block.push_str("accept_without_suggest = [");
                block.push_str(eol);
                for (_, encoded) in &inserts {
                    block.push_str("  ");
                    block.push_str(encoded);
                    block.push(',');
                    block.push_str(eol);
                }
                block.push(']');
                block.push_str(eol);
                let (at, text) = match find_table_header_start(body, "overrides") {
                    Some(header_at) => (header_at, format!("{block}{eol}")),
                    None if body.ends_with('\n') => (body.len(), block),
                    None => (body.len(), format!("{eol}{block}")),
                };
                span_edits.push(SpanEdit::replace(at, at, text));
                continue;
            }
            return Err(ErrorBody::new(
                ErrorCode::Internal,
                format!("word lists patch could not locate {key:?} array span"),
            ));
        };
        let ValueSpan::Array {
            open,
            close,
            elements,
        } = &entry.value
        else {
            return Err(ErrorBody::new(
                ErrorCode::Internal,
                format!("word lists patch expected {key:?} to be an array"),
            ));
        };
        let mut item_keys = Vec::with_capacity(elements.len());
        let mut remove_indices = BTreeSet::new();
        for (idx, item) in elements.iter().enumerate() {
            let ValueSpan::Scalar { span, encoding } = item.value else {
                return Err(ErrorBody::new(
                    ErrorCode::Internal,
                    format!("word lists patch expected string element in {key:?}"),
                ));
            };
            let decoded = decode_scalar_string("word lists", body, span, encoding)?;
            let key_nfd = nfd(&decoded);
            if removed_words.contains(key_nfd.as_str()) {
                remove_indices.insert(idx);
            }
            item_keys.push(key_nfd);
        }
        span_edits.extend(plan_string_array_edits(
            body,
            eol,
            *open,
            *close,
            elements,
            &item_keys,
            &remove_indices,
            &inserts,
            &parsed.comments,
        ));
    }

    let patched_body = apply_edits(body, &span_edits)?;
    let patched_text = restore_bom(has_bom, patched_body);
    let verified = verify_round_trip(
        &patched_text,
        &initial.language,
        &target_accepted,
        &target_ignored,
        &target_no_suggest,
        &initial_overrides,
    )?;
    let document_changed = patched_text != raw_text;

    Ok(PatchedWordLists {
        document: verified,
        text: patched_text,
        document_changed,
    })
}

fn verify_round_trip(
    text: &str,
    expected_language: &str,
    expected_accepted: &BTreeSet<String>,
    expected_ignored: &BTreeSet<String>,
    expected_no_suggest: &BTreeSet<String>,
    expected_overrides: &BTreeMap<String, String>,
) -> Result<WordListsDocument, ErrorBody> {
    let parsed = WordListsDocument::from_text(text)?;
    let got_accepted: BTreeSet<String> = parsed.accepted.iter().cloned().collect();
    let got_ignored: BTreeSet<String> = parsed.ignored.iter().cloned().collect();
    let got_no_suggest: BTreeSet<String> = parsed.accept_without_suggest.iter().cloned().collect();
    if parsed.language != expected_language
        || got_accepted != *expected_accepted
        || got_ignored != *expected_ignored
        || got_no_suggest != *expected_no_suggest
        || parsed.overrides != *expected_overrides
    {
        return Err(ErrorBody::new(
            ErrorCode::Internal,
            "word lists patch round-trip verification failed: output did not match expected document",
        ));
    }
    Ok(parsed)
}

#[cfg(test)]
#[path = "word_lists_patch_tests.rs"]
mod tests;
