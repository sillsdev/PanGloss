//! The warnings an HC XML load reports for what it dropped.

use hashbrown::HashMap;

use crate::model::*;

/// The subject for an HC XML object: its id is a GUID only when it parses as one, else it is the name.
fn xml_subject(class: pg_snapshot::FwClass, xml_id: &str) -> pg_snapshot::FwObjectRef {
    let subject = pg_snapshot::FwObjectRef::new(class);
    match pg_snapshot::canonical_guid(xml_id) {
        Some(guid) => subject.guid(guid),
        None => subject.name(xml_id),
    }
}

/// One warning per character definition an HC XML load skipped for a duplicate representation, with the codes the FieldWorks path uses.
pub fn char_def_skip_warnings(grammar: &Grammar) -> Vec<pg_snapshot::Warning> {
    use crate::chardef::CharDefKind;
    use pg_snapshot::ImportWarningCode;
    let mut warnings: Vec<pg_snapshot::Warning> = grammar
        .char_tables
        .iter()
        .flat_map(|table| table.skipped_duplicates())
        .map(|skip| {
            let (code, what) = match skip.kind {
                CharDefKind::Segment => (ImportWarningCode::PhonemeNfdCollision, "phoneme"),
                CharDefKind::Boundary => {
                    (ImportWarningCode::BoundaryNfdCollision, "boundary marker")
                }
            };
            pg_snapshot::Warning::new(
                code,
                format!(
                    "{what} {:?}: representation {:?} is already claimed by {:?}; skipped",
                    skip.xml_id, skip.representation, skip.claimed_by
                ),
            )
        })
        .collect();
    warnings.extend(grammar.skipped_class_members.iter().map(|m| {
        pg_snapshot::Warning::new(
            ImportWarningCode::NatclassSegmentsMemberUnresolved,
            format!(
                "natural class {:?}: member {:?} was skipped for a duplicate representation; the whole class is dropped",
                m.class_xml_id, m.definition_xml_id
            ),
        )
    }));
    let mut per_rule: HashMap<&str, usize> = HashMap::new();
    warnings.extend(grammar.skipped_pattern_nodes.iter().map(|n| {
        let ordinal = per_rule.entry(n.rule_xml_id.as_str()).or_insert(0);
        *ordinal += 1;
        let class = if n.rule_kind == "metathesis" {
            pg_snapshot::FwClass::PhMetathesisRule
        } else {
            pg_snapshot::FwClass::PhRegularRule
        };
        pg_snapshot::Warning::new(
            ImportWarningCode::RuleNodeDropped,
            format!(
                "phonological rule {:?}, dropped node {}: the pattern node naming {:?} is left out because it names no loaded definition (never defined, skipped for a duplicate representation, or a dropped class)",
                n.rule_xml_id, ordinal, n.referenced_xml_id
            ),
        )
        .with_subject(
            xml_subject(class, &n.rule_xml_id).field(format!("dropped node {ordinal}")),
        )
    }));
    warnings.extend(grammar.skipped_allomorph_parts.iter().map(|part| {
        let (code, what) = if part.kind == "environment" {
            (ImportWarningCode::EnvironmentInvalid, "environment")
        } else {
            (ImportWarningCode::AllomorphProcessBuildFailed, "allomorph")
        };
        pg_snapshot::Warning::new(
            code,
            format!(
                "{what} {:?} is dropped: it names {:?}, which names no loaded definition (never defined, skipped for a duplicate representation, or a dropped class)",
                part.xml_id, part.referenced_xml_id
            ),
        )
        .with_subject(xml_subject(
            if part.kind == "environment" {
                pg_snapshot::FwClass::PhEnvironment
            } else {
                pg_snapshot::FwClass::MoForm
            },
            &part.xml_id,
        ))
    }));
    warnings.extend(
        grammar
            .skipped_prules
            .iter()
            .filter(|rule| rule.reason.contains("duplicate representation"))
            .map(|rule| {
                pg_snapshot::Warning::new(
                    ImportWarningCode::RuleBuildFailed,
                    format!(
                        "phonological rule {:?} was dropped: {}",
                        rule.guid, rule.reason
                    ),
                )
            }),
    );
    warnings
}

/// One warning per listed class the parser matches more widely than its list: the class, the extra sounds, and where it is used.
pub fn widened_class_warnings(grammar: &Grammar) -> Vec<pg_snapshot::Warning> {
    let [table] = grammar.char_tables.as_slice() else {
        return Vec::new();
    };
    let spelled = |ids: &[crate::chardef::CharDefId]| {
        let first: Vec<&str> = ids
            .iter()
            .filter_map(|&id| table.get(id).representations().first())
            .map(String::as_str)
            .collect();
        first.join(" ")
    };
    grammar
        .natural_classes
        .iter()
        .enumerate()
        .filter_map(|(index, class)| {
            let members = || crate::segment::nat_class_member_ids(table, class);
            let (listed, also): (Vec<_>, Vec<_>) = match &class.kind {
                NaturalClassKind::SharedFeatures { listed, .. } => (
                    listed.clone(),
                    members()
                        .into_iter()
                        .filter(|id| !listed.contains(id))
                        .collect(),
                ),
                // Only a list of featureless sounds beside featured ones mixes the two (see `compile::natclass`).
                NaturalClassKind::Segments(ids)
                    if ids.iter().all(|&id| {
                        table.get(id).kind() == crate::chardef::CharDefKind::Segment
                    }) =>
                {
                    ids.iter()
                        .partition(|&&id| !table.get(id).has_authored_features())
                }
                _ => return None,
            };
            if listed.is_empty() || also.is_empty() {
                return None;
            }
            let users = crate::compile::natclass_users(grammar, NatClassId(index as u32));
            let users = if users.is_empty() {
                String::new()
            } else {
                format!("; used in {}", users.join(", "))
            };
            let name = class.name.as_deref().unwrap_or(&class.xml_id);
            Some(
                pg_snapshot::Warning::new(
                    pg_snapshot::ImportWarningCode::NatclassMatchesUnlisted,
                    format!(
                        "natural class {name:?} lists {}; the parser also matches {}, which fit the feature values of the listed sounds{users}",
                        spelled(&listed),
                        spelled(&also),
                    ),
                )
                .with_subject(xml_subject(pg_snapshot::FwClass::PhNaturalClass, &class.xml_id)),
            )
        })
        .collect()
}
