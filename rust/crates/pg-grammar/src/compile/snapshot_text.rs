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
