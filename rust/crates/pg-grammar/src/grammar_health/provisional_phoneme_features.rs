//! `provisional.phoneme-features`: a segment without authored phonological features in a grammar whose natural classes need them.

use super::code::GrammarHealthCode;
use super::diagnostic::GrammarHealthDiagnostic;
use super::subject_builders::{char_def_subject, first_representation};
use crate::chardef::CharDefKind;
use crate::model::{Grammar, TableId};

pub(super) fn check(grammar: &Grammar, diagnostics: &mut Vec<GrammarHealthDiagnostic>) {
    let feature_class_affects_membership = grammar.natural_classes.iter().any(|class| {
        pg_grammar_model::membership::requires_feature_value(
            class,
            grammar.phon_features.type_flat(),
        )
    });
    for (table_index, table) in grammar.char_tables.iter().enumerate() {
        for (id, definition) in table.iter() {
            if feature_class_affects_membership
                && definition.kind() == CharDefKind::Segment
                && !definition.is_provisional()
                && !definition.has_authored_features()
            {
                diagnostics.push(GrammarHealthDiagnostic::checked(
                    GrammarHealthCode::ProvisionalPhonemeFeatures,
                    format!("The phoneme '{}' has no phonological features. PanGloss keeps it in segment-list natural classes that name it and excludes it from natural classes requiring a feature value. Unconstrained classes still match it. Assign its phonological features in FieldWorks to replace this provisional definition.", first_representation(definition)),
                    vec![char_def_subject(grammar, None, TableId(table_index as u16), id, definition, table)],
                ));
            }
        }
    }
}
