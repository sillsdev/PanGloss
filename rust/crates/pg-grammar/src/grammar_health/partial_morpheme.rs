//! `hc-partial-*`: stems and affixes the grammar retains as partial morphemes.

use super::code::GrammarHealthCode;
use super::diagnostic::GrammarHealthDiagnostic;
use super::subject::GrammarHealthSubject;
use super::subject_builders::{affix_kind_label, morph_rule_subject, partial_stem_subject};
use crate::model::partial_facts::PartialMorphemeFacts;
use crate::model::{Grammar, PartialMorphemeIdentity, PartialMorphemeReason};

/// Consume the canonical typed inventory; this error path does not inspect rule definitions.
pub(super) fn check(
    grammar: &Grammar,
    fieldworks_project: Option<&str>,
    facts: &PartialMorphemeFacts,
    diagnostics: &mut Vec<GrammarHealthDiagnostic>,
) -> Result<(), crate::GrammarError> {
    for identity in facts.identities() {
        match identity {
            PartialMorphemeIdentity::LexicalEntry { id, reason, .. } => {
                let subject = partial_stem_subject(grammar, fieldworks_project, *id)?;
                diagnostics.push(partial_diagnostic(*reason, subject));
            }
            PartialMorphemeIdentity::MorphologicalRule { id, reason, .. } => {
                let subject = morph_rule_subject(grammar, fieldworks_project, *id)?;
                diagnostics.push(partial_diagnostic(*reason, subject));
            }
        }
    }
    Ok(())
}

pub(super) fn partial_diagnostic(
    reason: PartialMorphemeReason,
    subject: GrammarHealthSubject,
) -> GrammarHealthDiagnostic {
    let name = subject
        .subtitle
        .as_deref()
        .filter(|subtitle| !subtitle.trim().is_empty())
        .map(|subtitle| format!("'{}' ({subtitle})", subject.title))
        .unwrap_or_else(|| format!("'{}'", subject.title));
    let (code, message) = match reason {
        PartialMorphemeReason::StemWithoutCategory => (
            GrammarHealthCode::StemWithoutCategory,
            format!("Lexical entry {name} has no grammatical category."),
        ),
        PartialMorphemeReason::InflectionalAffixWithoutTemplateSlot => (
            GrammarHealthCode::InflectionalAffixWithoutTemplateSlot,
            format!(
                "{} {name} has no template slot.",
                affix_kind_label(subject.kind)
            ),
        ),
        PartialMorphemeReason::UnclassifiedAffix => (
            GrammarHealthCode::UnclassifiedAffix,
            format!("Affix {name} is unclassified, so it can attach anywhere."),
        ),
        PartialMorphemeReason::Unspecified => (
            GrammarHealthCode::PartialReasonUnspecified,
            format!(
                "Affix {name} is marked partial in the grammar file; the reason is not recorded."
            ),
        ),
    };
    GrammarHealthDiagnostic::checked(code, message, vec![subject])
}

#[cfg(test)]
mod tests;
