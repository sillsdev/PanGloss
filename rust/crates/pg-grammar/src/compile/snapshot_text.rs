//! Reading names and forms out of a snapshot the way `HCLoader` does: writing-system choice, headwords, and the form text a warning shows.

use pg_snapshot::Snapshot;

use crate::GrammarError;

use super::affixes;

/// The best available string for a `WsForm` list: prefer `preferred_ws`, else the first entry, as `BestAnalysisAlternative`/`BestVernacularAlternative` do. Allomorph forms use `default_ws_form`, which has no fallback.
pub(crate) fn best_ws<'a>(
    forms: &'a [pg_snapshot::WsForm],
    preferred_ws: Option<&str>,
) -> Option<&'a str> {
    if let Some(ws) = preferred_ws {
        if let Some(f) = forms.iter().find(|f| f.ws == ws) {
            return Some(&f.form);
        }
    }
    forms.first().map(|f| f.form.as_str())
}

/// The form in the project's default vernacular writing system only, as HCLoader reads
/// `VernacularDefaultWritingSystem.Text`; `None` when that alternative is absent, never another writing system.
pub(crate) fn default_ws_form<'a>(
    forms: &'a [pg_snapshot::WsForm],
    default_ws: Option<&str>,
) -> Option<&'a str> {
    let ws = default_ws?;
    forms.iter().find(|f| f.ws == ws).map(|f| f.form.as_str())
}

/// A snapshot with forms but no vernacular writing system would silently lose every one, so it is refused.
pub(super) fn require_default_vernacular_ws(snapshot: &Snapshot) -> Result<(), GrammarError> {
    if snapshot.project.vernacular_writing_systems.is_empty()
        && (!snapshot.phonology.phonemes.is_empty()
            || snapshot
                .lexicon
                .entries
                .iter()
                .any(|e| !e.allomorphs.is_empty()))
    {
        return Err(GrammarError::Semantic(
            "the project declares no vernacular writing system (CurVernWss), so no allomorph form or phoneme representation can be read; FieldWorks projects always have one"
                .to_string(),
        ));
    }
    Ok(())
}

/// Every representation in `default_ws` only, as HCLoader reads a phoneme's `VernacularDefaultWritingSystem`; empty when none.
pub(crate) fn default_ws_forms<'a>(
    forms: &'a [pg_snapshot::WsForm],
    default_ws: Option<&str>,
) -> Vec<&'a str> {
    let Some(ws) = default_ws else {
        return Vec::new();
    };
    forms
        .iter()
        .filter(|f| f.ws == ws)
        .map(|f| f.form.as_str())
        .collect()
}

/// FieldWorks' headword: the citation form, else the lexeme form (always the last allomorph).
pub(crate) fn entry_headword<'a>(
    entry: &'a pg_snapshot::lexicon::LexEntry,
    preferred_ws: Option<&str>,
) -> Option<&'a str> {
    let non_empty = |form: &&str| !form.trim().is_empty();
    best_ws(&entry.citation_form, preferred_ws)
        .filter(non_empty)
        .or_else(|| {
            let lexeme_form = entry.allomorphs.last()?;
            best_ws(&lexeme_form.forms, preferred_ws).filter(non_empty)
        })
}

/// Boundary-marker representations (`BestVernacularAlternative`): every one tagged with `preferred_ws` (there may be several — multiple `PhCode`s in
/// the same writing system, e.g. Sena's `m`/`n` phoneme). Falls back to every representation if
/// none matches (tolerant — see `Ctx::default_vernacular_ws`'s doc).
pub(crate) fn ws_forms<'a>(
    forms: &'a [pg_snapshot::WsForm],
    preferred_ws: Option<&str>,
) -> Vec<&'a str> {
    if let Some(ws) = preferred_ws {
        let matched: Vec<&str> = forms
            .iter()
            .filter(|f| f.ws == ws)
            .map(|f| f.form.as_str())
            .collect();
        if !matched.is_empty() {
            return matched;
        }
    }
    forms.iter().map(|f| f.form.as_str()).collect()
}

/// An allomorph's authored form for a human reader, marked as an affix by its morph type (`ta-`, `-ak`, `-x-`); `None` when blank.
pub(crate) fn source_form_text(
    allo: &pg_snapshot::lexicon::Allomorph,
    preferred_ws: Option<&str>,
) -> Option<String> {
    let text = best_ws(&allo.forms, preferred_ws)?.trim();
    if text.is_empty() {
        return None;
    }
    Some(match affixes::shape_of(allo.morph_type) {
        Some(affixes::Shape::Prefix) => format!("{text}-"),
        Some(affixes::Shape::Suffix) => format!("-{text}"),
        Some(affixes::Shape::Infix) => format!("-{text}-"),
        None => text.to_string(),
    })
}

/// `HCLoader.FormatForm` (HCLoader.cs:2573-2576): trim, then replace every space with `.`.
pub(crate) fn format_form(s: &str) -> String {
    s.trim().replace(' ', ".")
}

/// Default FieldWorks `MoMorphType` prefix and postfix markers (`CitationFormWithAffixType`).
pub(crate) fn morph_type_affix_markers(
    mt: pg_snapshot::morphology::MorphType,
) -> (&'static str, &'static str) {
    use pg_snapshot::morphology::MorphType;
    match mt {
        MorphType::BoundRoot | MorphType::BoundStem => ("*", ""),
        MorphType::Prefix | MorphType::PrefixingInterfix => ("", "-"),
        MorphType::Suffix | MorphType::SuffixingInterfix => ("-", ""),
        MorphType::Infix | MorphType::InfixingInterfix => ("-", "-"),
        MorphType::Proclitic => ("", "="),
        MorphType::Enclitic => ("=", ""),
        MorphType::Simulfix => ("=", "="),
        MorphType::Suprafix => ("~", "~"),
        MorphType::Stem
        | MorphType::Root
        | MorphType::Circumfix
        | MorphType::Clitic
        | MorphType::Particle
        | MorphType::Phrase
        | MorphType::DiscontigPhrase => ("", ""),
    }
}

/// FieldWorks `ILexEntry.ShortName`: default-WS citation form, else lexeme form, else first alternate form, else `"???"`, with affix markers only when the default-WS citation form is absent and positive homograph numbers appended.
pub(crate) fn entry_short_name(
    entry: &pg_snapshot::lexicon::LexEntry,
    snapshot: &Snapshot,
) -> Option<String> {
    let default_ws = snapshot
        .project
        .vernacular_writing_systems
        .first()
        .map(String::as_str);
    fn pick_non_empty<'a>(
        forms: &'a [pg_snapshot::WsForm],
        default_ws: Option<&str>,
    ) -> Option<&'a str> {
        match default_ws {
            Some(ws) => forms
                .iter()
                .find(|f| f.ws == ws && !f.form.is_empty())
                .map(|f| f.form.as_str()),
            None => forms
                .iter()
                .find(|f| !f.form.is_empty())
                .map(|f| f.form.as_str()),
        }
    }
    let missing_lexeme = snapshot.lexicon.missing_lexeme_forms.contains(&entry.guid);
    let (lexeme, alternates) = if missing_lexeme {
        (None, entry.allomorphs.as_slice())
    } else {
        entry
            .allomorphs
            .split_last()
            .map_or((None, &[][..]), |(last, rest)| (Some(last), rest))
    };
    let mut name = if let Some(citation) = pick_non_empty(&entry.citation_form, default_ws) {
        citation.to_string()
    } else {
        let raw = lexeme
            .and_then(|a| pick_non_empty(&a.forms, default_ws))
            .or_else(|| {
                alternates
                    .first()
                    .and_then(|a| pick_non_empty(&a.forms, default_ws))
            })
            .unwrap_or("???");
        let (prefix, postfix) = lexeme
            .map(|a| morph_type_affix_markers(a.morph_type))
            .unwrap_or(("", ""));
        format!("{prefix}{raw}{postfix}")
    };
    if let Some(&n) = snapshot
        .lexicon
        .homograph_numbers
        .get(&entry.guid)
        .filter(|&&n| n > 0)
    {
        name.push_str(&n.to_string());
    }
    Some(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use pg_snapshot::lexicon::{Allomorph, LexEntry, Lexicon};
    use pg_snapshot::morphology::{MorphType, Morphology};
    use pg_snapshot::phonology::Phonology;
    use pg_snapshot::project::Project;
    use pg_snapshot::{FeatureSystems, WsForm};

    fn ws(ws: &str, form: &str) -> WsForm {
        WsForm {
            ws: ws.to_string(),
            form: form.to_string(),
        }
    }

    fn allomorph(guid: &str, morph_type: MorphType, forms: Vec<WsForm>) -> Allomorph {
        Allomorph {
            guid: guid.to_string(),
            morph_type,
            is_abstract: false,
            forms,
            environments: Vec::new(),
            positions: Vec::new(),
            stem_name: None,
            inflection_classes: Vec::new(),
            ms_env_features: None,
            ms_env_part_of_speech: None,
            process: None,
        }
    }

    fn empty_snapshot(vernacular_ws: Vec<&str>) -> Snapshot {
        Snapshot::new(
            Project {
                name: "Test".to_string(),
                vernacular_writing_systems: vernacular_ws.into_iter().map(str::to_string).collect(),
                analysis_writing_systems: vec!["en".to_string()],
                exemplar_characters: Vec::new(),
                writing_systems: Vec::new(),
            },
            FeatureSystems::default(),
            Phonology::default(),
            Morphology::default(),
            Lexicon::default(),
        )
    }

    #[test]
    fn morph_type_markers_match_fieldworks_defaults() {
        let cases = [
            (MorphType::BoundRoot, ("*", "")),
            (MorphType::BoundStem, ("*", "")),
            (MorphType::Prefix, ("", "-")),
            (MorphType::PrefixingInterfix, ("", "-")),
            (MorphType::Suffix, ("-", "")),
            (MorphType::SuffixingInterfix, ("-", "")),
            (MorphType::Infix, ("-", "-")),
            (MorphType::InfixingInterfix, ("-", "-")),
            (MorphType::Proclitic, ("", "=")),
            (MorphType::Enclitic, ("=", "")),
            (MorphType::Simulfix, ("=", "=")),
            (MorphType::Suprafix, ("~", "~")),
            (MorphType::Stem, ("", "")),
            (MorphType::Root, ("", "")),
            (MorphType::Circumfix, ("", "")),
            (MorphType::Clitic, ("", "")),
            (MorphType::Particle, ("", "")),
            (MorphType::Phrase, ("", "")),
            (MorphType::DiscontigPhrase, ("", "")),
        ];
        for (mt, expected) in cases {
            assert_eq!(morph_type_affix_markers(mt), expected, "{mt:?}");
        }
    }

    #[test]
    fn entry_short_name_handles_missing_ws_alternates_and_empty_forms() {
        let entry = LexEntry {
            guid: "e1".to_string(),
            citation_form: Vec::new(),
            lexeme_morph_type: MorphType::Suffix,
            allomorphs: vec![
                allomorph("a1", MorphType::Prefix, vec![ws("sen", "alt")]),
                allomorph("a2", MorphType::Suffix, Vec::new()),
            ],
            msas: Vec::new(),
            senses: Vec::new(),
            entry_refs: Vec::new(),
        };

        // First alternate form takes the lexeme form's affix markers (not the alternate's).
        let snap = empty_snapshot(vec!["sen"]);
        assert_eq!(entry_short_name(&entry, &snap).as_deref(), Some("-alt"));

        // When the lexeme form is missing, no affix markers are added.
        let mut snap_missing = empty_snapshot(vec!["sen"]);
        snap_missing
            .lexicon
            .missing_lexeme_forms
            .insert("e1".to_string());
        assert_eq!(
            entry_short_name(&entry, &snap_missing).as_deref(),
            Some("alt")
        );

        // With no form in the default WS, FieldWorks falls back to "???" wrapped in lexeme markers.
        let empty_entry = LexEntry {
            guid: "e2".to_string(),
            citation_form: Vec::new(),
            lexeme_morph_type: MorphType::Suffix,
            allomorphs: vec![allomorph(
                "a3",
                MorphType::Suffix,
                vec![ws("sen2", "other")],
            )],
            msas: Vec::new(),
            senses: Vec::new(),
            entry_refs: Vec::new(),
        };
        let mut snap_hn = empty_snapshot(vec!["sen", "sen2"]);
        snap_hn
            .lexicon
            .homograph_numbers
            .insert("e2".to_string(), 2);
        assert_eq!(
            entry_short_name(&empty_entry, &snap_hn).as_deref(),
            Some("-???2")
        );

        // Without a declared default vernacular WS, pick the first non-empty form gracefully.
        let snap_no_ws = empty_snapshot(vec![]);
        assert_eq!(
            entry_short_name(&empty_entry, &snap_no_ws).as_deref(),
            Some("-other")
        );
    }
}
