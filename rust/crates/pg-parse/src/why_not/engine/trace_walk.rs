//! Reading the trace tree: collecting its nodes and failed nodes, and telling whether anything in it is more than a plain pattern miss.

use pg_rules::trace::{FailureReason, TraceHandle, TraceNode, TraceType, TreeTraceSink};

pub(super) fn collect_nodes(sink: &TreeTraceSink, at: TraceHandle, out: &mut Vec<TraceNode>) {
    let node = sink.node(at);
    for &child in &node.children {
        collect_nodes(sink, child, out);
    }
    out.push(node);
}

pub(super) fn collect_failed(sink: &TreeTraceSink, at: TraceHandle, out: &mut Vec<TraceNode>) {
    let node = sink.node(at);
    for &child in &node.children {
        collect_failed(sink, child, out);
    }
    if node.type_ == TraceType::Failed && node.failure_reason.is_some() && node.output.is_some() {
        out.push(node);
    }
}

/// What in the trace is more than a plain analysis-side miss; `no_morph_match` needs there to be none.
pub(super) fn other_stop(sink: &TreeTraceSink) -> Option<String> {
    /// Whether the trace names a blocked allomorph, which explains the partial parse it leaves behind.
    fn names_blocked_allomorph(sink: &TreeTraceSink, at: TraceHandle) -> bool {
        let node = sink.node(at);
        node.failure_reason == Some(FailureReason::DisjunctiveAllomorph)
            || node
                .children
                .iter()
                .any(|&child| names_blocked_allomorph(sink, child))
    }
    fn walk(sink: &TreeTraceSink, at: TraceHandle, blocked: bool) -> Option<String> {
        let node = sink.node(at);
        if node.type_ == TraceType::Blocked {
            return Some("a derivation blocked by a family member".to_string());
        }
        if let Some(reason) = node.failure_reason {
            if !(blocked && reason == FailureReason::PartialParse)
                && !matches!(
                    reason,
                    FailureReason::Pattern
                        | FailureReason::HeadPattern
                        | FailureReason::NonHeadPattern
                        | FailureReason::AllomorphNotApplicable
                )
            {
                return Some(format!("a derivation stopped with {reason:?}"));
            }
        } else if node.type_ == TraceType::Failed {
            return Some("a failed derivation".to_string());
        }
        node.children
            .iter()
            .find_map(|&child| walk(sink, child, blocked))
    }
    let root = sink.root()?;
    walk(sink, root, names_blocked_allomorph(sink, root))
}

#[cfg(test)]
mod tests {
    use super::super::test_support::*;
    use super::*;
    use pg_grammar_model::model::{LexEntryId, MRuleId};
    use pg_rules::trace::TraceSink;

    #[test]
    fn a_blocked_node_alone_is_another_cause() {
        let sink = TreeTraceSink::new();
        let root = sink.analyze_word(&word());
        sink.blocked(root, MRuleId(0), &word(), LexEntryId(0));
        assert!(other_stop(&sink).is_some_and(|s| s.contains("blocked")));
    }

    #[test]
    fn plain_pattern_misses_are_not_another_cause() {
        let sink = TreeTraceSink::new();
        let root = sink.analyze_word(&word());
        sink.failed(root, &word(), FailureReason::Pattern);
        assert_eq!(other_stop(&sink), None);
    }
}
