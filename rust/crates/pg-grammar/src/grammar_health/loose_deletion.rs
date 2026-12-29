//! `grammar.rule.loose-deletion`: a deletion whose input class is no tighter than its neighbour.

use super::code::GrammarHealthCode;
use super::diagnostic::GrammarHealthDiagnostic;
use super::subject_builders::make_subject;
use crate::chardef::{CharDef, CharDefId, CharDefKind, CharDefTable};
use crate::model::{
    Grammar, NatClassId, NaturalClass, NaturalClassKind, PatternNode, PhonRuleDef, RewriteRuleDef,
    SimpleContext,
};
use pg_snapshot::{FwClass, FwObjectRef};
use std::collections::BTreeSet;

/// Which side of the deleted segment the unconstrained neighbour is on.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Side {
    After,
    Before,
}

pub(super) fn check(
    grammar: &Grammar,
    fieldworks_project: Option<&str>,
    diagnostics: &mut Vec<GrammarHealthDiagnostic>,
) {
    let mut seen = BTreeSet::new();
    for stratum in &grammar.strata {
        let Some(table) = grammar.char_tables.get(stratum.table.0 as usize) else {
            continue;
        };
        for &rule_id in &stratum.prules {
            if !seen.insert(rule_id) {
                continue;
            }
            let Some(PhonRuleDef::Rewrite(rule)) = grammar.prules.get(rule_id.0 as usize) else {
                continue;
            };
            let findings = loose_sides(grammar, table, rule);
            if findings.is_empty() {
                continue;
            }
            let subject = rule_subject(rule_id.0, rule, fieldworks_project);
            for (side, input, neighbour) in findings {
                diagnostics.push(GrammarHealthDiagnostic::checked(
                    GrammarHealthCode::LooseDeletion,
                    message(&subject.title, side, &input, &neighbour),
                    vec![subject.clone()],
                ));
            }
        }
    }
}

/// One `(side, input class name, neighbour class name)` per distinct loose side across the rule's right-hand sides.
fn loose_sides(
    grammar: &Grammar,
    table: &CharDefTable,
    rule: &RewriteRuleDef,
) -> BTreeSet<(Side, String, String)> {
    let mut out = BTreeSet::new();
    let [PatternNode::Context(input)] = rule.lhs.nodes.as_slice() else {
        return out;
    };
    let input_class = class_of(grammar, input);
    let Some(input_class) = input_class else {
        return out;
    };
    let mut input_members: Option<Vec<CharDefId>> = None;
    for sub in &rule.subrules {
        if !sub.rhs.nodes.is_empty() {
            continue;
        }
        let neighbours = [
            (
                Side::After,
                sub.left_env.as_ref().and_then(|p| p.nodes.last()),
            ),
            (
                Side::Before,
                sub.right_env.as_ref().and_then(|p| p.nodes.first()),
            ),
        ];
        for (side, node) in neighbours {
            let Some(PatternNode::Context(neighbour)) = node else {
                continue;
            };
            let Some(neighbour_class) = class_of(grammar, neighbour) else {
                continue;
            };
            if shares_variable(input, neighbour) {
                continue;
            }
            let members = input_members.get_or_insert_with(|| members_of(table, input_class));
            if members.len() < 2 {
                break;
            }
            let wider = members_of(table, neighbour_class);
            if members.iter().all(|id| wider.contains(id)) {
                out.insert((side, class_name(input_class), class_name(neighbour_class)));
            }
        }
    }
    out
}

fn class_of<'a>(grammar: &'a Grammar, context: &SimpleContext) -> Option<&'a NaturalClass> {
    let NatClassId(index) = context.nat_class;
    grammar.natural_classes.get(index as usize)
}

fn shares_variable(a: &SimpleContext, b: &SimpleContext) -> bool {
    a.vars.iter().any(|x| b.vars.iter().any(|y| x.var == y.var))
}

/// The segments a class admits, by the same test the parser's class match uses.
fn members_of(table: &CharDefTable, class: &NaturalClass) -> Vec<CharDefId> {
    table
        .iter()
        .filter(|(id, def)| def.kind() == CharDefKind::Segment && admits(class, *id, def))
        .map(|(id, _)| id)
        .collect()
}

fn admits(class: &NaturalClass, id: CharDefId, def: &CharDef) -> bool {
    match &class.kind {
        NaturalClassKind::Segments(ids) => ids.contains(&id),
        NaturalClassKind::Feature(pairs) | NaturalClassKind::SharedFeatures { pairs, .. } => {
            pairs.iter().all(|&(feature, bits)| {
                def.feature_lanes()
                    .get(feature.0 as usize)
                    .is_some_and(|&lane| lane & bits.0 != 0)
            })
        }
    }
}

fn class_name(class: &NaturalClass) -> String {
    class
        .name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .unwrap_or("an unnamed class")
        .to_string()
}

fn rule_subject(
    index: u32,
    rule: &RewriteRuleDef,
    fieldworks_project: Option<&str>,
) -> crate::grammar_health::subject::GrammarHealthSubject {
    let title = rule
        .name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .unwrap_or("Unnamed phonological rule")
        .to_string();
    let mut source = FwObjectRef::new(FwClass::PhRegularRule);
    if is_guid(&rule.xml_id) {
        source = source.guid(rule.xml_id.clone());
    }
    make_subject(
        source,
        title,
        None,
        format!("prule#{index}:{}", rule.xml_id),
        fieldworks_project,
    )
}

fn is_guid(text: &str) -> bool {
    let groups: Vec<&str> = text.split('-').collect();
    groups.len() == 5
        && groups
            .iter()
            .zip([8, 4, 4, 4, 12])
            .all(|(group, len)| group.len() == len && group.bytes().all(|b| b.is_ascii_hexdigit()))
}

fn message(rule: &str, side: Side, input: &str, neighbour: &str) -> String {
    let position = match side {
        Side::After => "after",
        Side::Before => "before",
    };
    format!(
        "Rule '{rule}' deletes any member of {input} {position} any member of {neighbour}, not only an identical one (a geminate); during parsing this restores a member of {input} at every such position. If you mean geminates, write one right-hand side per consonant (k → ∅ / k __), or use phonological features with a variable."
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::featsys::FlatIndex;
    use crate::model::{AlphaVar, VarId};

    const XML: &str = include_str!("loose_deletion_fixture.xml");

    fn findings() -> Vec<(String, String)> {
        let grammar = crate::load(XML).expect("fixture loads");
        let mut diagnostics = Vec::new();
        check(&grammar, None, &mut diagnostics);
        diagnostics
            .iter()
            .map(|d| (d.subjects[0].title.clone(), d.message.clone()))
            .collect()
    }

    fn titles() -> Vec<String> {
        let mut titles: Vec<String> = findings().into_iter().map(|(title, _)| title).collect();
        titles.sort();
        titles
    }

    #[test]
    fn fires_for_loose_list_feature_and_wider_neighbour_classes() {
        assert_eq!(
            titles(),
            [
                "feature class after itself",
                "list class after itself",
                "list class before anything",
            ]
        );
    }

    #[test]
    fn stays_quiet_for_tight_rules() {
        let titles = titles();
        for quiet in [
            "feature class tied by a variable",
            "one consonant after itself",
            "single-member class after a class",
            "class after a narrower class",
            "class after a disjoint class",
            "class changes rather than deletes",
        ] {
            assert!(!titles.iter().any(|t| t == quiet), "{quiet} fired");
        }
    }

    #[test]
    fn message_says_what_the_rule_does_and_how_to_fix_it() {
        let findings = findings();
        let (_, message) = findings
            .iter()
            .find(|(title, _)| title == "list class after itself")
            .expect("fires");
        assert_eq!(
            message,
            "Rule 'list class after itself' deletes any member of Stop after any member of Stop, not only an identical one (a geminate); during parsing this restores a member of Stop at every such position. If you mean geminates, write one right-hand side per consonant (k \u{2192} \u{2205} / k __), or use phonological features with a variable."
        );
        let (_, before) = findings
            .iter()
            .find(|(title, _)| title == "list class before anything")
            .expect("fires");
        assert!(before.contains("deletes any member of Stop before any member of Any"));
    }

    #[test]
    fn a_shared_variable_links_input_and_neighbour() {
        let var = |n| AlphaVar {
            feature: FlatIndex(0),
            var: VarId(n),
            plus: true,
        };
        let context = |vars| SimpleContext {
            nat_class: NatClassId(0),
            vars,
        };
        assert!(shares_variable(
            &context(vec![var(1)]),
            &context(vec![var(1)])
        ));
        assert!(!shares_variable(
            &context(vec![var(1)]),
            &context(vec![var(2)])
        ));
        assert!(!shares_variable(&context(vec![]), &context(vec![var(1)])));
    }

    #[test]
    fn the_finding_is_a_registered_warning_with_a_rule_subject() {
        let grammar = crate::load(XML).expect("fixture loads");
        let diagnostics = super::super::check_grammar_health_diagnostics(&grammar).unwrap();
        let hits: Vec<_> = diagnostics
            .iter()
            .filter(|d| d.code == GrammarHealthCode::LooseDeletion)
            .collect();
        assert_eq!(hits.len(), 3);
        assert_eq!(hits[0].level, pg_snapshot::DiagnosticLevel::Warning);
        assert_eq!(hits[0].subjects[0].kind, FwClass::PhRegularRule);
    }
}
