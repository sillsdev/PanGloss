//! The rows of the shipped word-form table that this lexicon's English glosses need.

use std::collections::{BTreeMap, BTreeSet};

use pg_translate::gloss::clean;
use pg_translate::word_forms::{lookup_keys, HeadKind};

use crate::catalog::{CatalogEntry, CatalogMsaKind, CatalogWordForms};

/// Left out of wasm to keep it small; `tools/wasm-package.sh` fails a wasm that holds it.
#[cfg(not(target_family = "wasm"))]
const TABLE: &str = include_str!("../../data/word-forms/word-forms-en-merged.tsv");
#[cfg(target_family = "wasm")]
const TABLE: &str = "";

/// What follows `marker` on the first header line that has it.
fn header<'a>(table: &'a str, marker: &str) -> &'a str {
    let mut lines = table.lines().take_while(|line| line.starts_with('#'));
    lines
        .find_map(|line| line.split_once(marker))
        .map_or("", |(_, rest)| rest)
}

/// The words that the English glosses of stem and complex-form senses are looked up by.
fn words_of(entries: &BTreeMap<String, CatalogEntry>) -> BTreeSet<String> {
    let mut words = BTreeSet::new();
    for entry in entries.values() {
        let complex = !entry.complex_form_links.is_empty();
        let of_stem = |msa: &String| {
            let mut msas = entry.msas.iter();
            msas.any(|m| &m.id == msa && m.kind == CatalogMsaKind::Stem)
        };
        let senses = entry
            .senses
            .iter()
            .filter(|s| complex || s.msa_id.as_ref().is_some_and(of_stem));
        for (ws, gloss) in senses.flat_map(|s| &s.gloss) {
            let language = ws.split('-').next().unwrap_or(ws);
            if !language.eq_ignore_ascii_case("en") {
                continue;
            }
            let gloss = clean(gloss);
            // Both head words, whatever the part of speech: a reading may use a word as another.
            words.extend(lookup_keys(&gloss, HeadKind::Verb));
            words.extend(lookup_keys(&gloss, HeadKind::Noun));
        }
    }
    words
}

pub(super) fn catalog_word_forms(
    entries: &BTreeMap<String, CatalogEntry>,
) -> Option<CatalogWordForms> {
    let words = words_of(entries);
    let rows: Vec<Vec<String>> = TABLE
        .lines()
        .filter(|line| !line.starts_with('#'))
        .map(|line| line.split('\t'))
        .filter(|columns| {
            let word = columns.clone().nth(1);
            word.is_some_and(|word| words.contains(word))
        })
        .map(|columns| columns.map(str::to_string).collect())
        .collect();
    if rows.is_empty() {
        return None;
    }
    let (source, licence) = header(TABLE, "# source ")
        .split(';')
        .next()
        .and_then(|named| named.rsplit_once(' '))
        .unwrap_or_default();
    Some(CatalogWordForms {
        version: header(TABLE, " version ").to_string(),
        source: source.to_string(),
        licence: licence.to_string(),
        rows,
    })
}

#[cfg(test)]
mod tests;
