//! The part of a lexicon that word translation reads, with the index from a component to its complex forms.

use std::collections::{BTreeMap, HashMap};

use pg_grammar_model::catalog::{CatalogEntry, CatalogLexicon};

/// Why a grammar cannot be translated from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unavailable {
    NoCatalog,
    NoLinks,
}

impl Unavailable {
    pub fn reason(self) -> &'static str {
        match self {
            Self::NoCatalog => "the grammar has no lexicon catalog",
            Self::NoLinks => "the pack was made before complex-form links were kept",
        }
    }
}

/// One sense of an entry, with its English gloss.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Sense {
    pub id: String,
    pub msa: Option<String>,
    pub gloss: String,
}

/// One entry as word translation reads it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct LexEntry {
    pub msas: Vec<String>,
    pub senses: Vec<Sense>,
    /// Per complex-form link, its component ids in order; each names an entry or a sense.
    pub complex_forms: Vec<Vec<String>>,
}

/// A component link's target: a sense means its entry plus its MSA.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Component {
    pub entry: String,
    pub msa: Option<String>,
}

#[derive(Debug, Clone)]
pub(crate) struct Form {
    pub entry: String,
    pub components: Vec<Component>,
}

/// The size of the complex-form index.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IndexSize {
    pub forms: usize,
    pub components: usize,
    /// Bytes held by the ids and records of the index, without allocator overhead.
    pub bytes: usize,
}

fn lex_entry(entry: &CatalogEntry, representative: &BTreeMap<String, String>) -> LexEntry {
    let merged = |msa: &String| representative.get(msa).unwrap_or(msa).clone();
    let senses = entry.senses.iter().map(|sense| Sense {
        id: sense.id.clone(),
        msa: sense.msa_id.as_ref().map(merged),
        gloss: english(&sense.gloss),
    });
    LexEntry {
        msas: entry.msas.iter().map(|m| merged(&m.id)).collect(),
        senses: senses.collect(),
        complex_forms: entry
            .complex_form_links
            .iter()
            .map(|link| link.components.clone())
            .collect(),
    }
}

/// The gloss in `en`, else in another English writing system, else none.
fn english(gloss: &BTreeMap<String, String>) -> String {
    let regional = || gloss.iter().find(|(ws, _)| ws.starts_with("en-"));
    gloss
        .get("en")
        .or_else(|| regional().map(|(_, text)| text))
        .cloned()
        .unwrap_or_default()
}

/// Entries by id, and the complex forms each entry is a component of.
#[derive(Debug, Default)]
pub struct Lexicon {
    senses: HashMap<String, Vec<Sense>>,
    msa_entry: HashMap<String, String>,
    pub(crate) forms: Vec<Form>,
    by_component: HashMap<String, Vec<usize>>,
}

impl Lexicon {
    /// `representative` maps a merged MSA to the one analyses name.
    pub fn from_catalog(
        catalog: Option<&CatalogLexicon>,
        representative: &BTreeMap<String, String>,
    ) -> Result<Self, Unavailable> {
        let catalog = catalog.ok_or(Unavailable::NoCatalog)?;
        if !catalog.links_kept {
            return Err(Unavailable::NoLinks);
        }
        let entries = catalog
            .entries
            .iter()
            .map(|(id, entry)| (id.clone(), lex_entry(entry, representative)))
            .collect();
        Ok(Self::new(entries))
    }

    /// Entries in id order make the index, and so every result, the same on each run.
    pub(crate) fn new(entries: BTreeMap<String, LexEntry>) -> Self {
        let sense_owner: HashMap<&str, (&str, Option<&str>)> = entries
            .iter()
            .flat_map(|(id, entry)| {
                entry
                    .senses
                    .iter()
                    .map(|s| (s.id.as_str(), (id.as_str(), s.msa.as_deref())))
            })
            .collect();
        let mut lexicon = Lexicon::default();
        for (id, entry) in &entries {
            let glossed = entry.senses.iter().any(|s| !s.gloss.is_empty());
            for link in entry.complex_forms.iter().filter(|_| glossed) {
                let components: Option<Vec<Component>> = link
                    .iter()
                    .map(|target| {
                        if entries.contains_key(target) {
                            Some(Component {
                                entry: target.clone(),
                                msa: None,
                            })
                        } else {
                            sense_owner.get(target.as_str()).map(|(e, msa)| Component {
                                entry: (*e).to_string(),
                                msa: msa.map(str::to_string),
                            })
                        }
                    })
                    .collect();
                // A link with an unknown target says nothing about which words it covers.
                let Some(components) = components.filter(|c| !c.is_empty()) else {
                    continue;
                };
                let at = lexicon.forms.len();
                for component in &components {
                    let listed = lexicon
                        .by_component
                        .entry(component.entry.clone())
                        .or_default();
                    if listed.last() != Some(&at) {
                        listed.push(at);
                    }
                }
                lexicon.forms.push(Form {
                    entry: id.clone(),
                    components,
                });
            }
        }
        for (id, entry) in entries {
            for msa in entry.msas {
                lexicon.msa_entry.insert(msa, id.clone());
            }
            lexicon.senses.insert(id, entry.senses);
        }
        lexicon
    }

    /// The entry a piece stands for: the one that owns its MSA, which for a variant is the main entry.
    pub(crate) fn entry_of<'a>(&'a self, entry: &'a str, msa: &str) -> &'a str {
        self.msa_entry.get(msa).map_or(entry, String::as_str)
    }

    pub(crate) fn forms_containing(&self, entry: &str) -> &[usize] {
        self.by_component.get(entry).map_or(&[], Vec::as_slice)
    }

    /// The glossed senses of `entry` under `msa`, or all its glossed senses when none names that MSA.
    pub(crate) fn senses(&self, entry: &str, msa: Option<&str>) -> Vec<&Sense> {
        let glossed = self
            .senses
            .get(entry)
            .into_iter()
            .flatten()
            .filter(|s| !s.gloss.is_empty());
        let of_msa: Vec<&Sense> = glossed
            .clone()
            .filter(|s| msa.is_some() && s.msa.as_deref() == msa)
            .collect();
        if of_msa.is_empty() {
            glossed.collect()
        } else {
            of_msa
        }
    }

    pub fn index_size(&self) -> IndexSize {
        let components: usize = self.forms.iter().map(|f| f.components.len()).sum();
        let ids: usize = self
            .forms
            .iter()
            .map(|f| f.entry.len() + f.components.iter().map(|c| c.entry.len()).sum::<usize>())
            .sum::<usize>()
            + self.by_component.keys().map(String::len).sum::<usize>();
        let listed: usize = self.by_component.values().map(Vec::len).sum();
        IndexSize {
            forms: self.forms.len(),
            components,
            bytes: ids
                + self.forms.len() * std::mem::size_of::<Form>()
                + components * std::mem::size_of::<Component>()
                + listed * std::mem::size_of::<usize>(),
        }
    }
}
