//! `hc-undeclared-segment`: a form or rule that uses a segment no table declares.

use super::code::GrammarHealthCode;
use super::diagnostic::GrammarHealthDiagnostic;
use super::lazy_subject::{LazySubject, SubjectOwner};
use super::subject::GrammarHealthSubject;
use super::subject_builders::{affix_kind_label, table_subject};
use crate::chardef::{CharDefId, CharDefKind, CharDefTable};
use crate::model::{Grammar, MorphRuleDef, OutputAction, TableId};
use pg_shape::{NodeKind, Shape, NO_CHAR_DEF};
use pg_snapshot::FwClass;

/// Checks lex-entry allomorphs and InsertSegments in a stratum's ordinary mrules.
pub(super) fn check(
    grammar: &Grammar,
    fieldworks_project: Option<&str>,
    diagnostics: &mut Vec<GrammarHealthDiagnostic>,
) -> Result<(), crate::GrammarError> {
    for stratum in &grammar.strata {
        let table = grammar
            .char_tables
            .get(stratum.table.0 as usize)
            .ok_or_else(|| {
                crate::GrammarError::Semantic(format!(
                    "stratum table id {} is out of range",
                    stratum.table.0
                ))
            })?;
        for &entry_id in &stratum.entries {
            let entry = grammar.entries.get(entry_id.0 as usize).ok_or_else(|| {
                crate::GrammarError::Semantic(format!(
                    "stratum lexical entry id {} is out of range",
                    entry_id.0
                ))
            })?;
            let mut owner = LazySubject::new(SubjectOwner::LexEntry(entry_id));
            for allomorph in &entry.allomorphs {
                let undeclared = undeclared_segment_count(table, &allomorph.shape.shape);
                if undeclared == 0 {
                    continue;
                }
                let subject = owner.get(grammar, fieldworks_project)?;
                push_undeclared_segments(
                    grammar,
                    fieldworks_project,
                    table,
                    stratum.table,
                    subject,
                    undeclared,
                    diagnostics,
                );
            }
        }

        for &rule_id in &stratum.mrules {
            let rule = grammar.mrules.get(rule_id.0 as usize).ok_or_else(|| {
                crate::GrammarError::Semantic(format!(
                    "stratum morphological rule id {} is out of range",
                    rule_id.0
                ))
            })?;
            let mut owner = LazySubject::new(SubjectOwner::MorphRule(rule_id));
            match rule {
                MorphRuleDef::AffixProcess(def) => {
                    for allomorph in &def.allomorphs {
                        for action in &allomorph.rhs {
                            check_insert_segments(
                                grammar,
                                fieldworks_project,
                                action,
                                &mut owner,
                                diagnostics,
                            )?;
                        }
                    }
                }
                MorphRuleDef::Compounding(def) => {
                    for subrule in &def.subrules {
                        for action in &subrule.rhs {
                            check_insert_segments(
                                grammar,
                                fieldworks_project,
                                action,
                                &mut owner,
                                diagnostics,
                            )?;
                        }
                    }
                }
                // C# casts to `AffixProcessRule`/`CompoundingRule` only; `RealizationalAffixProcessRule` is never checked there either.
                MorphRuleDef::Realizational(_) => {}
            }
        }
    }
    Ok(())
}

pub(super) fn check_insert_segments(
    grammar: &Grammar,
    fieldworks_project: Option<&str>,
    action: &OutputAction,
    owner: &mut LazySubject,
    diagnostics: &mut Vec<GrammarHealthDiagnostic>,
) -> Result<(), crate::GrammarError> {
    let OutputAction::InsertSegments {
        table: table_id,
        shape,
    } = action
    else {
        return Ok(());
    };
    let table = grammar
        .char_tables
        .get(table_id.0 as usize)
        .ok_or_else(|| {
            crate::GrammarError::Semantic(format!(
                "insert-segments table id {} is out of range",
                table_id.0
            ))
        })?;
    let undeclared = undeclared_segment_count(table, &shape.shape);
    if undeclared == 0 {
        return Ok(());
    }
    let subject = owner.get(grammar, fieldworks_project)?;
    push_undeclared_segments(
        grammar,
        fieldworks_project,
        table,
        *table_id,
        subject,
        undeclared,
        diagnostics,
    );
    Ok(())
}

/// Skips structural boundary/anchor nodes and already-declared natural classes.
pub(super) fn undeclared_segment_count(table: &CharDefTable, shape: &Shape) -> usize {
    shape
        .interior()
        .filter(|(_, kind, cd, _)| {
            *kind == NodeKind::Segment
                && *cd != NO_CHAR_DEF
                && !((*cd as usize) < table.len()
                    && table.get(CharDefId(*cd)).kind() == CharDefKind::Segment)
        })
        .count()
}

#[allow(clippy::too_many_arguments)]
pub(super) fn push_undeclared_segments(
    grammar: &Grammar,
    fieldworks_project: Option<&str>,
    table: &CharDefTable,
    table_id: TableId,
    owner_subject: &GrammarHealthSubject,
    count: usize,
    diagnostics: &mut Vec<GrammarHealthDiagnostic>,
) {
    let kind = undeclared_segment_subject_label(owner_subject.kind);
    let description = format!(
        "{kind} '{}' uses a phoneme that is missing from the phoneme inventory.",
        owner_subject.title
    );
    for _ in 0..count {
        let diagnostic = GrammarHealthDiagnostic::checked(
            GrammarHealthCode::UndeclaredSegment,
            description.clone(),
            vec![
                table_subject(grammar, fieldworks_project, table_id, table),
                owner_subject.clone(),
            ],
        );
        diagnostics.push(diagnostic);
    }
}

pub(super) fn undeclared_segment_subject_label(kind: FwClass) -> &'static str {
    match kind {
        FwClass::LexEntry | FwClass::MoForm => "Lexical entry",
        FwClass::MoStemMsa => "Stem",
        FwClass::MoInflAffMsa | FwClass::MoDerivAffMsa | FwClass::MoUnclassifiedAffixMsa => {
            affix_kind_label(kind)
        }
        FwClass::MoCompoundRule => "Compound rule",
        _ => "Grammar item",
    }
}

#[cfg(test)]
mod tests;
