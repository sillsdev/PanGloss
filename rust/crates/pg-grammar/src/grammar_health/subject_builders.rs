//! Builders that name grammar items as diagnostic subjects with their FieldWorks identity and link.

use super::subject::{subject_link, GrammarHealthSubject};
use crate::chardef::{CharDef, CharDefId, CharDefTable};
use crate::grammar_health_presentation::{fieldworks_identity, FieldWorksSource};
use crate::model::{Grammar, LexEntryId, MRuleId, TableId};
use pg_snapshot::{FwClass, FwObjectRef};

pub(super) fn make_subject(
    source: FwObjectRef,
    title: String,
    subtitle: Option<String>,
    internal_id: String,
    fieldworks_project: Option<&str>,
) -> GrammarHealthSubject {
    let source = source.name(title.clone());
    let fieldworks = subject_link(
        source.status,
        source.class,
        source.guid.as_deref(),
        source.opens_in.as_ref(),
        fieldworks_project,
    );
    GrammarHealthSubject {
        kind: source.class,
        status: source.status,
        field: source.field,
        source_class: source.source_class,
        title,
        subtitle,
        guid: source.guid,
        internal_id: Some(internal_id),
        opens_in: source.opens_in,
        fieldworks,
    }
}

pub(super) fn table_subject(
    grammar: &Grammar,
    fieldworks_project: Option<&str>,
    id: TableId,
    table: &CharDefTable,
) -> GrammarHealthSubject {
    make_subject(
        fieldworks_identity(grammar, &FieldWorksSource::Table(id)),
        table_display_name(table).to_string(),
        None,
        format!("table#{}:{}", id.0, table.xml_id()),
        fieldworks_project,
    )
}

pub(super) fn char_def_subject(
    grammar: &Grammar,
    fieldworks_project: Option<&str>,
    table_id: TableId,
    id: CharDefId,
    cd: &CharDef,
    table: &CharDefTable,
) -> GrammarHealthSubject {
    make_subject(
        fieldworks_identity(grammar, &FieldWorksSource::CharDef(table_id, id)),
        first_representation(cd).to_string(),
        Some(format!("in {}", table_display_name(table))),
        format!("table#{}:char_def#{}:{}", table_id.0, id.0, cd.xml_id()),
        fieldworks_project,
    )
}

pub(super) fn partial_stem_subject(
    grammar: &Grammar,
    fieldworks_project: Option<&str>,
    id: LexEntryId,
) -> Result<GrammarHealthSubject, crate::GrammarError> {
    let (title, subtitle) = grammar.lex_entry_display_parts(id)?;
    let internal_id = grammar.lex_entry_internal_id(id)?;
    Ok(make_subject(
        fieldworks_identity(grammar, &FieldWorksSource::LexEntry(id)),
        title,
        subtitle,
        internal_id,
        fieldworks_project,
    ))
}

pub(super) fn lex_entry_subject(
    grammar: &Grammar,
    fieldworks_project: Option<&str>,
    id: LexEntryId,
) -> Result<GrammarHealthSubject, crate::GrammarError> {
    let (title, subtitle) = grammar.lex_entry_display_parts(id)?;
    let internal_id = grammar.lex_entry_internal_id(id)?;
    Ok(make_subject(
        fieldworks_identity(grammar, &FieldWorksSource::LexEntry(id)),
        title,
        subtitle,
        internal_id,
        fieldworks_project,
    ))
}

pub(super) fn morph_rule_subject(
    grammar: &Grammar,
    fieldworks_project: Option<&str>,
    id: MRuleId,
) -> Result<GrammarHealthSubject, crate::GrammarError> {
    let (title, subtitle) = grammar.morph_rule_display_parts(id)?;
    let internal_id = grammar.morph_rule_internal_id(id)?;
    Ok(make_subject(
        fieldworks_identity(grammar, &FieldWorksSource::MorphRule(id)),
        title,
        subtitle,
        internal_id,
        fieldworks_project,
    ))
}

pub(super) fn first_representation(cd: &CharDef) -> &str {
    cd.representations()
        .iter()
        .map(String::as_str)
        .find(|representation| !representation.trim().is_empty())
        .unwrap_or("unnamed character definition")
}

pub(super) fn table_display_name(table: &CharDefTable) -> &str {
    table
        .name()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .unwrap_or("Phonemes")
}

pub(super) fn affix_kind_label(kind: FwClass) -> &'static str {
    match kind {
        FwClass::MoInflAffMsa => "Inflectional affix",
        FwClass::MoDerivAffMsa => "Derivational affix",
        FwClass::MoUnclassifiedAffixMsa => "Unclassified affix",
        _ => "Affix",
    }
}
