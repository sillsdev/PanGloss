//! Projects confirmed analyses into the source-identity morphology consumed by FieldWorks hosts.
//!
//! Dense compiler ids are accepted only as lookup handles. Every emitted source identity must come
//! from grammar metadata, and circumfix halves must have two independently ordered occurrences.

use crate::{MorphOccurrence, RootAuthority, SuppliedRoot, WordAnalysis};
use pg_grammar_model::model::{Grammar, MorphemeId, SourceMorphPlacement};
use serde::{Deserialize, Serialize};

/// The versioned FieldWorks-compatible morphology projection.
pub const PARSE_ANALYSIS_PROFILE: &str = "pangloss.parse-analysis";
/// The `schemaVersion` of a `batch --analyses` row.
pub const PARSE_ANALYSIS_SCHEMA_VERSION: u32 = 1;

/// One confirmed analysis in surface morphological order.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ParseAnalysis {
    pub morphs: Vec<ParseMorph>,
}

/// One FieldWorks `ParseMorph`-shaped slot.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ParseMorph {
    /// The source MoForm GUID, not a rendered surface string; `None` for a supplied root.
    pub form: Option<String>,
    /// The source MSA GUID; `None` only for a supplied root.
    pub msa: Option<String>,
    /// The source LexEntryInflType GUID when this morph is variant-specific.
    pub infl_type: Option<String>,
    /// The exact fabricated-root string for a guessed morph.
    pub guessed_string: Option<String>,
    /// The `pgl_...` entry id of a supplied root, as `lexiconSearch` returns it; absent on every other morph.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supplied_entry: Option<String>,
    /// The source LexEntry GUID of the official entry a supplied override replaces, when the grammar carries one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overrides_entry: Option<String>,
}

/// One surface-ordered morph occurrence with optional application identity (opt-in `morphOccurrences`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ParseMorphOccurrence {
    /// The source MoForm GUID, not a rendered surface string; `None` for a supplied root.
    pub form: Option<String>,
    /// The source LexEntry GUID when the grammar carries one (or the `pgl_...` entry id for a supplied root).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entry: Option<String>,
    /// The source MSA GUID; `None` only for a supplied root.
    pub msa: Option<String>,
    /// The source LexEntryInflType GUID when this morph is variant-specific.
    pub infl_type: Option<String>,
    /// The exact fabricated-root string for a guessed morph.
    pub guessed_string: Option<String>,
    /// The `pgl_...` entry id of a supplied root, as `lexiconSearch` returns it; absent on every other morph.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supplied_entry: Option<String>,
    /// The source LexEntry GUID of the official entry a supplied override replaces, when the grammar carries one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overrides_entry: Option<String>,
    /// Shared id for pieces split from one affix or root application; absent when unshared (`NO_APPLICATION`) or legacy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub application: Option<u8>,
    /// True only for a `SubsumedChild` record taking its host's range.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subsumed: Option<bool>,
}

impl ParseMorphOccurrence {
    /// Converts this occurrence's identity fields back to a [`ParseMorph`] for shared renderers.
    pub fn as_morph(&self) -> ParseMorph {
        ParseMorph {
            form: self.form.clone(),
            msa: self.msa.clone(),
            infl_type: self.infl_type.clone(),
            guessed_string: self.guessed_string.clone(),
            supplied_entry: self.supplied_entry.clone(),
            overrides_entry: self.overrides_entry.clone(),
        }
    }
}

/// Why a confirmed analysis cannot be represented with authoritative source identities.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ParseProjectionError {
    MissingOccurrences {
        expected: usize,
    },
    UnresolvedMorpheme {
        ordinal: u32,
    },
    UnresolvedAllomorph {
        ordinal: u32,
    },
    MissingMsa {
        ordinal: u32,
    },
    MissingSourceForm {
        allomorph: u32,
        slot: usize,
    },
    UnsupportedSourceFormArity {
        allomorph: u32,
        count: usize,
    },
    MissingCircumfixOccurrence {
        allomorph: u32,
        occurrence: usize,
    },
    GuessedStringUnavailable,
    UnsupportedRuntimeRoot,
    AmbiguousSuppliedRoot,
    NonCanonicalSourceGuid {
        kind: &'static str,
        ordinal: u32,
        slot: Option<usize>,
    },
}

impl std::fmt::Display for ParseProjectionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::MissingOccurrences { expected } => write!(
                f,
                "analysis has {expected} morpheme ids but no raw annotation occurrences"
            ),
            Self::UnresolvedMorpheme { ordinal } => {
                write!(f, "morpheme ordinal {ordinal} has no grammar row")
            }
            Self::UnresolvedAllomorph { ordinal } => {
                write!(f, "allomorph ordinal {ordinal} has no grammar source metadata")
            }
            Self::MissingMsa { ordinal } => write!(
                f,
                "morpheme ordinal {ordinal} has no authoritative source MSA GUID"
            ),
            Self::MissingSourceForm { allomorph, slot } => write!(
                f,
                "allomorph ordinal {allomorph} has no authoritative source form GUID for slot {slot}"
            ),
            Self::UnsupportedSourceFormArity { allomorph, count } => write!(
                f,
                "allomorph ordinal {allomorph} has unsupported source form arity {count}"
            ),
            Self::MissingCircumfixOccurrence {
                allomorph,
                occurrence,
            } => write!(
                f,
                "circumfix allomorph ordinal {allomorph} is missing occurrence {occurrence}"
            ),
            Self::GuessedStringUnavailable => {
                write!(f, "guessed morph has no exact guessed string")
            }
            Self::UnsupportedRuntimeRoot => write!(
                f,
                "runtime root has no authored MoForm or MSA identity"
            ),
            Self::AmbiguousSuppliedRoot => write!(
                f,
                "analysis does not say which morph is which supplied root"
            ),
            Self::NonCanonicalSourceGuid {
                kind,
                ordinal,
                slot,
            } => match slot {
                Some(slot) => write!(
                    f,
                    "{kind} identity at ordinal {ordinal}, slot {slot} is not a canonical GUID"
                ),
                None => write!(
                    f,
                    "{kind} identity at ordinal {ordinal} is not a canonical GUID"
                ),
            },
        }
    }
}

impl std::error::Error for ParseProjectionError {}

fn is_canonical_guid(value: &str) -> bool {
    if value.len() != 36 {
        return false;
    }
    let valid_shape = value.bytes().enumerate().all(|(index, byte)| {
        if matches!(index, 8 | 13 | 18 | 23) {
            byte == b'-'
        } else {
            byte.is_ascii_digit() || matches!(byte, b'a'..=b'f')
        }
    });
    valid_shape
        && value
            .bytes()
            .enumerate()
            .any(|(index, byte)| !matches!(index, 8 | 13 | 18 | 23) && byte != b'0')
}

fn require_guid(
    value: String,
    kind: &'static str,
    ordinal: u32,
    slot: Option<usize>,
) -> Result<String, ParseProjectionError> {
    if is_canonical_guid(&value) {
        Ok(value)
    } else {
        Err(ParseProjectionError::NonCanonicalSourceGuid {
            kind,
            ordinal,
            slot,
        })
    }
}

fn is_runtime(occurrence: &MorphOccurrence) -> bool {
    occurrence.morpheme_id == MorphemeId::GUESSED.0 || occurrence.allomorph_id == u32::MAX
}

/// The official entry an override replaces, only when the grammar's compiler gave it a FieldWorks identity.
fn overridden_entry(grammar: &Grammar, root: &SuppliedRoot) -> Option<String> {
    let RootAuthority::SuppliedOverride { official_entry_id } = &root.authority else {
        return None;
    };
    grammar
        .entries
        .iter()
        .filter(|entry| entry.authored_id.eq_ignore_ascii_case(official_entry_id))
        .filter_map(|entry| grammar.morphemes.get(entry.morpheme.0 as usize))
        .find_map(|info| info.owner.as_ref())
        .map(|owner| owner.entry_guid.clone())
        .filter(|guid| is_canonical_guid(guid))
}

/// The morphs of the supplied roots behind the runtime records from `first` on; `roots` has one item per runtime morpheme, in morph order.
fn supplied_events(
    grammar: &Grammar,
    occurrences: &[MorphOccurrence],
    first: usize,
    roots: &[Option<&SuppliedRoot>],
    preserve_occurrences: bool,
) -> Result<Vec<Event>, ParseProjectionError> {
    let runtime: Vec<usize> = (first..occurrences.len())
        .filter(|&i| is_runtime(&occurrences[i]))
        .collect();
    let supplied: Vec<&SuppliedRoot> = roots.iter().flatten().copied().collect();
    // One root owns every runtime record; several can be told apart only when each has exactly one.
    if supplied.len() != roots.len() || (supplied.len() > 1 && supplied.len() != runtime.len()) {
        return Err(ParseProjectionError::AmbiguousSuppliedRoot);
    }
    if preserve_occurrences && supplied.len() == 1 {
        let root = supplied[0];
        let mut groups: Vec<Vec<usize>> = Vec::new();
        for idx in runtime {
            if let Some(group) = groups
                .iter_mut()
                .find(|g| occurrences[g[0]].shares_application(&occurrences[idx]))
            {
                group.push(idx);
            } else {
                groups.push(vec![idx]);
            }
        }
        return Ok(groups
            .into_iter()
            .map(|own| {
                let morph = ParseMorph {
                    form: None,
                    msa: None,
                    infl_type: None,
                    guessed_string: None,
                    supplied_entry: Some(root.entry_id.clone()),
                    overrides_entry: overridden_entry(grammar, root),
                };
                (
                    occurrences[own[0]].order,
                    own[0],
                    SourceMorphPlacement::Append,
                    morph,
                    MorphemeId::GUESSED.0,
                    own,
                )
            })
            .collect());
    }
    let own_sets: Vec<Vec<usize>> = if supplied.len() == 1 {
        vec![runtime]
    } else {
        runtime.into_iter().map(|i| vec![i]).collect()
    };
    Ok(supplied
        .into_iter()
        .zip(own_sets)
        .map(|(root, own)| {
            let morph = ParseMorph {
                form: None,
                msa: None,
                infl_type: None,
                guessed_string: None,
                supplied_entry: Some(root.entry_id.clone()),
                overrides_entry: overridden_entry(grammar, root),
            };
            (
                occurrences[own[0]].order,
                own[0],
                SourceMorphPlacement::Append,
                morph,
                MorphemeId::GUESSED.0,
                own,
            )
        })
        .collect())
}

/// Projects one parser result into source GUIDs while preserving annotation order.
pub fn project_parse_analysis(
    analysis: &WordAnalysis,
    grammar: &Grammar,
) -> Result<ParseAnalysis, ParseProjectionError> {
    project_parse_analysis_with_morphemes(analysis, grammar).map(|projected| projected.analysis)
}

/// One projected morph before ordering: order, occurrence, placement, the morph, its morpheme id and its occurrence indexes.
type Event = (
    u32,
    usize,
    SourceMorphPlacement,
    ParseMorph,
    u32,
    Vec<usize>,
);

/// A projection with the morpheme and the annotation occurrences behind each projected morph, parallel to `analysis.morphs`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectedMorphs {
    pub analysis: ParseAnalysis,
    /// The compiled morpheme id of each morph.
    pub morphemes: Vec<u32>,
    /// Indexes into `WordAnalysis::morph_occurrences` (already in `order` order) of each morph's own annotation records.
    pub occurrences: Vec<Vec<usize>>,
}

/// `project_parse_analysis` plus the morpheme and occurrences behind each projected morph.
pub fn project_parse_analysis_with_morphemes(
    analysis: &WordAnalysis,
    grammar: &Grammar,
) -> Result<ProjectedMorphs, ParseProjectionError> {
    project_parse_analysis_core(analysis, grammar, false, false).map(|(_, projected, _)| projected)
}

/// Projects one parser result into surface-ordered occurrences, preserving repeated affixes and compound members.
/// Only records sharing one real application (non-subsumed, same allomorph, matching `Some(application)`) or paired
/// circumfix halves collapse together.
pub fn project_parse_analysis_occurrences(
    analysis: &WordAnalysis,
    grammar: &Grammar,
) -> Result<Vec<ParseMorphOccurrence>, ParseProjectionError> {
    let (sorted, projected, _) = project_parse_analysis_core(analysis, grammar, true, false)?;
    Ok(occurrences_from_projected(
        analysis, grammar, &sorted, projected,
    ))
}

/// Projects one parser result into both collapsed [`ParseAnalysis`] and surface-ordered [`ParseMorphOccurrence`]s in one pass.
pub fn project_parse_analysis_with_occurrences(
    analysis: &WordAnalysis,
    grammar: &Grammar,
) -> Result<(ParseAnalysis, Vec<ParseMorphOccurrence>), ParseProjectionError> {
    let (sorted, full, collapsed) = project_parse_analysis_core(analysis, grammar, true, true)?;
    let occurrences = occurrences_from_projected(analysis, grammar, &sorted, full);
    let collapsed = match collapsed {
        Some(projected) => projected.analysis,
        None => {
            project_parse_analysis_core(analysis, grammar, false, false)?
                .1
                .analysis
        }
    };
    Ok((collapsed, occurrences))
}

fn occurrences_from_projected(
    analysis: &WordAnalysis,
    grammar: &Grammar,
    sorted: &[MorphOccurrence],
    projected: ProjectedMorphs,
) -> Vec<ParseMorphOccurrence> {
    let guessed = analysis.guessed_pattern.map(|pattern| pattern.morpheme_id);
    projected
        .analysis
        .morphs
        .into_iter()
        .zip(projected.morphemes)
        .zip(projected.occurrences)
        .map(|((morph, morpheme), own)| {
            let entry = morph.supplied_entry.clone().or_else(|| {
                let morpheme = if morph.guessed_string.is_some() {
                    guessed.unwrap_or(morpheme)
                } else {
                    morpheme
                };
                grammar
                    .morphemes
                    .get(morpheme as usize)
                    .and_then(|info| info.owner.as_ref())
                    .map(|owner| owner.entry_guid.clone())
            });
            let first = own.first().and_then(|&idx| sorted.get(idx));
            ParseMorphOccurrence {
                form: morph.form,
                entry,
                msa: morph.msa,
                infl_type: morph.infl_type,
                guessed_string: morph.guessed_string,
                supplied_entry: morph.supplied_entry,
                overrides_entry: morph.overrides_entry,
                application: first.and_then(|occ| occ.application),
                subsumed: first.and_then(|occ| occ.subsumed),
            }
        })
        .collect()
}

fn finalize_events(mut events: Vec<Event>) -> ProjectedMorphs {
    events.sort_by_key(|(order, ordinal, _, _, _, _)| (*order, *ordinal));
    let mut morphs = Vec::with_capacity(events.len());
    let mut morpheme_ids = Vec::with_capacity(events.len());
    let mut occurrence_sets = Vec::with_capacity(events.len());
    for (_, _, placement, morph, morpheme, own) in events {
        if placement == SourceMorphPlacement::InsertBeforeLast && !morphs.is_empty() {
            morphs.insert(morphs.len() - 1, morph);
            morpheme_ids.insert(morpheme_ids.len() - 1, morpheme);
            occurrence_sets.insert(occurrence_sets.len() - 1, own);
        } else {
            morphs.push(morph);
            morpheme_ids.push(morpheme);
            occurrence_sets.push(own);
        }
    }
    ProjectedMorphs {
        analysis: ParseAnalysis { morphs },
        morphemes: morpheme_ids,
        occurrences: occurrence_sets,
    }
}

/// Matches one circumfix application's first and last non-subsumed pieces, consuming any infix-split fragments in between.
fn match_circumfix_group(
    occurrences: &[MorphOccurrence],
    used: &[bool],
    i: usize,
    preserve_occurrences: bool,
) -> Option<(usize, Vec<usize>)> {
    let occ = &occurrences[i];
    if occ.application.is_some() {
        let app_group: Vec<usize> = (i..occurrences.len())
            .filter(|&k| {
                !used[k]
                    && occurrences[k].allomorph_id == occ.allomorph_id
                    && occurrences[k].morpheme_id == occ.morpheme_id
                    && occurrences[k].application == occ.application
                    && occurrences[k].subsumed != Some(true)
            })
            .collect();
        let group_with_interior = |last: usize| -> Vec<usize> {
            (i..last)
                .filter(|&k| {
                    !used[k]
                        && occurrences[k].allomorph_id == occ.allomorph_id
                        && occurrences[k].morpheme_id == occ.morpheme_id
                        && occurrences[k].application == occ.application
                })
                .collect()
        };
        if preserve_occurrences {
            if occ.subsumed == Some(true) || app_group.len() < 2 {
                return None;
            }
            let last = *app_group.last().unwrap();
            return Some((last, group_with_interior(last)));
        }
        if occ.subsumed != Some(true) && app_group.len() >= 3 {
            let last = *app_group.last().unwrap();
            return Some((last, group_with_interior(last)));
        }
    }
    let j = occurrences
        .iter()
        .enumerate()
        .skip(i + 1)
        .find_map(|(j, candidate)| {
            // An unannotated piece must never steal a later `Some(application)` piece.
            let same_app = occ.application.is_some() || candidate.application.is_none();
            (!used[j]
                && candidate.allomorph_id == occ.allomorph_id
                && candidate.morpheme_id == occ.morpheme_id
                && same_app)
                .then_some(j)
        })?;
    Some((j, vec![i]))
}

fn project_parse_analysis_core(
    analysis: &WordAnalysis,
    grammar: &Grammar,
    preserve_occurrences: bool,
    also_collapse: bool,
) -> Result<
    (
        Vec<MorphOccurrence>,
        ProjectedMorphs,
        Option<ProjectedMorphs>,
    ),
    ParseProjectionError,
> {
    if analysis.morph_occurrences.is_empty() && !analysis.morpheme_ids.is_empty() {
        return Err(ParseProjectionError::MissingOccurrences {
            expected: analysis.morpheme_ids.len(),
        });
    }

    let mut occurrences = analysis.morph_occurrences.clone();
    occurrences.sort_by_key(|occurrence| occurrence.order);
    let mut used = vec![false; occurrences.len()];
    let mut events: Vec<Event> = Vec::new();
    let mut collapsed_events: Vec<Event> = Vec::new();
    let mut circumfix_repaired = false;
    let mut ordinary_morphemes = Vec::new();
    // The supplied payload of each runtime morpheme, in morph order; `None` for a guessed one.
    let runtime_roots: Vec<Option<&SuppliedRoot>> = analysis
        .morpheme_ids
        .iter()
        .enumerate()
        .filter(|(_, id)| **id == MorphemeId::GUESSED.0)
        .map(|(i, _)| analysis.morpheme_roots.get(i).and_then(Option::as_ref))
        .collect();

    for i in 0..occurrences.len() {
        if used[i] {
            continue;
        }
        let occurrence = &occurrences[i];
        if is_runtime(occurrence) && runtime_roots.iter().any(Option::is_some) {
            let single_supplied = runtime_roots.iter().flatten().count() == 1;
            for (k, event) in supplied_events(
                grammar,
                &occurrences,
                i,
                &runtime_roots,
                preserve_occurrences,
            )?
            .into_iter()
            .enumerate()
            {
                for &j in &event.5 {
                    used[j] = true;
                }
                if also_collapse && (!single_supplied || k == 0) {
                    collapsed_events.push(event.clone());
                }
                events.push(event);
            }
            continue;
        }
        if is_runtime(occurrence) {
            // FieldWorks reports a guess as its pattern's MoForm and MSA plus the matched text.
            let pattern = analysis
                .guessed_pattern
                .ok_or(ParseProjectionError::UnsupportedRuntimeRoot)?;
            let guessed_string = analysis
                .guessed_string
                .clone()
                .ok_or(ParseProjectionError::GuessedStringUnavailable)?;
            let source = grammar
                .allomorph_sources
                .get(pattern.allomorph_id as usize)
                .ok_or(ParseProjectionError::UnresolvedAllomorph {
                    ordinal: pattern.allomorph_id,
                })?;
            let info = grammar.morphemes.get(pattern.morpheme_id as usize).ok_or(
                ParseProjectionError::UnresolvedMorpheme {
                    ordinal: pattern.morpheme_id,
                },
            )?;
            let msa = info
                .source_msa_guid
                .clone()
                .filter(|guid| !guid.is_empty())
                .ok_or(ParseProjectionError::MissingMsa {
                    ordinal: pattern.morpheme_id,
                })?;
            let msa = require_guid(msa, "MSA", pattern.morpheme_id, None)?;
            let infl_type = info
                .source_infl_type_guid
                .clone()
                .map(|guid| require_guid(guid, "InflType", pattern.morpheme_id, None))
                .transpose()?;
            let form = match source.form_guids.as_slice() {
                [form] => form
                    .clone()
                    .ok_or(ParseProjectionError::MissingSourceForm {
                        allomorph: pattern.allomorph_id,
                        slot: 0,
                    })?,
                forms => {
                    return Err(ParseProjectionError::UnsupportedSourceFormArity {
                        allomorph: pattern.allomorph_id,
                        count: forms.len(),
                    })
                }
            };
            let form = require_guid(form, "MoForm", pattern.allomorph_id, Some(0))?;
            used[i] = true;
            let event = (
                occurrence.order,
                i,
                source.placement,
                ParseMorph {
                    form: Some(form),
                    msa: Some(msa),
                    infl_type,
                    guessed_string: Some(guessed_string),
                    supplied_entry: None,
                    overrides_entry: None,
                },
                occurrence.morpheme_id,
                vec![i],
            );
            if also_collapse {
                collapsed_events.push(event.clone());
            }
            events.push(event);
            continue;
        }

        let source = grammar
            .allomorph_sources
            .get(occurrence.allomorph_id as usize)
            .ok_or(ParseProjectionError::UnresolvedAllomorph {
                ordinal: occurrence.allomorph_id,
            })?;
        if source.omitted {
            if preserve_occurrences {
                used[i] = true;
            } else {
                for (j, candidate) in occurrences.iter().enumerate().skip(i) {
                    if candidate.allomorph_id == occurrence.allomorph_id
                        && candidate.morpheme_id == occurrence.morpheme_id
                    {
                        used[j] = true;
                    }
                }
            }
            continue;
        }
        if !preserve_occurrences
            && source.form_guids.len() == 1
            && ordinary_morphemes.contains(&occurrence.morpheme_id)
        {
            let mut repeats = Vec::new();
            for (j, candidate) in occurrences.iter().enumerate().skip(i) {
                if candidate.allomorph_id == occurrence.allomorph_id
                    && candidate.morpheme_id == occurrence.morpheme_id
                {
                    used[j] = true;
                    repeats.push(j);
                }
            }
            // A repeated application of one morpheme joins that morpheme's first morph.
            if let Some(first) = events
                .iter_mut()
                .find(|event| event.4 == occurrence.morpheme_id)
            {
                first.5.extend(repeats);
            }
            continue;
        }
        let info = grammar
            .morphemes
            .get(occurrence.morpheme_id as usize)
            .ok_or(ParseProjectionError::UnresolvedMorpheme {
                ordinal: occurrence.morpheme_id,
            })?;
        let msa = info
            .source_msa_guid
            .as_deref()
            .filter(|guid| !guid.is_empty())
            .map(str::to_string)
            .ok_or(ParseProjectionError::MissingMsa {
                ordinal: occurrence.morpheme_id,
            })?;
        let msa = require_guid(msa, "MSA", occurrence.morpheme_id, None)?;
        let infl_type = info
            .source_infl_type_guid
            .clone()
            .map(|guid| require_guid(guid, "InflType", occurrence.morpheme_id, None))
            .transpose()?;
        match source.form_guids.len() {
            0 => {
                return Err(ParseProjectionError::UnsupportedSourceFormArity {
                    allomorph: occurrence.allomorph_id,
                    count: 0,
                });
            }
            1 => {
                let form = source.form_guids[0].clone().ok_or(
                    ParseProjectionError::MissingSourceForm {
                        allomorph: occurrence.allomorph_id,
                        slot: 0,
                    },
                )?;
                let form = require_guid(form, "MoForm", occurrence.allomorph_id, Some(0))?;
                used[i] = true;
                let first_for_morpheme = !ordinary_morphemes.contains(&occurrence.morpheme_id);
                if (!preserve_occurrences || also_collapse) && first_for_morpheme {
                    ordinary_morphemes.push(occurrence.morpheme_id);
                }
                let mut own = vec![i];
                for (j, candidate) in occurrences.iter().enumerate().skip(i + 1) {
                    let same = if preserve_occurrences {
                        !used[j] && occurrence.shares_application(candidate)
                    } else {
                        candidate.allomorph_id == occurrence.allomorph_id
                            && candidate.morpheme_id == occurrence.morpheme_id
                    };
                    if same {
                        used[j] = true;
                        own.push(j);
                    }
                }
                let event = (
                    occurrence.order,
                    i,
                    source.placement,
                    ParseMorph {
                        form: Some(form),
                        msa: Some(msa),
                        infl_type,
                        guessed_string: None,
                        supplied_entry: None,
                        overrides_entry: None,
                    },
                    occurrence.morpheme_id,
                    own,
                );
                if also_collapse && first_for_morpheme {
                    collapsed_events.push(event.clone());
                }
                events.push(event);
            }
            2 => {
                let first_candidate = also_collapse
                    .then(|| {
                        occurrences
                            .iter()
                            .enumerate()
                            .skip(i + 1)
                            .find(|(j, candidate)| {
                                !used[*j]
                                    && candidate.allomorph_id == occurrence.allomorph_id
                                    && candidate.morpheme_id == occurrence.morpheme_id
                            })
                            .map(|(j, _)| j)
                    })
                    .flatten();
                let (j, first_own) =
                    match_circumfix_group(&occurrences, &used, i, preserve_occurrences).ok_or(
                        ParseProjectionError::MissingCircumfixOccurrence {
                            allomorph: occurrence.allomorph_id,
                            occurrence: 1,
                        },
                    )?;
                if also_collapse && first_candidate != Some(j) {
                    circumfix_repaired = true;
                }
                let first = source.form_guids[0].clone().ok_or(
                    ParseProjectionError::MissingSourceForm {
                        allomorph: occurrence.allomorph_id,
                        slot: 0,
                    },
                )?;
                let first = require_guid(first, "MoForm", occurrence.allomorph_id, Some(0))?;
                let second = source.form_guids[1].clone().ok_or(
                    ParseProjectionError::MissingSourceForm {
                        allomorph: occurrence.allomorph_id,
                        slot: 1,
                    },
                )?;
                let second = require_guid(second, "MoForm", occurrence.allomorph_id, Some(1))?;
                for &idx in &first_own {
                    used[idx] = true;
                }
                used[j] = true;
                let first_event = (
                    occurrence.order,
                    i,
                    source.placement,
                    ParseMorph {
                        form: Some(first),
                        msa: Some(msa.clone()),
                        infl_type: infl_type.clone(),
                        guessed_string: None,
                        supplied_entry: None,
                        overrides_entry: None,
                    },
                    occurrence.morpheme_id,
                    first_own,
                );
                let second_event = (
                    occurrences[j].order,
                    j,
                    source.placement,
                    ParseMorph {
                        form: Some(second),
                        msa: Some(msa),
                        infl_type,
                        guessed_string: None,
                        supplied_entry: None,
                        overrides_entry: None,
                    },
                    occurrence.morpheme_id,
                    vec![j],
                );
                if also_collapse && !circumfix_repaired {
                    collapsed_events.push(first_event.clone());
                    collapsed_events.push(second_event.clone());
                }
                events.push(first_event);
                events.push(second_event);
            }
            count => {
                return Err(ParseProjectionError::UnsupportedSourceFormArity {
                    allomorph: occurrence.allomorph_id,
                    count,
                });
            }
        }
    }

    let full = finalize_events(events);
    let collapsed =
        (also_collapse && !circumfix_repaired).then(|| finalize_events(collapsed_events));
    Ok((occurrences, full, collapsed))
}

/// Keeps one projection error attached to each input analysis.
pub fn project_parse_analyses(
    analyses: &[WordAnalysis],
    grammar: &Grammar,
) -> Vec<Result<ParseAnalysis, ParseProjectionError>> {
    analyses
        .iter()
        .map(|analysis| project_parse_analysis(analysis, grammar))
        .collect()
}

#[cfg(test)]
mod tests;
