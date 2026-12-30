//! `translation` on `parse`: each analysis turned into `pg-translate`'s pieces, and its readings on the wire.

use std::collections::HashMap;

use pg_grammar::catalog::{CatalogEntry, CatalogLexicon, CatalogMsaKind};
use pg_grammar::model::Grammar;
use pg_parse::parse_morph::ParseMorphOccurrence;
use pg_parse::{project_parse_analysis_with_occurrences, WordAnalysis};
use pg_snapshot::MorphType;
use pg_translate::{is_english, Kind, Lexicon, Piece, Position, Unavailable};
use serde::{Deserialize, Serialize};

/// Requested translation mode on `parse`: `false`, `true`, `"explain"`, or native-only `"ir"`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum TranslationMode {
    #[default]
    Off,
    Basic,
    Explain,
    Ir,
}

impl TranslationMode {
    pub fn is_enabled(self) -> bool {
        self != Self::Off
    }

    pub(crate) fn to_translate(self) -> pg_translate::TranslateMode {
        match self {
            Self::Off | Self::Basic => pg_translate::TranslateMode::Basic,
            Self::Explain => pg_translate::TranslateMode::Explain,
            Self::Ir => pg_translate::TranslateMode::Ir,
        }
    }
}

impl<'de> Deserialize<'de> for TranslationMode {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Visitor;
        impl serde::de::Visitor<'_> for Visitor {
            type Value = TranslationMode;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a boolean, \"explain\", or \"ir\"")
            }
            fn visit_bool<E>(self, v: bool) -> Result<Self::Value, E> {
                Ok(if v {
                    TranslationMode::Basic
                } else {
                    TranslationMode::Off
                })
            }
            fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<Self::Value, E> {
                match v {
                    "explain" => Ok(TranslationMode::Explain),
                    "ir" => Ok(TranslationMode::Ir),
                    other => Err(E::invalid_value(serde::de::Unexpected::Str(other), &self)),
                }
            }
        }
        deserializer.deserialize_any(Visitor)
    }
}

#[cfg(feature = "schema")]
impl schemars::JsonSchema for TranslationMode {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        std::borrow::Cow::Borrowed("TranslationMode")
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "anyOf": [
                {"type": "boolean"},
                {"type": "string", "enum": ["explain", "ir"]}
            ],
            "default": false
        })
    }
}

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
                    CatalogMsaKind::Derivational => Kind::Derivational,
                    CatalogMsaKind::Affix => Kind::Unclassified,
                };
                (msa.id.clone(), kind)
            })
            .collect();
        Ok(Self { lexicon, kinds })
    }

    /// The pieces of one analysis, one per morph occurrence: `morphs` names a repeated form once.
    fn pieces(
        &self,
        grammar: &Grammar,
        analysis: &WordAnalysis,
        occurrences: Vec<ParseMorphOccurrence>,
        english: bool,
    ) -> Vec<Piece> {
        let catalog = grammar.lexicon_catalog.as_ref();
        occurrences
            .into_iter()
            .enumerate()
            .map(|(place, occurrence)| {
                // Text in another language is not the word's meaning in English.
                let supplied = occurrence.supplied_entry.as_deref().filter(|_| english);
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
        let supplied = occurrence.supplied_entry.map(|id| format!("supplied:{id}"));
        let guessed = occurrence
            .guessed_string
            .map(|text| format!("guessed:{text}"));
        let root = supplied.or(guessed);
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
            root,
        }
    }

    /// The readings of a parse; `analyses` indexes count the readings that `parse` lists.
    /// `gloss_language` is that of the supplied roots' glosses.
    pub(crate) fn translate(
        &self,
        grammar: &Grammar,
        word: &str,
        structured: &[WordAnalysis],
        gloss_language: Option<&str>,
        mode: TranslationMode,
        include_wfi_glosses: bool,
    ) -> pg_translate::Translation {
        let english = gloss_language.is_some_and(is_english);
        let analyses: Vec<Vec<Piece>> = structured
            .iter()
            .filter_map(|a| {
                // Single-pass projection matches `project_structured_readings(..., true)` so failed occurrence projections never shift indices.
                let (_, occurrences) = project_parse_analysis_with_occurrences(a, grammar).ok()?;
                Some(self.pieces(grammar, a, occurrences, english))
            })
            .collect();
        pg_translate::translate_word(
            &self.lexicon,
            word,
            &analyses,
            mode.to_translate(),
            include_wfi_glosses,
        )
    }

    /// Same as [`Self::translate`], reusing `(structured_index, occurrences)` already projected for `parse`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn translate_projected(
        &self,
        grammar: &Grammar,
        word: &str,
        structured: &[WordAnalysis],
        projected: Vec<(usize, Vec<ParseMorphOccurrence>)>,
        gloss_language: Option<&str>,
        mode: TranslationMode,
        include_wfi_glosses: bool,
    ) -> pg_translate::Translation {
        let english = gloss_language.is_some_and(is_english);
        let analyses: Vec<Vec<Piece>> = projected
            .into_iter()
            .filter_map(|(idx, occurrences)| {
                let a = structured.get(idx)?;
                Some(self.pieces(grammar, a, occurrences, english))
            })
            .collect();
        pg_translate::translate_word(
            &self.lexicon,
            word,
            &analyses,
            mode.to_translate(),
            include_wfi_glosses,
        )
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
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct TranslationAnswer {
    pub status: TranslationStatus,
    /// Why there is no translation; present when `status` is `unavailable`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// Version of the `SemOp` IR schema; present when `translation: "ir"` is requested.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ir_schema_version: Option<u16>,
    /// Lexicon `translationRevision` digest; present when `translation: "ir"` is requested.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub translation_revision: Option<String>,
    /// Best first; readings with the same text are one row.
    pub readings: Vec<pg_translate::Reading>,
    /// Gloss-independent IR readings emitted only for `translation: "ir"` on native/CLI builds.
    #[cfg(not(target_family = "wasm"))]
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ir_readings: Vec<pg_translate::IrReading>,
    /// Analyses that have no row, because another reading of the same stem says every piece.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub left_out: Vec<pg_translate::LeftOut>,
    /// There were more rows than the limit of 32.
    pub truncated: bool,
}

impl TranslationAnswer {
    pub(crate) fn unavailable_reason(reason: &str) -> Self {
        Self {
            status: TranslationStatus::Unavailable,
            reason: Some(reason.to_string()),
            ir_schema_version: None,
            translation_revision: None,
            readings: Vec::new(),
            #[cfg(not(target_family = "wasm"))]
            ir_readings: Vec::new(),
            left_out: Vec::new(),
            truncated: false,
        }
    }

    pub(crate) fn of(
        translation: pg_translate::Translation,
        stopped: bool,
        mode: TranslationMode,
        grammar: &Grammar,
    ) -> Self {
        let (ir_schema_version, translation_revision) = if mode == TranslationMode::Ir {
            (
                Some(pg_grammar::sem_op::IR_SCHEMA_VERSION),
                grammar
                    .lexicon_catalog
                    .as_ref()
                    .and_then(|c| c.translation_revision.clone()),
            )
        } else {
            (None, None)
        };
        Self {
            status: if stopped {
                TranslationStatus::Partial
            } else {
                TranslationStatus::Ok
            },
            reason: None,
            ir_schema_version,
            translation_revision,
            readings: translation.readings,
            #[cfg(not(target_family = "wasm"))]
            ir_readings: translation.ir_readings,
            left_out: translation.left_out,
            truncated: translation.truncated,
        }
    }
}

/// When `name` is true, the word has no parse (`analyses_empty`), and no reading (such as a
/// human-approved `WfiGloss`) was already produced, returns the surface form unchanged as a
/// proper-name fallback reading.
///
/// Does not mask `Partial` (stopped) or `Unavailable` answers.
pub(crate) fn apply_name_fallback(
    mut answer: TranslationAnswer,
    word: &str,
    name: bool,
    analyses_empty: bool,
    mode: TranslationMode,
) -> TranslationAnswer {
    if name
        && analyses_empty
        && answer.status == TranslationStatus::Ok
        && answer.readings.is_empty()
    {
        answer.readings = vec![pg_translate::name_fallback_reading(word)];
        #[cfg(not(target_family = "wasm"))]
        if mode == TranslationMode::Ir {
            answer.ir_readings = vec![pg_translate::name_fallback_ir_reading(word)];
        }
        #[cfg(target_family = "wasm")]
        let _ = mode;
        answer.left_out.clear();
        answer.truncated = false;
    }
    answer
}

/// Options controlling one word translation call through [`BatchTranslator::translate`].
#[derive(Debug, Clone, Copy)]
pub struct BatchTranslateOptions<'a> {
    pub gloss_language: Option<&'a str>,
    pub mode: TranslationMode,
    pub name: bool,
    pub include_wfi_glosses: bool,
}

pub(crate) fn answer_for(
    translator: Result<&Translator, &str>,
    grammar: &Grammar,
    word: &str,
    structured: &[WordAnalysis],
    status: crate::ops::parse::ParseStatus,
    options: BatchTranslateOptions<'_>,
) -> TranslationAnswer {
    answer_for_projected(translator, grammar, word, structured, None, status, options)
}

pub(crate) fn answer_for_projected(
    translator: Result<&Translator, &str>,
    grammar: &Grammar,
    word: &str,
    structured: &[WordAnalysis],
    projected: Option<Vec<(usize, Vec<ParseMorphOccurrence>)>>,
    status: crate::ops::parse::ParseStatus,
    options: BatchTranslateOptions<'_>,
) -> TranslationAnswer {
    let answer = match translator {
        Err(reason) => TranslationAnswer::unavailable_reason(reason),
        Ok(translator) => {
            let stopped = !matches!(
                status,
                crate::ops::parse::ParseStatus::Ok | crate::ops::parse::ParseStatus::Skipped
            );
            let translation = match projected {
                Some(projected) => translator.translate_projected(
                    grammar,
                    word,
                    structured,
                    projected,
                    options.gloss_language,
                    options.mode,
                    options.include_wfi_glosses,
                ),
                None => translator.translate(
                    grammar,
                    word,
                    structured,
                    options.gloss_language,
                    options.mode,
                    options.include_wfi_glosses,
                ),
            };
            TranslationAnswer::of(translation, stopped, options.mode, grammar)
        }
    };
    apply_name_fallback(
        answer,
        word,
        options.name,
        structured.is_empty(),
        options.mode,
    )
}

/// Reusable word translator for callers that parse many words against one grammar (e.g. `batch --analyses --translate`).
pub struct BatchTranslator {
    translator: Result<Translator, String>,
}

impl BatchTranslator {
    /// Builds the translator once from `grammar`; keeps any unavailability reason so every row reports it honestly.
    pub fn of(grammar: &Grammar) -> Self {
        Self {
            translator: Translator::of(grammar).map_err(|why| why.reason().to_string()),
        }
    }

    /// Translates one parsed word's `outcome` identically to `parse`'s `translation_of`.
    pub fn translate(
        &self,
        grammar: &Grammar,
        word: &str,
        outcome: &pg_parse::ParseOutcome,
        options: BatchTranslateOptions<'_>,
    ) -> TranslationAnswer {
        answer_for(
            self.translator.as_ref().map_err(String::as_str),
            grammar,
            word,
            &outcome.structured,
            crate::ops::parse::ParseStatus::of(outcome),
            options,
        )
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    /// The example project has no compound rule, so the two occurrences are written here.
    #[test]
    fn a_guessed_root_inside_a_compound_is_unknown_beside_a_real_stem() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../pg-fwdata/tests/data/word-translation.fwdata");
        let (snapshot, _) = pg_fwdata::import_file(&path).expect("the example project imports");
        let (grammar, _) = pg_grammar::compile::test_support::compile_grammar(&snapshot)
            .expect("the example project compiles");
        let translator = Translator::of(&grammar).expect("the catalog kept links");
        let catalog = grammar.lexicon_catalog.as_ref();
        let (id, wood) = catalog
            .expect("a project has a catalog")
            .entries
            .iter()
            .find(|(_, e)| {
                e.senses
                    .iter()
                    .any(|s| s.gloss.values().any(|g| g == "wood"))
            })
            .expect("the wood entry");
        let gloss = wood.senses[0].gloss["en"].replace(' ', ".");
        let stem = |guessed: Option<&str>| ParseMorphOccurrence {
            form: None,
            entry: Some(id.clone()),
            msa: Some(wood.msas[0].id.clone()),
            infl_type: None,
            guessed_string: guessed.map(str::to_string),
            supplied_entry: None,
            overrides_entry: None,
            application: None,
            subsumed: None,
        };
        let pieces = vec![
            translator.piece(&grammar, catalog, 0, stem(Some("zork"))),
            translator.piece(&grammar, catalog, 1, stem(None)),
        ];
        let readings = pg_translate::translate(&translator.lexicon, &[pieces]).readings;
        let texts: Vec<&str> = readings.iter().map(|r| r.text.as_str()).collect();
        assert_eq!(texts, [format!("?-{gloss}")]);
    }

    #[test]
    fn unclassified_affix_msa_is_not_coerced_to_derivational() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../pg-fwdata/tests/data/word-translation.fwdata");
        let (snapshot, _) = pg_fwdata::import_file(&path).expect("the example project imports");
        let (mut grammar, _) = pg_grammar::compile::test_support::compile_grammar(&snapshot)
            .expect("the example project compiles");
        let catalog = grammar.lexicon_catalog.as_mut().expect("a catalog");
        let target_msa = "00000000-0000-0000-0000-00000000aff1".to_string();
        let entry = catalog
            .entries
            .values_mut()
            .next()
            .expect("at least one entry");
        entry.msas.push(pg_grammar::catalog::CatalogMsa {
            id: target_msa.clone(),
            kind: CatalogMsaKind::Affix,
            part_of_speech: None,
            from_part_of_speech: None,
            to_part_of_speech: None,
            sem_ops: None,
            inflection_class: None,
            feature_set: None,
        });
        let translator = Translator::of(&grammar).expect("the catalog kept links");
        assert_eq!(
            translator.kinds.get(&target_msa),
            Some(&Kind::Unclassified),
            "CatalogMsaKind::Affix must not be coerced to Kind::Derivational"
        );
    }

    #[test]
    fn failed_occurrence_projection_does_not_shift_later_analysis_indices() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../pg-fwdata/tests/data/word-translation.fwdata");
        let (snapshot, _) = pg_fwdata::import_file(&path).expect("the example project imports");
        let (grammar, _) = pg_grammar::compile::test_support::compile_grammar(&snapshot)
            .expect("the example project compiles");

        // Parse a known real word to obtain a valid WordAnalysis for analysis 1.
        let grammar = std::sync::Arc::new(grammar);
        let morpher = pg_parse::Morpher::new(std::sync::Arc::clone(&grammar), 10_000);
        let outcome = morpher.parse_word("klybeq");
        let good = outcome.structured[0].clone();
        drop(morpher);
        let Ok(mut grammar) = std::sync::Arc::try_unwrap(grammar) else {
            panic!("unique grammar");
        };

        // Two circumfix halves with distinct `application` pass plain projection but fail occurrence projection.
        let bad_allomorph = grammar.allomorph_sources.len() as u32;
        let bad_morpheme = grammar.morphemes.len() as u32;
        let mut morph = grammar.morphemes[good.morpheme_ids[0] as usize].clone();
        morph.gloss = Some("CIRC".into());
        grammar.morphemes.push(morph);
        grammar
            .allomorph_sources
            .push(pg_grammar::model::AllomorphSource {
                form_guids: vec![
                    Some("00000000-0000-0000-0000-0000000000c1".into()),
                    Some("00000000-0000-0000-0000-0000000000c2".into()),
                ],
                form_texts: vec![Some("a-".into()), Some("-b".into())],
                omitted: false,
                placement: pg_grammar::model::SourceMorphPlacement::Append,
            });
        let mut bad = good.clone();
        bad.morpheme_ids = vec![bad_morpheme];
        bad.morph_occurrences = vec![
            pg_parse::MorphOccurrence {
                order: 0,
                allomorph_id: bad_allomorph,
                morpheme_id: bad_morpheme,
                application: Some(0),
                subsumed: None,
            },
            pg_parse::MorphOccurrence {
                order: 1,
                allomorph_id: bad_allomorph,
                morpheme_id: bad_morpheme,
                application: Some(1),
                subsumed: None,
            },
        ];
        assert!(pg_parse::project_parse_analysis(&bad, &grammar).is_ok());
        assert!(pg_parse::project_parse_analysis_occurrences(&bad, &grammar).is_err());
        assert!(pg_parse::project_parse_analysis_with_occurrences(&bad, &grammar).is_err());

        let structured = [bad, good];
        let reports = pg_parse::morpher::options::ReadingReports::default();
        let (wire_analyses, unavailable, kept_indices) =
            crate::readings::project_structured_readings_indexed(
                "klybeq",
                false,
                &structured,
                &grammar,
                &reports,
                false,
                true,
            );
        assert_eq!(wire_analyses.len(), 1);
        assert_eq!(unavailable.len(), 1);
        assert_eq!(kept_indices, [1]);

        let translator = Translator::of(&grammar).expect("the catalog kept links");
        let translation = translator.translate(
            &grammar,
            "klybeq",
            &structured,
            Some("en"),
            TranslationMode::Basic,
            false,
        );
        let projected: Vec<_> = kept_indices
            .into_iter()
            .zip(
                wire_analyses
                    .into_iter()
                    .map(|row| row.morph_occurrences.unwrap_or_default()),
            )
            .collect();
        let reused = translator.translate_projected(
            &grammar,
            "klybeq",
            &structured,
            projected,
            Some("en"),
            TranslationMode::Basic,
            false,
        );
        assert_eq!(reused.readings, translation.readings);
        assert_eq!(reused.left_out, translation.left_out);
        assert!(!translation.readings.is_empty());
        for reading in &translation.readings {
            assert_eq!(
                reading.analyses,
                [0],
                "analysis index must match wire analyses array, not shift past dropped analysis 0"
            );
        }
    }

    #[test]
    fn apply_name_fallback_only_fills_unparsed_ok_answers() {
        let ok_empty = TranslationAnswer {
            status: TranslationStatus::Ok,
            reason: None,
            ir_schema_version: None,
            translation_revision: None,
            readings: Vec::new(),
            #[cfg(not(target_family = "wasm"))]
            ir_readings: Vec::new(),
            left_out: Vec::new(),
            truncated: false,
        };
        let filled = apply_name_fallback(
            ok_empty.clone(),
            "Kelnor",
            true,
            true,
            TranslationMode::Basic,
        );
        assert_eq!(filled.readings.len(), 1);
        assert_eq!(filled.readings[0].text, "Kelnor");
        assert_eq!(filled.readings[0].source, pg_translate::Source::Name);
        assert!(filled.readings[0].analyses.is_empty());

        #[cfg(not(target_family = "wasm"))]
        {
            let filled_ir =
                apply_name_fallback(ok_empty.clone(), "Kelnor", true, true, TranslationMode::Ir);
            assert_eq!(filled_ir.ir_readings.len(), 1);
            assert_eq!(filled_ir.ir_readings[0].source, pg_translate::Source::Name);
            assert!(filled_ir.ir_readings[0].meaning_node.is_some());
        }

        let flag_off = apply_name_fallback(
            ok_empty.clone(),
            "Kelnor",
            false,
            true,
            TranslationMode::Basic,
        );
        assert!(flag_off.readings.is_empty());

        let parsed = apply_name_fallback(ok_empty, "Kelnor", true, false, TranslationMode::Basic);
        assert!(parsed.readings.is_empty());

        let partial = TranslationAnswer {
            status: TranslationStatus::Partial,
            reason: None,
            ir_schema_version: None,
            translation_revision: None,
            readings: Vec::new(),
            #[cfg(not(target_family = "wasm"))]
            ir_readings: Vec::new(),
            left_out: Vec::new(),
            truncated: false,
        };
        assert!(
            apply_name_fallback(partial, "Kelnor", true, true, TranslationMode::Basic)
                .readings
                .is_empty()
        );
    }

    #[test]
    fn apply_name_fallback_preserves_existing_wfi_gloss_reading() {
        let wfi = pg_translate::Reading {
            text: "Approved Name".to_string(),
            source: pg_translate::Source::WordGloss,
            analyses: Vec::new(),
            senses: Vec::new(),
            uncertain: Vec::new(),
            not_said: Vec::new(),
            dropped: Vec::new(),
            per_analysis: Vec::new(),
            explain: None,
        };
        let answer = TranslationAnswer {
            status: TranslationStatus::Ok,
            reason: None,
            ir_schema_version: None,
            translation_revision: None,
            readings: vec![wfi],
            #[cfg(not(target_family = "wasm"))]
            ir_readings: vec![pg_translate::IrReading {
                reading_id: "r0".to_string(),
                source: pg_translate::Source::WordGloss,
                analyses: Vec::new(),
                is_uncertain: false,
                n_unmapped_tags: 0,
                n_slot_conflicts: 0,
                complex_form_id: None,
                pieces: Vec::new(),
                meaning_node: None,
                realization_tier: None,
                concord_absorbed: Vec::new(),
                build_conflicts: Vec::new(),
            }],
            left_out: Vec::new(),
            truncated: false,
        };

        let kept =
            apply_name_fallback(answer.clone(), "Kelnor", true, true, TranslationMode::Basic);
        assert_eq!(kept.readings.len(), 1);
        assert_eq!(kept.readings[0].text, "Approved Name");
        assert_eq!(kept.readings[0].source, pg_translate::Source::WordGloss);

        #[cfg(not(target_family = "wasm"))]
        {
            let kept_ir = apply_name_fallback(answer, "Kelnor", true, true, TranslationMode::Ir);
            assert_eq!(kept_ir.readings[0].source, pg_translate::Source::WordGloss);
            assert_eq!(kept_ir.ir_readings.len(), 1);
            assert_eq!(
                kept_ir.ir_readings[0].source,
                pg_translate::Source::WordGloss
            );
        }
    }
}
