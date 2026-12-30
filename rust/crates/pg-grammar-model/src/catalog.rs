//! Display-only catalog metadata separable from pure runtime [`Grammar`] tables.
//!
//! `Morpher` reads only the phonological, morphological, and lexical rule tables on [`Grammar`].
//! Sense glosses and entry citation forms serve search, template, and UI display and are carried
//! separately in pack metadata without changing parse behavior or grammar identity hashes.

use std::collections::BTreeMap;

use pg_snapshot::MorphType;

use crate::model::{AllomorphId, Grammar};
use crate::sem_op::{CompiledMsaSemantics, SemCompileWarning, SemOp, SemOpSource, SemWarningCode};

/// Display-only part-of-speech abbreviation and name keyed by analysis writing system.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogPos {
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub abbr: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub name: BTreeMap<String, String>,
    /// FieldWorks `CmPossibility.CatalogSourceId`, absent when not stamped from a catalog.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub catalog_source_id: Option<String>,
}

/// Display-only allomorph metadata stored in [`CatalogEntry`].
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogAllomorph {
    pub id: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub forms: BTreeMap<String, String>,
    pub morph_type: MorphType,
}

/// Display-only sense metadata stored in [`CatalogEntry`].
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogSense {
    pub id: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub gloss: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub definition: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub msa_id: Option<String>,
}

/// MSA subclass tag exposed to lexicon consumers (`MoStemMsa` / `MoInflAffMsa` / `MoDerivAffMsa` / `MoUnclassifiedAffixMsa`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CatalogMsaKind {
    Stem,
    Inflectional,
    Derivational,
    Affix,
}

/// Display-only name and abbreviation stored in [`CatalogLexicon`] lookup tables.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogLabel {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub abbr: String,
}

/// Display-only MSA metadata stored in [`CatalogEntry`].
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogMsa {
    pub id: String,
    pub kind: CatalogMsaKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub part_of_speech: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_part_of_speech: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to_part_of_speech: Option<String>,
    /// Compiled `SemOp` bundle for affix MSAs; absent in packs compiled before Slice 3.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sem_ops: Option<CompiledMsaSemantics>,
    /// Explicit `MoStemMsa.InflectionClassRA` GUID, resolved via `CatalogLexicon::inflection_classes`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inflection_class: Option<String>,
    /// Index into `CatalogLexicon::feature_sets` for stem `MoStemMsa.MsFeaturesOA`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub feature_set: Option<u32>,
}

/// One complex-form link of an entry, by FieldWorks' `RefType`.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogComplexFormLink {
    /// In authored order; each id names an entry, or a sense, which stands for its entry with its MSA.
    pub components: Vec<String>,
}

/// Display-only entry metadata stored in [`CatalogLexicon`].
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogEntry {
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub citation_form: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub lexeme_form: BTreeMap<String, String>,
    pub morph_type: MorphType,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub homograph: Option<u32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allomorphs: Vec<CatalogAllomorph>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub senses: Vec<CatalogSense>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub msas: Vec<CatalogMsa>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub complex_form_links: Vec<CatalogComplexFormLink>,
    /// The entry's lexeme form is marked abstract, so the parser does not load it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_abstract: bool,
}

/// Multi-writing-system display-only lexicon catalog carried in `META` and never hashed into `grammarId`.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogLexicon {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_analysis_ws: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_vernacular_ws: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub parts_of_speech: BTreeMap<String, CatalogPos>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub entries: BTreeMap<String, CatalogEntry>,
    /// Complex-form links were kept, so an entry without any has none; false in packs made before they were.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub links_kept: bool,
    /// Absent when no gloss needs one, and in packs made before the forms were kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub word_forms: Option<CatalogWordForms>,
    /// Deterministic digest of the lexicon's translation-relevant inputs (glosses, complex-form
    /// links, parts of speech, MSA kinds/POS, compiled `SemOp`s, abstract flags, and word-form
    /// exceptions). Absent in packs made before it was computed. Never hashed into `grammarId`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub translation_revision: Option<String>,
    /// Version of the compiled `SemOp` IR stored on `CatalogMsa.sem_ops`. Absent in older packs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ir_schema_version: Option<u16>,
    /// Non-fatal warnings emitted while compiling `CatalogMsa.sem_ops`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sem_compile_warnings: Vec<SemCompileWarning>,
    /// Optional human-approved `WfiGloss` entries keyed by wordform surface form.
    /// Populated only when opted in at compile time (`include_wfi_glosses: true`).
    /// Never hashed into `grammarId`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub wfi_glosses: BTreeMap<String, Vec<String>>,
    /// Referenced inflection class display labels keyed by `MoInflClass.Guid`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub inflection_classes: BTreeMap<String, CatalogLabel>,
    /// Referenced morphosyntactic feature display labels keyed by feature definition GUID.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub feature_defs: BTreeMap<String, CatalogLabel>,
    /// Referenced morphosyntactic feature symbol display labels keyed by value symbol GUID.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub feature_values: BTreeMap<String, CatalogLabel>,
    /// Deduplicated stem feature structures referenced by `CatalogMsa::feature_set`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub feature_sets: Vec<pg_snapshot::FeatureStructure>,
}

/// Small deterministic 64-bit FNV-1a hasher with length-prefixed framing.
struct RevisionHasher(u64);

impl RevisionHasher {
    const OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0000_0100_0000_01b3;

    fn new(domain: &[u8]) -> Self {
        let mut h = Self(Self::OFFSET);
        h.bytes(domain);
        h
    }

    fn byte(&mut self, b: u8) {
        self.0 ^= u64::from(b);
        self.0 = self.0.wrapping_mul(Self::PRIME);
    }

    fn bytes(&mut self, data: &[u8]) {
        for b in (data.len() as u64).to_le_bytes() {
            self.byte(b);
        }
        for &b in data {
            self.byte(b);
        }
    }

    fn str(&mut self, s: &str) {
        self.bytes(s.as_bytes());
    }

    fn opt_str(&mut self, s: Option<&str>) {
        match s {
            Some(v) => {
                self.byte(1);
                self.str(v);
            }
            None => self.byte(0),
        }
    }

    fn map(&mut self, m: &BTreeMap<String, String>) {
        for b in (m.len() as u64).to_le_bytes() {
            self.byte(b);
        }
        for (k, v) in m {
            self.str(k);
            self.str(v);
        }
    }

    fn finish_hex(self) -> String {
        format!("{:016x}", self.0)
    }

    fn sem_op(&mut self, op: SemOp) {
        for b in op.code().to_le_bytes() {
            self.byte(b);
        }
        match op {
            SemOp::Person { role, value } => {
                self.byte(role as u8);
                self.byte(value as u8);
            }
            SemOp::Number { role, value } => {
                self.byte(role as u8);
                self.byte(value as u8);
            }
            SemOp::LooseNumber { value } => self.byte(value as u8),
            SemOp::Gender { role, value } => {
                self.byte(role as u8);
                self.byte(value as u8);
            }
            SemOp::Clusivity { role, value } => {
                self.byte(role as u8);
                self.byte(value as u8);
            }
            SemOp::LooseClusivity { value } => self.byte(value as u8),
            SemOp::Tense { value } => self.byte(value as u8),
            SemOp::Aspect { value } => self.byte(value as u8),
            SemOp::Mood { value } => self.byte(value as u8),
            SemOp::Negation | SemOp::Affirmative | SemOp::Question | SemOp::Inverse => {}
            SemOp::Voice { value } => self.byte(value as u8),
            SemOp::Definiteness { value } => self.byte(value as u8),
            SemOp::Case { value } => self.byte(value as u8),
            SemOp::Degree { value } => self.byte(value as u8),
            SemOp::ClauseLink { value } => self.byte(value as u8),
            SemOp::Deriv { value } => self.byte(value as u8),
            SemOp::Concord { kind } => self.byte(kind as u8),
        }
    }
}

impl CatalogLexicon {
    /// Looks up the compiled `SemOp` bundle for an MSA by id.
    pub fn msa_sem_ops(&self, msa_id: &str) -> Option<&CompiledMsaSemantics> {
        self.entries
            .values()
            .flat_map(|e| &e.msas)
            .find(|m| m.id == msa_id)
            .and_then(|m| m.sem_ops.as_ref())
    }

    /// Reverse lookup (Morph-LM Hook 5): returns all MSA ids whose compiled `SemOp` bundle
    /// contains `op` in any alternative, in deterministic entry/MSA order.
    pub fn msas_with_sem_op(&self, op: &SemOp) -> Vec<&str> {
        self.entries
            .values()
            .flat_map(|e| &e.msas)
            .filter(|m| {
                m.sem_ops
                    .as_ref()
                    .is_some_and(|sem| sem.alternatives.iter().any(|alt| alt.contains(op)))
            })
            .map(|m| m.id.as_str())
            .collect()
    }

    /// Computes a deterministic revision hash over the lexicon's translation-relevant inputs.
    ///
    /// Changing a gloss, complex-form link, POS label/`CatalogSourceId`, entry/allomorph morph
    /// type, MSA kind/POS, compiled `SemOp` bundle, abstract flag, or word-form exception changes
    /// this revision without affecting `grammarId`.
    pub fn compute_translation_revision(&self) -> String {
        let mut h = RevisionHasher::new(b"pangloss.translation-revision.v1");
        h.byte(u8::from(self.links_kept));
        match self.ir_schema_version {
            Some(v) => {
                h.byte(1);
                for b in v.to_le_bytes() {
                    h.byte(b);
                }
            }
            None => h.byte(0),
        }
        for b in (self.parts_of_speech.len() as u64).to_le_bytes() {
            h.byte(b);
        }
        for (id, pos) in &self.parts_of_speech {
            h.str(id);
            h.map(&pos.abbr);
            h.map(&pos.name);
            h.opt_str(pos.catalog_source_id.as_deref());
        }
        for b in (self.entries.len() as u64).to_le_bytes() {
            h.byte(b);
        }
        for (id, entry) in &self.entries {
            h.str(id);
            h.byte(u8::from(entry.is_abstract));
            h.byte(morph_type_tag(entry.morph_type));
            for b in (entry.allomorphs.len() as u64).to_le_bytes() {
                h.byte(b);
            }
            for allomorph in &entry.allomorphs {
                h.str(&allomorph.id);
                h.byte(morph_type_tag(allomorph.morph_type));
            }
            for b in (entry.msas.len() as u64).to_le_bytes() {
                h.byte(b);
            }
            for msa in &entry.msas {
                h.str(&msa.id);
                h.byte(match msa.kind {
                    CatalogMsaKind::Stem => 0,
                    CatalogMsaKind::Inflectional => 1,
                    CatalogMsaKind::Derivational => 2,
                    CatalogMsaKind::Affix => 3,
                });
                h.opt_str(msa.part_of_speech.as_deref());
                h.opt_str(msa.from_part_of_speech.as_deref());
                h.opt_str(msa.to_part_of_speech.as_deref());
                match &msa.sem_ops {
                    Some(sem) => {
                        h.byte(1);
                        h.byte(match sem.source {
                            SemOpSource::FwCatalogId => 0,
                            SemOpSource::FwSlot => 1,
                            SemOpSource::StdTag => 2,
                            SemOpSource::OverrideMap => 3,
                            SemOpSource::Unmapped => 4,
                        });
                        h.byte(u8::from(sem.ambiguous));
                        h.byte(match sem.unmapped_reason {
                            None => 0,
                            Some(SemWarningCode::UnmappedTag) => 1,
                            Some(SemWarningCode::UnknownCatalogId) => 2,
                            Some(SemWarningCode::UnknownFeature) => 3,
                            Some(SemWarningCode::UnknownSlot) => 4,
                            Some(SemWarningCode::MissingFwGloss) => 5,
                            Some(SemWarningCode::AmbiguousTag) => 6,
                            Some(SemWarningCode::UnsupportedDerivation) => 7,
                        });
                        for b in (sem.alternatives.len() as u64).to_le_bytes() {
                            h.byte(b);
                        }
                        for alt in &sem.alternatives {
                            for b in (alt.len() as u64).to_le_bytes() {
                                h.byte(b);
                            }
                            for op in alt {
                                h.sem_op(*op);
                            }
                        }
                    }
                    None => h.byte(0),
                }
            }
            for b in (entry.senses.len() as u64).to_le_bytes() {
                h.byte(b);
            }
            for sense in &entry.senses {
                h.str(&sense.id);
                h.opt_str(sense.msa_id.as_deref());
                h.map(&sense.gloss);
            }
            for b in (entry.complex_form_links.len() as u64).to_le_bytes() {
                h.byte(b);
            }
            for link in &entry.complex_form_links {
                for b in (link.components.len() as u64).to_le_bytes() {
                    h.byte(b);
                }
                for component in &link.components {
                    h.str(component);
                }
            }
        }
        match &self.word_forms {
            Some(wf) => {
                h.byte(1);
                h.str(&wf.version);
                h.str(&wf.source);
                h.str(&wf.licence);
                for b in (wf.rows.len() as u64).to_le_bytes() {
                    h.byte(b);
                }
                for row in &wf.rows {
                    for b in (row.len() as u64).to_le_bytes() {
                        h.byte(b);
                    }
                    for col in row {
                        h.str(col);
                    }
                }
            }
            None => h.byte(0),
        }
        // Fold `WfiGloss` entries only when non-empty so opt-out catalogs keep their digest.
        if !self.wfi_glosses.is_empty() {
            h.byte(1);
            for b in (self.wfi_glosses.len() as u64).to_le_bytes() {
                h.byte(b);
            }
            for (wordform, glosses) in &self.wfi_glosses {
                h.str(wordform);
                for b in (glosses.len() as u64).to_le_bytes() {
                    h.byte(b);
                }
                for gloss in glosses {
                    h.str(gloss);
                }
            }
        }
        h.finish_hex()
    }
}

/// The word forms of this lexicon's glosses that the spelling rules get wrong, copied from the
/// compiler's table, with that table's version, source and licence.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogWordForms {
    pub version: String,
    pub source: String,
    pub licence: String,
    /// Each row is language, word, form (`pl`, `3sg`, `past`, `pp`, `ing`, `cmp`, `sup`) and value.
    pub rows: Vec<Vec<String>>,
}

fn morph_type_tag(mt: MorphType) -> u8 {
    match mt {
        MorphType::Stem => 0,
        MorphType::BoundStem => 1,
        MorphType::Root => 2,
        MorphType::BoundRoot => 3,
        MorphType::Prefix => 4,
        MorphType::Suffix => 5,
        MorphType::Infix => 6,
        MorphType::Circumfix => 7,
        MorphType::Proclitic => 8,
        MorphType::Enclitic => 9,
        MorphType::Clitic => 10,
        MorphType::Particle => 11,
        MorphType::Phrase => 12,
        MorphType::DiscontigPhrase => 13,
        MorphType::PrefixingInterfix => 14,
        MorphType::InfixingInterfix => 15,
        MorphType::SuffixingInterfix => 16,
        MorphType::Simulfix => 17,
        MorphType::Suprafix => 18,
    }
}

/// Picks `preferred` (exact, then ASCII case-insensitive), else the first entry in `map`.
pub fn best_ws_value<'a>(
    map: &'a BTreeMap<String, String>,
    preferred: Option<&str>,
) -> Option<(&'a str, &'a str)> {
    if let Some(pref) = preferred.map(str::trim).filter(|s| !s.is_empty()) {
        if let Some((k, v)) = map.get_key_value(pref) {
            return Some((k.as_str(), v.as_str()));
        }
        if let Some((k, v)) = map.iter().find(|(k, _)| k.eq_ignore_ascii_case(pref)) {
            return Some((k.as_str(), v.as_str()));
        }
    }
    map.iter().next().map(|(k, v)| (k.as_str(), v.as_str()))
}

/// Canonical FieldWorks `MoMorphType` name label (lowercase English).
pub fn label_for_morph_type(mt: MorphType) -> &'static str {
    match mt {
        MorphType::Stem => "stem",
        MorphType::BoundStem => "bound stem",
        MorphType::Root => "root",
        MorphType::BoundRoot => "bound root",
        MorphType::Prefix => "prefix",
        MorphType::Suffix => "suffix",
        MorphType::Infix => "infix",
        MorphType::Circumfix => "circumfix",
        MorphType::Proclitic => "proclitic",
        MorphType::Enclitic => "enclitic",
        MorphType::Clitic => "clitic",
        MorphType::Particle => "particle",
        MorphType::Phrase => "phrase",
        MorphType::DiscontigPhrase => "discontiguous phrase",
        MorphType::PrefixingInterfix => "prefixing interfix",
        MorphType::InfixingInterfix => "infixing interfix",
        MorphType::SuffixingInterfix => "suffixing interfix",
        MorphType::Simulfix => "simulfix",
        MorphType::Suprafix => "suprafix",
    }
}

/// Canonical FieldWorks `MoMorphType` `(prefix, postfix)` display markers.
pub fn markers_for_morph_type(mt: MorphType) -> (Option<&'static str>, Option<&'static str>) {
    match mt {
        MorphType::BoundStem | MorphType::BoundRoot => (Some("*"), None),
        MorphType::Prefix | MorphType::PrefixingInterfix => (None, Some("-")),
        MorphType::Suffix | MorphType::SuffixingInterfix => (Some("-"), None),
        MorphType::Infix | MorphType::InfixingInterfix => (Some("-"), Some("-")),
        MorphType::Proclitic => (None, Some("=")),
        MorphType::Enclitic => (Some("="), None),
        MorphType::Simulfix => (Some("="), Some("=")),
        MorphType::Suprafix => (Some("~"), Some("~")),
        MorphType::Stem
        | MorphType::Root
        | MorphType::Circumfix
        | MorphType::Clitic
        | MorphType::Particle
        | MorphType::Phrase
        | MorphType::DiscontigPhrase => (None, None),
    }
}

/// Owned display-only metadata extracted from or applied to a [`Grammar`].
///
/// Keeps display maps behind one explicit seam shared by pack serialization and display surfaces
/// without altering runtime JSON layouts.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct GrammarCatalog {
    /// Non-empty authored gloss per sense GUID in the default analysis writing system.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub sense_glosses: BTreeMap<String, String>,
    /// Non-empty authored citation form per entry GUID in the default vernacular writing system.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub entry_citation_forms: BTreeMap<String, String>,
    /// Optional multi-WS display catalog for `lexiconSearch` and `lexiconEntry`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lexicon_catalog: Option<CatalogLexicon>,
}

impl GrammarCatalog {
    pub fn new(
        sense_glosses: BTreeMap<String, String>,
        entry_citation_forms: BTreeMap<String, String>,
    ) -> Self {
        Self {
            sense_glosses,
            entry_citation_forms,
            lexicon_catalog: None,
        }
    }

    /// Attaches a multi-WS [`CatalogLexicon`] to this catalog.
    pub fn with_lexicon_catalog(mut self, lexicon_catalog: Option<CatalogLexicon>) -> Self {
        self.lexicon_catalog = lexicon_catalog;
        self
    }

    /// Clones display-only catalog maps out of `grammar` without mutating it.
    pub fn from_grammar(grammar: &Grammar) -> Self {
        Self {
            sense_glosses: grammar.sense_glosses.clone(),
            entry_citation_forms: grammar.entry_citation_forms.clone(),
            lexicon_catalog: grammar.lexicon_catalog.clone(),
        }
    }

    /// Moves display-only catalog maps out of `grammar`, leaving all maps empty/`None` on `grammar`.
    pub fn take_from_grammar(grammar: &mut Grammar) -> Self {
        Self {
            sense_glosses: std::mem::take(&mut grammar.sense_glosses),
            entry_citation_forms: std::mem::take(&mut grammar.entry_citation_forms),
            lexicon_catalog: grammar.lexicon_catalog.take(),
        }
    }

    /// Copies these catalog maps onto `grammar`.
    pub fn apply_to_grammar(&self, grammar: &mut Grammar) {
        grammar.sense_glosses.clone_from(&self.sense_glosses);
        grammar
            .entry_citation_forms
            .clone_from(&self.entry_citation_forms);
        grammar.lexicon_catalog.clone_from(&self.lexicon_catalog);
    }

    /// Moves these catalog maps onto `grammar` without cloning.
    pub fn into_grammar(self, grammar: &mut Grammar) {
        grammar.sense_glosses = self.sense_glosses;
        grammar.entry_citation_forms = self.entry_citation_forms;
        grammar.lexicon_catalog = self.lexicon_catalog;
    }

    pub fn is_empty(&self) -> bool {
        self.sense_glosses.is_empty()
            && self.entry_citation_forms.is_empty()
            && self.lexicon_catalog.is_none()
    }

    /// Authored gloss for `sense_guid`, if present.
    pub fn sense_gloss(&self, sense_guid: &str) -> Option<&str> {
        self.sense_glosses.get(sense_guid).map(String::as_str)
    }

    /// Authored citation form for `entry_guid`, if present.
    pub fn entry_citation_form(&self, entry_guid: &str) -> Option<&str> {
        self.entry_citation_forms
            .get(entry_guid)
            .map(String::as_str)
    }

    /// Display-only `(abbreviation, description)` for `pos_id` stored on `grammar.syn_features`.
    pub fn pos_display<'a>(
        grammar: &'a Grammar,
        pos_id: &str,
    ) -> (Option<&'a str>, Option<&'a str>) {
        grammar.syn_features.pos_display(pos_id)
    }

    /// Authored form text slots aligned with `allomorph_id` stored on `grammar.allomorph_sources`.
    pub fn allomorph_form_texts(grammar: &Grammar, allomorph_id: AllomorphId) -> &[Option<String>] {
        grammar
            .allomorph_sources
            .get(allomorph_id.0 as usize)
            .map_or(&[], |source| source.form_texts.as_slice())
    }
}

impl Grammar {
    /// Clones this grammar's display-only catalog metadata into a standalone [`GrammarCatalog`].
    pub fn catalog(&self) -> GrammarCatalog {
        GrammarCatalog::from_grammar(self)
    }

    /// Authored gloss for `sense_guid`, if present.
    pub fn sense_gloss(&self, sense_guid: &str) -> Option<&str> {
        self.sense_glosses.get(sense_guid).map(String::as_str)
    }

    /// Authored citation form for `entry_guid`, if present.
    pub fn entry_citation_form(&self, entry_guid: &str) -> Option<&str> {
        self.entry_citation_forms
            .get(entry_guid)
            .map(String::as_str)
    }

    /// Multi-WS display catalog entry for `entry_guid`, if present.
    pub fn catalog_entry(&self, entry_guid: &str) -> Option<&CatalogEntry> {
        self.lexicon_catalog.as_ref()?.entries.get(entry_guid)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};

    use super::*;
    use crate::model::{AllomorphSource, PosDisplayInfo, SourceMorphPlacement, SynFeatureSystem};

    fn empty_grammar() -> Grammar {
        Grammar {
            name: None,
            phon_features: Default::default(),
            char_tables: vec![],
            syn_features: SynFeatureSystem::new(vec![], pg_featstruct::FeatId(0), None, None),
            fs_interner: Default::default(),
            mpr_names: vec![],
            mpr_features: vec![],
            mpr_groups: vec![],
            stem_names: vec![],
            families: vec![],
            natural_classes: vec![],
            morphemes: vec![],
            allomorph_owners: vec![],
            allomorph_sources: vec![],
            prules: vec![],
            skipped_prules: vec![],
            skipped_class_members: vec![],
            skipped_pattern_nodes: vec![],
            skipped_allomorph_parts: vec![],
            mrules: vec![],
            templates: vec![],
            entries: vec![],
            strata: vec![],
            deletion_reapplications: 0,
            max_stem_count: 2,
            always_enforce_final_templates: false,
            merge_equivalent_analyses: true,
            representative_msas: BTreeMap::new(),
            sense_msas: BTreeMap::new(),
            sense_glosses: BTreeMap::new(),
            entry_citation_forms: BTreeMap::new(),
            lexicon_catalog: None,
            guess_roots: false,
            rejected_kinds: BTreeSet::new(),
            unplaced_environments: BTreeSet::new(),
            class_names_collide: false,
        }
    }

    #[test]
    fn round_trips_catalog_without_losing_entries_or_mutating_grammar_on_extract() {
        let mut grammar = empty_grammar();
        grammar
            .sense_glosses
            .insert("sense-1".to_string(), "gloss-a".to_string());
        grammar
            .entry_citation_forms
            .insert("entry-1".to_string(), "cite-a".to_string());

        let snapshot = grammar.catalog();
        assert!(!snapshot.is_empty());
        assert_eq!(snapshot.sense_gloss("sense-1"), Some("gloss-a"));
        assert_eq!(snapshot.entry_citation_form("entry-1"), Some("cite-a"));
        assert_eq!(grammar.sense_gloss("sense-1"), Some("gloss-a"));
        assert_eq!(grammar.entry_citation_form("entry-1"), Some("cite-a"));

        let taken = GrammarCatalog::take_from_grammar(&mut grammar);
        assert_eq!(taken, snapshot);
        assert!(grammar.catalog().is_empty());
        assert_eq!(grammar.sense_gloss("sense-1"), None);
        assert_eq!(grammar.entry_citation_form("entry-1"), None);

        taken.apply_to_grammar(&mut grammar);
        assert_eq!(grammar.sense_gloss("sense-1"), Some("gloss-a"));
        assert_eq!(grammar.entry_citation_form("entry-1"), Some("cite-a"));

        let mut target = empty_grammar();
        taken.into_grammar(&mut target);
        assert_eq!(target.sense_gloss("sense-1"), Some("gloss-a"));
        assert_eq!(target.entry_citation_form("entry-1"), Some("cite-a"));
    }

    #[test]
    fn exposes_pos_display_and_allomorph_form_texts_through_catalog_helpers() {
        let mut grammar = empty_grammar();
        grammar.syn_features.set_pos_display(vec![PosDisplayInfo {
            xml_id: "pos-1".to_string(),
            abbreviation: Some("n.".to_string()),
            description: Some("noun category".to_string()),
        }]);
        grammar.allomorph_sources.push(AllomorphSource {
            form_guids: vec![Some("form-1".to_string())],
            form_texts: vec![Some("-x".to_string())],
            omitted: false,
            placement: SourceMorphPlacement::Append,
        });

        assert_eq!(
            GrammarCatalog::pos_display(&grammar, "pos-1"),
            (Some("n."), Some("noun category"))
        );
        assert_eq!(
            GrammarCatalog::pos_display(&grammar, "missing"),
            (None, None)
        );
        assert_eq!(
            GrammarCatalog::allomorph_form_texts(&grammar, AllomorphId(0)),
            &[Some("-x".to_string())]
        );
        assert!(GrammarCatalog::allomorph_form_texts(&grammar, AllomorphId(9)).is_empty());
    }
}
