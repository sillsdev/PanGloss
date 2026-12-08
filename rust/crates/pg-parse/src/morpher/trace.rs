//! Trace plumbing shared by the parse and generate paths: the parser-work meter hook, cut records and rich-trace surface rendering.

use super::*;

pub(super) fn consume_parser_work(
    stats: Option<&StatsCollector>,
    category: ParserWork,
    stratum: StratumId,
    direction: Direction,
) -> bool {
    stats.map_or_else(pg_fst::work::consume, |stats| {
        stats.consume_parser(category, stratum, direction)
    })
}

/// Record `w` as abandoned by the ceiling that stopped the search, so the path is never silently dropped.
pub(super) fn record_cut(
    recorder: Option<&dyn pg_rules::observations::Recorder>,
    budget: &pg_rules::stratum::WordBudget,
    w: &Word,
) {
    if let (Some(recorder), Some(cause)) = (recorder, budget.cut_cause()) {
        recorder.record_terminal(
            w,
            Decision::Cut {
                cause,
                stratum: w.stratum,
            },
        );
    }
}

/// Record that the ceiling stopped the search before the stratum's next word was chosen, so no path holds the cut.
pub(super) fn record_stratum_cut(
    recorder: Option<&dyn pg_rules::observations::Recorder>,
    budget: &pg_rules::stratum::WordBudget,
    stratum: StratumId,
) {
    if let (Some(recorder), Some(cause)) = (recorder, budget.cut_cause()) {
        recorder.record(Decision::Cut { cause, stratum });
    }
}

pub(super) fn diagnostic_surface(
    grammar: &Grammar,
    word: &Word,
    trace: &TreeTraceSink,
) -> (String, Vec<String>) {
    let Some(stratum) = grammar.strata.get(word.stratum.0 as usize) else {
        return (
            String::new(),
            vec!["surface display limit: output stratum has no character table".to_string()],
        );
    };
    let Some(table) = grammar.char_tables.get(stratum.table.0 as usize) else {
        return (
            String::new(),
            vec![
                "surface display limit: output stratum character table is unavailable".to_string(),
            ],
        );
    };
    let ordinary = surface::to_plain_string(table, &word.shape, false);
    let mut notes = Vec::new();
    let mut spellings = std::collections::BTreeMap::new();
    for index in 0..word.shape.len() {
        if word.shape.kind(index) != pg_shape::NodeKind::Segment {
            continue;
        }
        let char_def = word.shape.char_def(index);
        if char_def == pg_shape::NO_CHAR_DEF || char_def as usize >= table.len() {
            continue;
        }
        if let Some(representation) = table
            .get(pg_grammar_model::chardef::CharDefId(char_def))
            .representations()
            .first()
        {
            spellings.insert(index, representation.clone());
        }
    }
    let Some(root) = trace.root() else {
        return (
            ordinary,
            vec!["surface display limit: the synthesis trace has no root".to_string()],
        );
    };
    let mut trace_nodes = Vec::new();
    collect_trace_nodes(trace, root, &mut trace_nodes);
    let mut found_output = false;
    let mut conflicting_spellings = std::collections::BTreeSet::new();
    for node in trace_nodes {
        if node.type_ != TraceType::PhonologicalRuleSynthesis {
            continue;
        }
        let TraceSource::PhonRule(rule_id) = node.source else {
            continue;
        };
        let (Some(input), Some(output)) = (node.input.as_ref(), node.output.as_ref()) else {
            continue;
        };
        if output.shape != word.shape {
            continue;
        }
        found_output = true;
        if input.shape.len() != output.shape.len() {
            notes.push(
                "surface display limit: an applied rule changed shape length and its output spellings could not be aligned".to_string(),
            );
            spellings.clear();
            continue;
        }
        let changed: Vec<_> = (0..output.shape.len())
            .filter(|&index| {
                input.shape.kind(index) == pg_shape::NodeKind::Segment
                    && output.shape.kind(index) == pg_shape::NodeKind::Segment
                    && output.shape.char_def(index) == pg_shape::NO_CHAR_DEF
                    && (input.shape.char_def(index) != output.shape.char_def(index)
                        || input.shape.node_lanes(index) != output.shape.node_lanes(index))
            })
            .collect();
        if changed.is_empty() {
            continue;
        }
        let Some((rule_table, rhs)) = exact_rewrite_rhs(grammar, rule_id, node.subrule_index)
        else {
            notes.push(
                "surface display limit: an applied rule changed an underspecified segment without a literal output spelling".to_string(),
            );
            continue;
        };
        if rule_table != stratum.table {
            notes.push(
                "surface display limit: the rule and output use different character tables, so the literal output spelling cannot be carried forward".to_string(),
            );
            continue;
        }
        if rhs.is_empty() || (rhs.len() != 1 && rhs.len() != changed.len()) {
            notes.push(
                "surface display limit: the applied rule's literal output cannot be aligned to every changed segment".to_string(),
            );
            continue;
        }
        for (index, target_id) in changed.iter().zip(rhs.iter().cycle()) {
            let representation = table
                .get(pg_grammar_model::chardef::CharDefId(*target_id))
                .representations()
                .first();
            let Some(representation) = representation else {
                notes.push(
                    "surface display limit: an applied rule's output phoneme has no representation"
                        .to_string(),
                );
                continue;
            };
            if conflicting_spellings.contains(index) {
                continue;
            }
            if spellings
                .get(index)
                .is_some_and(|existing| existing != representation)
            {
                spellings.remove(index);
                conflicting_spellings.insert(*index);
            } else {
                spellings.insert(*index, representation.clone());
            }
        }
    }
    if !conflicting_spellings.is_empty() {
        notes.push(
            "surface display limit: matching trace paths assign different literal spellings to the same output segment".to_string(),
        );
    }

    let (rendered, unresolved) = surface::to_diagnostic_string(table, &word.shape, &spellings);
    if !found_output && unresolved {
        notes.push(
            "surface display limit: the synthesis trace has no applied-rule snapshot for this final shape".to_string(),
        );
    }
    if rendered != ordinary {
        notes.push(format!(
            "the ordinary surface renderer displays {ordinary:?}; the finding uses the exact applied-rule spelling {rendered:?}"
        ));
    }
    if unresolved {
        notes.push(format!(
            "surface display limit: the rule trace leaves an ambiguous segment; its ordinary first-match rendering is {ordinary:?}"
        ));
    }
    (rendered, notes)
}

pub(super) fn collect_trace_nodes(
    trace: &TreeTraceSink,
    current: TraceHandle,
    nodes: &mut Vec<TraceNode>,
) {
    let node = trace.node(current);
    nodes.push(node.clone());
    for child in node.children {
        collect_trace_nodes(trace, child, nodes);
    }
}

pub(super) fn exact_rewrite_rhs(
    grammar: &Grammar,
    rule_id: pg_grammar_model::model::PRuleId,
    subrule_index: Option<i32>,
) -> Option<(pg_grammar_model::model::TableId, Vec<u32>)> {
    let subrule = match grammar.prules.get(rule_id.0 as usize)? {
        PhonRuleDef::Rewrite(rule) => rule.subrules.get(subrule_index? as usize)?,
        PhonRuleDef::Metathesis(_) => return None,
    };
    let table_id = grammar
        .strata
        .iter()
        .find(|stratum| stratum.prules.contains(&rule_id))?
        .table;
    let mut char_defs = Vec::new();
    for node in &subrule.rhs.nodes {
        match node {
            PatternNode::CharDef(id) => char_defs.push(id.0),
            PatternNode::Segments { shape, .. } => {
                for (_, kind, char_def, _) in shape.shape.interior() {
                    if kind == pg_shape::NodeKind::Segment {
                        if char_def == pg_shape::NO_CHAR_DEF {
                            return None;
                        }
                        char_defs.push(char_def);
                    }
                }
            }
            _ => return None,
        }
    }
    Some((table_id, char_defs))
}

#[cfg(test)]
mod tests;
