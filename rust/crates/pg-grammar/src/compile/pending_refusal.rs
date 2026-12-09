//! Refusals whose severity waits on reachability: a co-occurrence or constraint refusal on a rule that compaction may still remove as dead code.

use pg_snapshot::{
    ConversionIssue, ImportWarningCode, InventoryKey, IssueClass, SelectionRecorder,
};

use crate::model::MRuleId;

use super::ctx::Ctx;
use super::warnings;

/// A selected constraint issue whose owning rule may be removed by reachability compaction.
pub(crate) struct PendingRuleRefusal {
    pub(super) key: InventoryKey,
    pub(super) issue: ConversionIssue,
    /// Every rule that keeps the refusal live; it is dead code only when all of them are removed.
    pub(super) mrules: Vec<MRuleId>,
}

impl PendingRuleRefusal {
    pub(super) fn unreachable(mut self, reason: &str) -> Self {
        self.issue.class = IssueClass::UnreachableInGrammar;
        self.issue.fatal = false;
        self.issue.message.push_str("; ");
        self.issue.message.push_str(reason);
        self
    }
}

/// Resolves [`PendingRuleRefusal`] severity from the reachability owner's removed-rule facts.
pub(super) fn resolve_pending_rule_refusals(
    recorder: &mut SelectionRecorder,
    pending: Vec<PendingRuleRefusal>,
    removed_mrules: &[u32],
) {
    for refusal in pending {
        let refusal = if refusal.mrules.iter().all(|m| removed_mrules.contains(&m.0)) {
            refusal.unreachable("owning rule is unreachable after reachability compaction")
        } else {
            refusal
        };
        recorder.rejected(refusal.key, refusal.issue);
    }
}

impl Ctx<'_> {
    pub(crate) fn abandon_rule_refusals_since(&self, start: usize, reason: &str) {
        let pending: Vec<_> = self
            .pending_rule_refusals
            .borrow_mut()
            .drain(start..)
            .collect();
        let mut recorder = self.recorder.borrow_mut();
        for refusal in pending {
            let refusal = refusal.unreachable(reason);
            recorder.rejected(refusal.key, refusal.issue);
        }
    }

    /// As [`Ctx::refuse`] for an affix-owned co-occurrence primary, deferring fatal or not to `resolve_pending_rule_refusals`.
    pub(crate) fn defer_cooccurrence_refusal(
        &self,
        key: InventoryKey,
        code: ImportWarningCode,
        class: IssueClass,
        message: String,
        mrules: Vec<MRuleId>,
    ) {
        let source = warnings::source_for_key(self.snapshot, &key);
        self.defer_rule_refusal(
            key,
            ConversionIssue {
                code,
                class,
                source,
                fatal: true,
                message,
            },
            mrules,
        );
    }

    pub(crate) fn defer_rule_refusal(
        &self,
        key: InventoryKey,
        issue: ConversionIssue,
        mrules: Vec<MRuleId>,
    ) {
        self.pending_rule_refusals
            .borrow_mut()
            .push(PendingRuleRefusal { key, issue, mrules });
    }
}
