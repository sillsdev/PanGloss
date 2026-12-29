//! `translation` on `parse`: each analysis turned into `pg-translate`'s pieces, and its readings on the wire.

use std::collections::HashMap;

use pg_grammar::catalog::{CatalogEntry, CatalogLexicon, CatalogMsaKind};
use pg_grammar::model::Grammar;
use pg_parse::parse_morph::ParseMorphOccurrence;
use pg_parse::{project_parse_analysis, project_parse_analysis_occurrences, WordAnalysis};
use pg_snapshot::MorphType;
use pg_translate::{Kind, Lexicon, Piece, Position, Unavailable};
use serde::Serialize;

/// The most that word translation needs of one grammar, built on first use and kept with it.
#[derive(Debug)]
pub(crate) struct Translator {
    lexicon: Lexicon,
    /// What an MSA's morpheme does in a word.
    kinds: HashMap<String, Kind>,
}

impl Translator {
    pub(crate) fn of(grammar: &Grammar) -> Result<Self, Unavailable> {
        let catalog = grammar.lexicon_catalog.as_ref();
        let lexicon = Lexicon::from_catalog(catalog, &grammar.representative_msas)?;
        let kinds = catalog
            .into_iter()
            .flat_map(|c| c.entries.values())
            .flat_map(|entry| &entry.msas)
            .map(|msa| {
                let kind = match msa.kind {
                    CatalogMsaKind::Stem => Kind::Stem,
                    CatalogMsaKind::Inflectional => Kind::Inflectional,
                    CatalogMsaKind::Derivational | CatalogMsaKind::Affix => Kind::Derivational,
                };
                (msa.id.clone(), kind)
            })
            .collect();
        Ok(Self { lexicon, kinds })
    }

    /// The pieces of one analysis, one per morph occurrence: `morphs` names a repeated form once.
    fn pieces(&self, grammar: &Grammar, analysis: &WordAnalysis) -> Vec<Piece> {
        let catalog = grammar.lexicon_catalog.as_ref();
        project_parse_analysis_occurrences(analysis, grammar)
            .unwrap_or_default()
            .into_iter()
            .enumerate()
            .map(|(place, occurrence)| {
                let supplied = occurrence.supplied_entry.as_deref();
                let gloss = supplied.and_then(|id| supplied_gloss(analysis, id));
                let mut piece = self.piece(grammar, catalog, place, occurrence);
                piece.gloss = gloss.or(piece.gloss);
                piece
            })
            .collect()
    }

    fn piece(
        &self,
        grammar: &Grammar,
        catalog: Option<&CatalogLexicon>,
        place: usize,
        occurrence: ParseMorphOccurrence,
    ) -> Piece {
        // A guessed or supplied root has no entry of the project's, whatever its pattern names.
        let added = occurrence.guessed_string.is_some() || occurrence.supplied_entry.is_some();
        let entry = occurrence.entry.filter(|_| !added).unwrap_or_default();
        let msa = occurrence.msa.filter(|_| !added).unwrap_or_default();
        // A variant's occurrence names the variant entry and the main entry's MSA.
        let kind = self.kinds.get(&msa).copied().unwrap_or(Kind::Stem);
        let position = catalog
            .and_then(|c| c.entries.get(&entry))
            .and_then(|e| position(e, occurrence.form.as_deref()));
        let gloss = occurrence
            .infl_type
            .as_deref()
            .and_then(|infl| irregular_gloss(grammar, &entry, &msa, infl));
        Piece {
            entry,
            msa,
            infl_type: occurrence.infl_type,
            kind,
            position,
            place,
            gloss,
        }
    }

    /// The readings of a parse; `analyses` indexes count the readings that `parse` lists.
    pub(crate) fn translate(
        &self,
        grammar: &Grammar,
        structured: &[WordAnalysis],
    ) -> pg_translate::Translation {
        let analyses: Vec<Vec<Piece>> = structured
            .iter()
            .filter(|a| project_parse_analysis(a, grammar).is_ok())
            .map(|a| self.pieces(grammar, a))
            .collect();
        pg_translate::translate(&self.lexicon, &analyses)
    }
}

/// The gloss a root was supplied with at run time, when it has one.
fn supplied_gloss(analysis: &WordAnalysis, entry: &str) -> Option<String> {
    let mut roots = analysis.morpheme_roots.iter().flatten();
    let root = roots.find(|r| r.entry_id == entry)?;
    Some(root.gloss.clone()).filter(|g| !g.is_empty())
}

/// The side an affix is written on, by the morph type of the form that was used.
fn position(entry: &CatalogEntry, form: Option<&str>) -> Option<Position> {
    // One half of a circumfix says nothing about the whole.
    if entry.morph_type == MorphType::Circumfix {
        return None;
    }
    let used = entry
        .allomorphs
        .iter()
        .find(|a| Some(a.id.as_str()) == form);
    match used.map_or(entry.morph_type, |a| a.morph_type) {
        MorphType::Prefix | MorphType::PrefixingInterfix => Some(Position::Prefix),
        MorphType::Suffix | MorphType::SuffixingInterfix => Some(Position::Suffix),
        _ => None,
    }
}

/// The gloss of an irregular form, which carries what its inflection type adds to the main entry's.
fn irregular_gloss(grammar: &Grammar, entry: &str, msa: &str, infl_type: &str) -> Option<String> {
    grammar
        .morphemes
        .iter()
        .find(|m| {
            m.source_infl_type_guid.as_deref() == Some(infl_type)
                && m.owner.as_ref().is_some_and(|o| o.entry_guid == entry)
                && m.source_msa_guid
                    .as_deref()
                    .is_some_and(|raw| grammar.representative_msa(raw) == msa)
        })
        .and_then(|m| m.gloss.clone())
}

/// Whether the word could be translated from this grammar and this parse.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum TranslationStatus {
    Ok,
    /// A limit stopped the parse, so a reading may be missing.
    Partial,
    Unavailable,
}

/// The `translation` member of a `parse` answer.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct TranslationAnswer {
    pub status: TranslationStatus,
    /// Why there is no translation; present when `status` is `unavailable`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// Best first; readings with the same text are one row.
    pub readings: Vec<TranslationReading>,
    /// There were more rows than the limit of 32.
    pub truncated: bool,
}

impl TranslationAnswer {
    pub(crate) fn unavailable(why: Unavailable) -> Self {
        Self {
            status: TranslationStatus::Unavailable,
            reason: Some(why.reason().to_string()),
            readings: Vec::new(),
            truncated: false,
        }
    }

    pub(crate) fn of(translation: pg_translate::Translation, stopped: bool) -> Self {
        Self {
            status: if stopped {
                TranslationStatus::Partial
            } else {
                TranslationStatus::Ok
            },
            reason: None,
            readings: translation.readings.into_iter().map(Into::into).collect(),
            truncated: translation.truncated,
        }
    }
}

/// Where a reading's text comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum TranslationSource {
    /// A lexicon entry's sense.
    Entry,
    /// The pieces' glosses joined by hyphens.
    Literal,
}

/// Why a reading's text is in doubt.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum TranslationDoubt {
    Literal,
    NotSaid,
    Tie,
    AffixOrder,
    IrregularForm,
}

/// Why a piece is missing from the text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum TranslationMissing {
    NotComposed,
    NoGloss,
}

/// Why a piece was left out on purpose.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum TranslationDrop {
    Repeated,
}

/// A piece the text does not say.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct TranslationNotSaid {
    /// Its index in the analysis's `morphOccurrences`.
    pub piece: usize,
    pub why: TranslationMissing,
}

/// A piece left out on purpose.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct TranslationDropped {
    /// Its index in the analysis's `morphOccurrences`.
    pub piece: usize,
    pub why: TranslationDrop,
}

/// What one analysis of a row leaves in doubt or out.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct TranslationMarks {
    pub analysis: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub uncertain: Vec<TranslationDoubt>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub not_said: Vec<TranslationNotSaid>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dropped: Vec<TranslationDropped>,
}

/// One row: a text, where it comes from and what it leaves open.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct TranslationReading {
    pub text: String,
    pub source: TranslationSource,
    /// Indexes into `analyses`.
    pub analyses: Vec<usize>,
    pub senses: Vec<String>,
    /// Empty when one analysis leaves no doubt.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub uncertain: Vec<TranslationDoubt>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub not_said: Vec<TranslationNotSaid>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dropped: Vec<TranslationDropped>,
    /// Each analysis's marks, only when they differ; `notSaid` and `dropped` above are then absent.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub per_analysis: Vec<TranslationMarks>,
}

fn doubts(from: Vec<pg_translate::Uncertain>) -> Vec<TranslationDoubt> {
    use pg_translate::Uncertain;
    from.into_iter()
        .map(|u| match u {
            Uncertain::Literal => TranslationDoubt::Literal,
            Uncertain::NotSaid => TranslationDoubt::NotSaid,
            Uncertain::Tie => TranslationDoubt::Tie,
            Uncertain::AffixOrder => TranslationDoubt::AffixOrder,
            Uncertain::IrregularForm => TranslationDoubt::IrregularForm,
        })
        .collect()
}

fn missing(from: Vec<pg_translate::NotSaid>) -> Vec<TranslationNotSaid> {
    use pg_translate::Why;
    from.into_iter()
        .map(|n| TranslationNotSaid {
            piece: n.piece,
            why: match n.why {
                Why::NotComposed => TranslationMissing::NotComposed,
                Why::NoGloss => TranslationMissing::NoGloss,
            },
        })
        .collect()
}

fn dropped(from: Vec<pg_translate::Dropped>) -> Vec<TranslationDropped> {
    use pg_translate::DropReason;
    from.into_iter()
        .map(|d| TranslationDropped {
            piece: d.piece,
            why: match d.why {
                DropReason::Repeated => TranslationDrop::Repeated,
            },
        })
        .collect()
}

impl From<pg_translate::Reading> for TranslationReading {
    fn from(reading: pg_translate::Reading) -> Self {
        Self {
            text: reading.text,
            source: match reading.source {
                pg_translate::Source::Entry => TranslationSource::Entry,
                pg_translate::Source::Literal => TranslationSource::Literal,
            },
            analyses: reading.analyses,
            senses: reading.senses,
            uncertain: doubts(reading.uncertain),
            not_said: missing(reading.not_said),
            dropped: dropped(reading.dropped),
            per_analysis: reading
                .per_analysis
                .into_iter()
                .map(|m| TranslationMarks {
                    analysis: m.analysis,
                    uncertain: doubts(m.uncertain),
                    not_said: missing(m.not_said),
                    dropped: dropped(m.dropped),
                })
                .collect(),
        }
    }
}
