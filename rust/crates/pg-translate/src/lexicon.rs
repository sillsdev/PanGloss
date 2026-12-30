//! The part of a lexicon that word translation reads, with the index from a component to its complex forms.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use pg_grammar_model::catalog::{CatalogEntry, CatalogLexicon, CatalogMsa, CatalogPos};
use pg_grammar_model::sem_op::CompiledMsaSemantics;
use unicode_normalization::UnicodeNormalization;

use crate::meaning_node::{MsaPosTransition, PosCat};
use crate::sorted::insert_new;
use crate::word_forms::{Exceptions, HeadKind};
use crate::{Kind, Piece};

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
    /// The MSAs whose part of speech is one English inflects.
    pub heads: Vec<(String, HeadKind)>,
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

/// Normalizes a `CatalogPos` into `PosCat`, preferring `catalog_source_id` then English name/abbr.
pub(crate) fn pos_cat_of(pos: &CatalogPos) -> PosCat {
    if let Some(cat) = pos.catalog_source_id.as_deref() {
        match cat {
            "ProperNoun" => return PosCat::ProperNoun,
            "Verb" => return PosCat::Verb,
            "Noun" => return PosCat::Noun,
            "Adjective" => return PosCat::Adjective,
            "Adverb" => return PosCat::Adverb,
            "Numeral" => return PosCat::Numeral,
            _ => {}
        }
    }
    let en = |map: &BTreeMap<String, String>| english(map).trim().to_ascii_lowercase();
    let name = en(&pos.name);
    let abbr = en(&pos.abbr);
    if pos.name.iter().any(|(ws, value)| {
        is_english(ws) && {
            let lowered = value.trim().to_ascii_lowercase();
            lowered.ends_with("proper noun") || lowered == "prop" || lowered == "proper"
        }
    }) || pos.abbr.iter().any(|(ws, value)| {
        is_english(ws) && {
            let lowered = value.trim().to_ascii_lowercase();
            matches!(lowered.as_str(), "nprop" | "prop" | "pn")
        }
    }) {
        return PosCat::ProperNoun;
    }
    match name.rsplit(' ').next() {
        Some("verb") => return PosCat::Verb,
        Some("noun") => return PosCat::Noun,
        Some("adjective") => return PosCat::Adjective,
        Some("adverb") => return PosCat::Adverb,
        Some("numeral") | Some("number") => return PosCat::Numeral,
        _ => {}
    }
    match abbr.as_str() {
        "v" | "vt" | "vi" => PosCat::Verb,
        "n" => PosCat::Noun,
        "adj" => PosCat::Adjective,
        "adv" => PosCat::Adverb,
        "num" => PosCat::Numeral,
        _ => PosCat::Other,
    }
}

/// The kind of head word a part of speech makes, preferring `CatalogSourceId` then English name or abbreviation.
fn head_kind(pos: &CatalogPos) -> Option<HeadKind> {
    match pos_cat_of(pos) {
        PosCat::Verb => Some(HeadKind::Verb),
        PosCat::Noun | PosCat::ProperNoun => Some(HeadKind::Noun),
        PosCat::Adjective => Some(HeadKind::Adjective),
        _ => None,
    }
}

fn lex_entry(
    entry: &CatalogEntry,
    parts_of_speech: &BTreeMap<String, CatalogPos>,
    representative: &BTreeMap<String, String>,
) -> LexEntry {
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
        heads: entry
            .msas
            .iter()
            .filter_map(|msa| {
                let pos = parts_of_speech.get(msa.part_of_speech.as_ref()?)?;
                Some((merged(&msa.id), head_kind(pos)?))
            })
            .collect(),
    }
}

/// Whether a writing system's tag is one of English.
pub fn is_english(tag: &str) -> bool {
    let language = tag.split('-').next().unwrap_or(tag);
    language.eq_ignore_ascii_case("en")
}

/// The gloss in `en`, else in another English writing system, else none.
fn english(gloss: &BTreeMap<String, String>) -> String {
    let exact = gloss.iter().find(|(ws, _)| ws.eq_ignore_ascii_case("en"));
    exact
        .or_else(|| gloss.iter().find(|(ws, _)| is_english(ws)))
        .map(|(_, text)| text.clone())
        .unwrap_or_default()
}

/// One entry that a piece can stand for.
#[derive(Debug)]
struct Held {
    id: String,
    senses: Vec<Sense>,
    /// The complex forms it is a component of, as indexes into `Lexicon::forms`.
    forms: Vec<usize>,
    heads: Vec<(String, HeadKind)>,
}

/// Entries by id, and the complex forms each entry is a component of.
#[derive(Debug, Default)]
pub struct Lexicon {
    /// In id order.
    entries: Vec<Held>,
    // A map of this type is one the catalog's reader has already built code for.
    msa_entry: BTreeMap<String, String>,
    pub(crate) forms: Vec<Form>,
    msa_sem_ops: BTreeMap<String, CompiledMsaSemantics>,
    msa_pos_cats: BTreeMap<String, PosCat>,
    msa_pos_transitions: BTreeMap<String, MsaPosTransition>,
    /// Keyed by `(surface_nfc, analysis_signature)`; `None` holds legacy surface-only fallback entries.
    wfi_glosses: BTreeMap<(String, Option<String>), Vec<String>>,
    exceptions: Exceptions,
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
        // The catalog's map is in id order, as `new` needs.
        let mut msa_sem_ops = BTreeMap::new();
        for entry in catalog.entries.values() {
            for msa in &entry.msas {
                if let Some(sem) = &msa.sem_ops {
                    let key = representative.get(&msa.id).unwrap_or(&msa.id);
                    msa_sem_ops
                        .entry(key.clone())
                        .or_insert_with(|| sem.clone());
                }
            }
        }
        let entries = catalog
            .entries
            .iter()
            .map(|(id, entry)| {
                let entry = lex_entry(entry, &catalog.parts_of_speech, representative);
                (id.clone(), entry)
            })
            .collect();
        let mut lexicon = Self::new(entries);
        lexicon.msa_sem_ops = msa_sem_ops;
        for entry in catalog.entries.values() {
            lexicon.populate_pos_metadata(&catalog.parts_of_speech, &entry.msas, representative);
        }
        let mut wfi_glosses: BTreeMap<(String, Option<String>), Vec<String>> = BTreeMap::new();
        for (word, glosses) in &catalog.wfi_glosses {
            let key: String = word.nfc().collect();
            let bucket = wfi_glosses.entry((key, None)).or_default();
            for gloss in glosses {
                if !bucket.contains(gloss) {
                    bucket.push(gloss.clone());
                }
            }
        }
        lexicon.wfi_glosses = wfi_glosses;
        lexicon.exceptions = Exceptions::from_catalog(catalog.word_forms.as_ref());
        Ok(lexicon)
    }

    /// Entries in id order make the index, and so every result, the same on each run.
    pub(crate) fn new(entries: Vec<(String, LexEntry)>) -> Self {
        let mut lexicon = Lexicon::default();
        let mut sense_owner: BTreeMap<String, String> = BTreeMap::new();
        let mut links = Vec::new();
        for (id, entry) in entries {
            for msa in entry.msas {
                lexicon.msa_entry.insert(msa, id.clone());
            }
            for sense in &entry.senses {
                sense_owner.insert(sense.id.clone(), id.clone());
            }
            if entry.senses.iter().any(|s| !s.gloss.is_empty()) {
                links.push((id.clone(), entry.complex_forms));
            }
            lexicon.entries.push(Held {
                id,
                senses: entry.senses,
                forms: Vec::new(),
                heads: entry.heads,
            });
        }
        for (id, complex_forms) in links {
            for link in complex_forms {
                let components: Option<Vec<Component>> = link
                    .iter()
                    .map(|target| -> Option<Component> {
                        if lexicon.held(target).is_some() {
                            return Some(Component {
                                entry: target.clone(),
                                msa: None,
                            });
                        }
                        let owner = sense_owner.get(target.as_str())?;
                        let senses = &lexicon.held(owner)?.senses;
                        let sense = senses.iter().rev().find(|s| &s.id == target)?;
                        Some(Component {
                            entry: owner.clone(),
                            msa: sense.msa.clone(),
                        })
                    })
                    .collect();
                // A link with an unknown target says nothing about which words it covers.
                let Some(components) = components.filter(|c| !c.is_empty()) else {
                    continue;
                };
                let at = lexicon.forms.len();
                for component in &components {
                    // Forms are numbered as they come, so this list stays ascending and without repeats.
                    if let Some(place) = lexicon.place(&component.entry) {
                        insert_new(&mut lexicon.entries[place].forms, at);
                    }
                }
                lexicon.forms.push(Form {
                    entry: id.clone(),
                    components,
                });
            }
        }
        lexicon
    }

    /// The word forms that the catalog stores for its glosses.
    pub fn exceptions(&self) -> &Exceptions {
        &self.exceptions
    }

    /// Human-approved surface-only fallback `WfiGloss` alternatives (NFC-normalized lookup), in deterministic order.
    pub fn wfi_glosses(&self, word: &str) -> &[String] {
        let key = (word.nfc().collect(), None);
        self.wfi_glosses.get(&key).map_or(&[], Vec::as_slice)
    }

    /// Human-approved `WfiGloss` alternatives bound to one `(surface_nfc, analysis_signature)` pair.
    pub fn wfi_glosses_for_analysis(&self, word: &str, analysis_signature: &str) -> &[String] {
        let key = (word.nfc().collect(), Some(analysis_signature.to_string()));
        self.wfi_glosses.get(&key).map_or(&[], Vec::as_slice)
    }

    /// Inserts surface-only fallback `WfiGloss` entries for unit tests that build a `Lexicon` without a catalog.
    #[cfg(test)]
    pub(crate) fn set_wfi_glosses(&mut self, word: String, glosses: Vec<String>) {
        let key: String = word.nfc().collect();
        self.wfi_glosses.insert((key, None), glosses);
    }

    /// Inserts per-analysis `WfiGloss` entries for unit tests verifying homograph isolation.
    #[cfg(test)]
    pub(crate) fn set_wfi_glosses_for_analysis(
        &mut self,
        word: String,
        analysis_signature: String,
        glosses: Vec<String>,
    ) {
        let key: String = word.nfc().collect();
        self.wfi_glosses
            .insert((key, Some(analysis_signature)), glosses);
    }

    /// The kind of head word `entry` is under `msa`.
    pub(crate) fn head_kind(&self, entry: &str, msa: &str) -> Option<HeadKind> {
        let heads = &self.held(entry)?.heads;
        heads.iter().find(|(m, _)| m == msa).map(|&(_, kind)| kind)
    }

    /// Normalized part-of-speech category for `entry` under `msa`.
    pub(crate) fn pos_cat(&self, entry: &str, msa: &str) -> Option<PosCat> {
        if let Some(&cat) = self.msa_pos_cats.get(msa) {
            return Some(cat);
        }
        self.head_kind(entry, msa).map(|k| match k {
            HeadKind::Verb => PosCat::Verb,
            HeadKind::Noun => PosCat::Noun,
            HeadKind::Adjective => PosCat::Adjective,
        })
    }

    /// Transition metadata read from `CatalogMsa.{from_part_of_speech, to_part_of_speech}`.
    pub(crate) fn msa_pos_transition(&self, msa: &str) -> MsaPosTransition {
        self.msa_pos_transitions
            .get(msa)
            .copied()
            .unwrap_or_default()
    }

    /// Populates `msa_pos_cats` and `msa_pos_transitions` from catalog POS and MSA metadata.
    pub(crate) fn populate_pos_metadata(
        &mut self,
        parts_of_speech: &BTreeMap<String, CatalogPos>,
        msas: &[CatalogMsa],
        representative: &BTreeMap<String, String>,
    ) {
        for msa in msas {
            let key = representative.get(&msa.id).unwrap_or(&msa.id);
            if let Some(pos_id) = &msa.part_of_speech {
                if let Some(pos) = parts_of_speech.get(pos_id) {
                    self.msa_pos_cats
                        .entry(key.clone())
                        .or_insert_with(|| pos_cat_of(pos));
                }
            }
            if msa.from_part_of_speech.is_some() || msa.to_part_of_speech.is_some() {
                let from = msa
                    .from_part_of_speech
                    .as_ref()
                    .and_then(|id| parts_of_speech.get(id))
                    .map(pos_cat_of);
                let to = msa
                    .to_part_of_speech
                    .as_ref()
                    .and_then(|id| parts_of_speech.get(id))
                    .map(pos_cat_of);
                self.msa_pos_transitions
                    .entry(key.clone())
                    .or_insert(MsaPosTransition { from, to });
            }
        }
    }

    /// Whether `entry` under `msa` is a proper noun.
    #[allow(dead_code)]
    pub(crate) fn is_proper_noun(&self, entry: &str, msa: &str) -> bool {
        self.pos_cat(entry, msa) == Some(PosCat::ProperNoun)
    }

    /// The compiled `SemOp` bundle for `msa`, when compiled into the catalog.
    pub(crate) fn msa_sem_ops(&self, msa: &str) -> Option<&CompiledMsaSemantics> {
        self.msa_sem_ops.get(msa)
    }

    /// Inserts compiled `SemOp` metadata for unit tests that build a `Lexicon` without a catalog.
    #[cfg(test)]
    pub(crate) fn set_msa_sem_ops(&mut self, msa: String, sem: CompiledMsaSemantics) {
        self.msa_sem_ops.insert(msa, sem);
    }

    fn place(&self, id: &str) -> Option<usize> {
        self.entries
            .binary_search_by(|held| held.id.as_str().cmp(id))
            .ok()
    }

    fn held(&self, id: &str) -> Option<&Held> {
        self.place(id).map(|at| &self.entries[at])
    }

    /// The entry a piece stands for: the one that owns its MSA, which for a variant is the main entry.
    pub(crate) fn entry_of<'a>(&'a self, entry: &'a str, msa: &str) -> &'a str {
        self.msa_entry.get(msa).map_or(entry, String::as_str)
    }

    pub(crate) fn forms_containing(&self, entry: &str) -> &[usize] {
        self.held(entry).map_or(&[], |held| held.forms.as_slice())
    }

    /// The glossed senses of `entry` under `msa`, or all its glossed senses when none names that MSA.
    pub(crate) fn senses(&self, entry: &str, msa: Option<&str>) -> Vec<&Sense> {
        let glossed = self
            .held(entry)
            .into_iter()
            .flat_map(|held| &held.senses)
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
        let named = || self.entries.iter().filter(|held| !held.forms.is_empty());
        let ids: usize = self
            .forms
            .iter()
            .map(|f| f.entry.len() + f.components.iter().map(|c| c.entry.len()).sum::<usize>())
            .sum::<usize>()
            + named().map(|held| held.id.len()).sum::<usize>();
        let listed: usize = named().map(|held| held.forms.len()).sum();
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

/// Canonical, collision-free signature of one analysis's written-order morpheme sequence.
pub fn analysis_signature(lexicon: &Lexicon, pieces: &[Piece]) -> String {
    let mut ordered: Vec<&Piece> = pieces.iter().collect();
    ordered.sort_by_key(|p| p.place);
    let mut out = String::new();
    for piece in ordered {
        let kind = match piece.kind {
            Kind::Stem => "s",
            Kind::Derivational => "d",
            Kind::Inflectional => "i",
            Kind::Unclassified => "u",
        };
        let nfc_root: Option<String> = piece.root.as_deref().map(|r| r.nfc().collect());
        let (owner_tag, owner_val) = match nfc_root.as_deref() {
            Some(root) => ("r", root),
            None => ("e", lexicon.entry_of(&piece.entry, &piece.msa)),
        };
        let (infl_present, infl_val) = match piece.infl_type.as_deref() {
            Some(infl) => (1u8, infl),
            None => (0u8, ""),
        };
        let _ = write!(
            out,
            "{kind}:{owner_tag}{}:{}:{}:{}:{infl_present}:{}:{}|",
            owner_val.len(),
            owner_val,
            piece.msa.len(),
            piece.msa,
            infl_val.len(),
            infl_val,
        );
    }
    out
}
