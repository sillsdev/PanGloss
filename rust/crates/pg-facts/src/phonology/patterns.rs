//! Compiled-pattern nodes for environment sides and rule parts, and the shared node-row writers.

use std::collections::BTreeMap;

use pg_grammar::chardef::CharDefKind;
use pg_grammar::compile::{EnvironmentResolution, EnvironmentResolutionStatus};
use pg_grammar::model::{Pattern, PatternNode};
use pg_snapshot::phonology::{PhonContext, PhonologicalRule};
use pg_snapshot::Snapshot;
use rusqlite::{params, Transaction};

use crate::morphology::checked_guid;
use crate::FactsError;

pub(super) fn insert_environment_patterns(
    tx: &Transaction<'_>,
    resolutions: &[EnvironmentResolution],
    grammar: Option<&pg_grammar::model::Grammar>,
) -> Result<(), FactsError> {
    for resolution in resolutions {
        if resolution.status != EnvironmentResolutionStatus::Valid {
            continue;
        }
        let class_ids: BTreeMap<_, _> = resolution
            .class_tokens
            .iter()
            .filter_map(|token| {
                token
                    .natural_class_index
                    .zip(token.natural_class_guid.as_ref())
                    .map(|(id, guid)| (id, guid.clone()))
            })
            .collect();
        for (side, role, pattern) in [
            ("left", "environment_left", resolution.left.as_ref()),
            ("right", "environment_right", resolution.right.as_ref()),
        ] {
            let Some(pattern) = pattern else {
                continue;
            };
            let root_id = insert_pattern_root(
                tx,
                "environment",
                &resolution.environment_guid,
                role,
                0,
                "resolved_environment",
            )?;
            insert_compiled_pattern(
                tx,
                root_id,
                pattern,
                CompiledPatternContext {
                    class_ids: &class_ids,
                    grammar,
                    side,
                },
            )?;
        }
    }
    Ok(())
}

fn insert_compiled_pattern(
    tx: &Transaction<'_>,
    root_id: i64,
    pattern: &Pattern,
    writer: CompiledPatternContext<'_>,
) -> Result<(), FactsError> {
    for (ordinal, node) in pattern.nodes.iter().enumerate() {
        insert_compiled_node(tx, root_id, None, ordinal, node, &writer)?;
    }
    Ok(())
}

struct CompiledPatternContext<'a> {
    class_ids: &'a BTreeMap<u32, String>,
    grammar: Option<&'a pg_grammar::model::Grammar>,
    side: &'a str,
}

fn insert_compiled_node(
    tx: &Transaction<'_>,
    root_id: i64,
    parent_node_id: Option<i64>,
    ordinal: usize,
    node: &PatternNode,
    writer: &CompiledPatternContext<'_>,
) -> Result<i64, FactsError> {
    let mut row = PatternNodeRow::new(root_id, parent_node_id, ordinal);
    match node {
        PatternNode::Context(context) => {
            row.kind = "naturalClass";
            row.natural_class_guid = Some(
                writer
                    .class_ids
                    .get(&context.nat_class.0)
                    .ok_or_else(|| {
                        FactsError::Serialization(format!(
                            "resolved environment {} pattern has no source class for compiled class {}",
                            writer.side,
                            context.nat_class.0
                        ))
                    })?
                    .clone(),
            );
        }
        PatternNode::CharDef(id) => {
            row.kind = "characterDefinition";
            if let Some(definition) = writer
                .grammar
                .and_then(|value| value.char_tables.first())
                .map(|table| table.get(*id))
            {
                match definition.kind() {
                    CharDefKind::Segment => {
                        row.phoneme_guid = definition.source_guid().map(str::to_string)
                    }
                    CharDefKind::Boundary => {
                        row.boundary_guid = definition.source_guid().map(str::to_string)
                    }
                }
                row.token_text = Some(definition.xml_id().to_string());
            }
        }
        PatternNode::Quantifier {
            min,
            max,
            children: _,
        } => {
            row.kind = "quantifier";
            row.min = Some(i64::from(*min));
            row.max = max.map(i64::from);
        }
        PatternNode::Segments { shape, .. } => {
            row.kind = "literalSegments";
            row.token_text = Some(shape.text.clone());
        }
        PatternNode::Anchor(anchor) => {
            row.kind = match anchor {
                pg_grammar::model::AnchorSide::Left => "leftAnchor",
                pg_grammar::model::AnchorSide::Right => "rightAnchor",
            };
        }
    }
    let node_id = insert_pattern_node(tx, row)?;
    if let PatternNode::Quantifier { children, .. } = node {
        for (child_ordinal, child) in children.iter().enumerate() {
            insert_compiled_node(tx, root_id, Some(node_id), child_ordinal, child, writer)?;
        }
    }
    if let PatternNode::Segments { table, shape } = node {
        if let Some(char_table) = writer
            .grammar
            .and_then(|grammar| grammar.char_tables.get(usize::from(table.0)))
        {
            for (child_ordinal, (_, _, char_def_id, _)) in shape.shape.interior().enumerate() {
                let definition = char_table.get(pg_grammar::chardef::CharDefId(char_def_id));
                let mut child = PatternNodeRow::new(root_id, Some(node_id), child_ordinal);
                match definition.kind() {
                    CharDefKind::Segment => {
                        child.kind = "phoneme";
                        child.phoneme_guid = definition.source_guid().map(str::to_string);
                    }
                    CharDefKind::Boundary => {
                        child.kind = "boundary";
                        child.boundary_guid = definition.source_guid().map(str::to_string);
                    }
                }
                child.token_text = Some(definition.xml_id().to_string());
                insert_pattern_node(tx, child)?;
            }
        }
    }
    Ok(node_id)
}

pub(super) fn insert_rule_patterns(
    tx: &Transaction<'_>,
    snapshot: &Snapshot,
) -> Result<(), FactsError> {
    for rule in &snapshot.phonology.rules {
        match rule {
            PhonologicalRule::Rewrite(rule) => {
                let guid = checked_guid(&rule.guid, "phonology.rule.guid")?;
                let lhs = insert_pattern_root(
                    tx,
                    "phonologicalRule",
                    &guid,
                    "rewrite_lhs",
                    0,
                    "authored",
                )?;
                insert_contexts(tx, lhs, &rule.structural_description)?;
                for (ordinal, rhs) in rule.right_hand_sides.iter().enumerate() {
                    let change = insert_pattern_root(
                        tx,
                        "phonologicalRule",
                        &guid,
                        "rewrite_sc",
                        ordinal,
                        "authored",
                    )?;
                    insert_contexts(tx, change, &rhs.structural_change)?;
                    link_rhs_root(tx, &guid, ordinal, "change_root_id", change)?;
                    if let Some(context) = &rhs.left_context {
                        let root = insert_pattern_root(
                            tx,
                            "phonologicalRule",
                            &guid,
                            "rewrite_left_context",
                            ordinal,
                            "authored",
                        )?;
                        insert_context(tx, root, None, 0, context)?;
                        link_rhs_root(tx, &guid, ordinal, "left_context_root_id", root)?;
                    }
                    if let Some(context) = &rhs.right_context {
                        let root = insert_pattern_root(
                            tx,
                            "phonologicalRule",
                            &guid,
                            "rewrite_right_context",
                            ordinal,
                            "authored",
                        )?;
                        insert_context(tx, root, None, 0, context)?;
                        link_rhs_root(tx, &guid, ordinal, "right_context_root_id", root)?;
                    }
                }
            }
            PhonologicalRule::Metathesis(rule) => {
                let guid = checked_guid(&rule.guid, "phonology.rule.guid")?;
                let root = insert_pattern_root(
                    tx,
                    "phonologicalRule",
                    &guid,
                    "metathesis_pattern",
                    0,
                    "authored",
                )?;
                insert_contexts(tx, root, &rule.structural_description)?;
            }
        }
    }
    Ok(())
}

/// The column is a literal from this module, never input, so formatting it into SQL is safe.
fn link_rhs_root(
    tx: &Transaction<'_>,
    rule_guid: &str,
    rhs_ordinal: usize,
    column: &str,
    root_id: i64,
) -> Result<(), FactsError> {
    crate::sql::execute(
        tx,
        &format!("UPDATE rewrite_rhs SET {column} = ?1 WHERE rule_guid = ?2 AND ordinal = ?3"),
        params![root_id, rule_guid, rhs_ordinal as i64],
    )?;
    Ok(())
}

fn insert_contexts(
    tx: &Transaction<'_>,
    root_id: i64,
    contexts: &[PhonContext],
) -> Result<(), FactsError> {
    for (ordinal, context) in contexts.iter().enumerate() {
        insert_context(tx, root_id, None, ordinal, context)?;
    }
    Ok(())
}

pub(crate) fn insert_context(
    tx: &Transaction<'_>,
    root_id: i64,
    parent_node_id: Option<i64>,
    ordinal: usize,
    context: &PhonContext,
) -> Result<i64, FactsError> {
    let mut row = PatternNodeRow::new(root_id, parent_node_id, ordinal);
    match context {
        PhonContext::Sequence { members } => {
            row.kind = "sequence";
            let node_id = insert_pattern_node(tx, row)?;
            for (child_ordinal, child) in members.iter().enumerate() {
                insert_context(tx, root_id, Some(node_id), child_ordinal, child)?;
            }
            return Ok(node_id);
        }
        PhonContext::Iteration { min, max, member } => {
            row.kind = "iteration";
            row.min = Some(i64::from(*min));
            row.max = (*max >= 0).then_some(i64::from(*max));
            let node_id = insert_pattern_node(tx, row)?;
            insert_context(tx, root_id, Some(node_id), 0, member)?;
            return Ok(node_id);
        }
        PhonContext::Segment { phoneme } => {
            row.kind = "phoneme";
            row.phoneme_guid = Some(phoneme.clone());
        }
        PhonContext::NaturalClass {
            natural_class,
            plus_variables,
            minus_variables,
        } => {
            row.kind = "naturalClass";
            row.natural_class_guid = Some(natural_class.clone());
            let node_id = insert_pattern_node(tx, row)?;
            insert_variables(tx, node_id, "plus", plus_variables)?;
            insert_variables(tx, node_id, "minus", minus_variables)?;
            return Ok(node_id);
        }
        PhonContext::Boundary { marker } => {
            row.kind = "boundary";
            row.boundary_guid = Some(marker.clone());
        }
        PhonContext::WordBoundary => row.kind = "wordBoundary",
        PhonContext::Variable => row.kind = "variable",
    }
    insert_pattern_node(tx, row)
}

fn insert_variables(
    tx: &Transaction<'_>,
    node_id: i64,
    polarity: &str,
    variables: &[String],
) -> Result<(), FactsError> {
    for (ordinal, feature_constraint_guid) in variables.iter().enumerate() {
        crate::sql::execute(
            tx,
            "INSERT INTO pattern_variable(node_id, polarity, ordinal, feature_constraint_guid) VALUES (?1, ?2, ?3, ?4)",
            params![node_id, polarity, ordinal as i64, feature_constraint_guid],
        )?;
    }
    Ok(())
}

struct PatternNodeRow<'a> {
    root_id: i64,
    parent_node_id: Option<i64>,
    ordinal: usize,
    kind: &'a str,
    min: Option<i64>,
    max: Option<i64>,
    phoneme_guid: Option<String>,
    natural_class_guid: Option<String>,
    boundary_guid: Option<String>,
    token_text: Option<String>,
}

impl<'a> PatternNodeRow<'a> {
    fn new(root_id: i64, parent_node_id: Option<i64>, ordinal: usize) -> Self {
        Self {
            root_id,
            parent_node_id,
            ordinal,
            kind: "sequence",
            min: None,
            max: None,
            phoneme_guid: None,
            natural_class_guid: None,
            boundary_guid: None,
            token_text: None,
        }
    }
}

fn insert_pattern_node(tx: &Transaction<'_>, row: PatternNodeRow<'_>) -> Result<i64, FactsError> {
    crate::sql::execute(
        tx,
        "INSERT INTO pattern_node(root_id, parent_node_id, ordinal, kind, min, max, phoneme_guid, natural_class_guid, boundary_guid, token_text) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        params![
            row.root_id,
            row.parent_node_id,
            row.ordinal as i64,
            row.kind,
            row.min,
            row.max,
            row.phoneme_guid,
            row.natural_class_guid,
            row.boundary_guid,
            row.token_text
        ],
    )?;
    Ok(tx.last_insert_rowid())
}

pub(crate) fn insert_pattern_root(
    tx: &Transaction<'_>,
    owner_kind: &str,
    owner_guid: &str,
    role: &str,
    ordinal: usize,
    source_kind: &str,
) -> Result<i64, FactsError> {
    crate::sql::execute(
        tx,
        "INSERT INTO pattern_root(owner_kind, owner_guid, role, ordinal, source_kind) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![owner_kind, owner_guid, role, ordinal as i64, source_kind],
    )?;
    Ok(tx.last_insert_rowid())
}
