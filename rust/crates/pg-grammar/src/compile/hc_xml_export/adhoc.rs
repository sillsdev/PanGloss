//! Ad hoc prohibitions, written against every morpheme and allomorph id the lexicon registered.

use std::fmt::Write as _;

use pg_snapshot::*;

use super::Exporter;
use crate::compile::msa_merge::MsaMerge;

/// Every way to pick one id from each list, the first list varying slowest.
fn cross_product(lists: &[Vec<String>]) -> Vec<Vec<&str>> {
    lists.iter().fold(vec![Vec::new()], |prefixes, list| {
        prefixes
            .iter()
            .flat_map(|prefix| {
                list.iter().map(move |id| {
                    let mut next = prefix.clone();
                    next.push(id.as_str());
                    next
                })
            })
            .collect()
    })
}

fn adjacency_name(a: Adjacency) -> &'static str {
    match a {
        Adjacency::Anywhere => "anywhere",
        Adjacency::SomewhereToLeft => "somewhereToLeft",
        Adjacency::SomewhereToRight => "somewhereToRight",
        Adjacency::AdjacentToLeft => "adjacentToLeft",
        Adjacency::AdjacentToRight => "adjacentToRight",
    }
}

impl<'a> Exporter<'a> {
    pub(super) fn co_occurrence_rules(&mut self, merge: &MsaMerge<'a>) -> String {
        let mut morphemes = String::new();
        let mut allomorphs = String::new();
        for rule in &self.s.morphology.adhoc_prohibitions {
            let (guid, is_allomorph, primary, others, adjacency) = match rule {
                AdhocProhibition::Allomorph {
                    guid,
                    disabled: false,
                    primary,
                    others,
                    adjacency,
                } => (
                    guid,
                    true,
                    primary.as_str(),
                    others.iter().map(String::as_str).collect(),
                    adjacency,
                ),
                AdhocProhibition::Morpheme {
                    guid,
                    disabled: false,
                    primary,
                    others,
                    adjacency,
                } => (
                    guid,
                    false,
                    merge.representative_guid(primary),
                    merge.unique_guids(others),
                    adjacency,
                ),
                _ => continue,
            };
            let others: Vec<&str> = others;
            let registry = if is_allomorph {
                &self.allomorph_ids
            } else {
                &self.morpheme_ids
            };
            // HCLoader writes no rule for a key that loaded nothing, or for no others.
            let Some(primaries) = registry.get(primary).cloned() else {
                continue;
            };
            let copies: Option<Vec<Vec<String>>> =
                others.iter().map(|o| registry.get(*o).cloned()).collect();
            // `HCLoader` emits no rule naming a circumfix half.
            if is_allomorph && others.iter().any(|o| self.circumfix_halves.contains(*o)) {
                continue;
            }
            let Some(copies) = copies else {
                self.refuse(
                    "adhoc_prohibitions_unsupported",
                    format!(
                        "ad hoc prohibition {guid:?} names an item the export did not write; `compile` refuses it too"
                    ),
                );
                continue;
            };
            if copies.is_empty() {
                continue;
            }
            let (element, one, many, out) = if is_allomorph {
                (
                    "AllomorphCoOccurrenceRule",
                    "primaryAllomorph",
                    "otherAllomorphs",
                    &mut allomorphs,
                )
            } else {
                (
                    "MorphemeCoOccurrenceRule",
                    "primaryMorpheme",
                    "otherMorphemes",
                    &mut morphemes,
                )
            };
            for chosen in cross_product(&copies) {
                for id in &primaries {
                    let _ = writeln!(
                        out,
                        "<{element} {one}=\"{id}\" {many}=\"{}\" adjacency=\"{}\" />",
                        chosen.join(" "),
                        adjacency_name(*adjacency)
                    );
                }
            }
        }
        let mut xml = String::new();
        for (tag, body) in [
            ("MorphemeCoOccurrenceRules", morphemes),
            ("AllomorphCoOccurrenceRules", allomorphs),
        ] {
            if !body.is_empty() {
                let _ = writeln!(xml, "<{tag}>\n{body}</{tag}>");
            }
        }
        xml
    }
}
