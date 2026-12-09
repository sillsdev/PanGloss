//! The read-only context every compile owner shares, with the recorder, rejection and inventory helpers they publish through.

use std::cell::RefCell;
use std::collections::BTreeMap;

use hashbrown::HashMap;

use pg_snapshot::{
    ConversionIssue, ImportWarningCode, InventoryKey, IssueClass, SelectionRecorder, Snapshot,
    SourceRef,
};

use crate::chardef::{CharDefId, CharDefTable};
use crate::featsys::PhonFeatureSystem;
use crate::model::*;

use super::gates::GateOutcomes;
use super::inventory::{self, Lineage, LineageTarget};
use super::pending_refusal::PendingRuleRefusal;
use super::{
    environment, features, mpr, msa_merge, warnings, AllomorphGateOutcome, EnvironmentResolution,
};

// Shared read-only context + mutable accumulator (mirrors `crate::load`'s `Ro`/`Acc` split).

/// Read-only tables built once, up front, and shared by every later compilation phase.
pub(crate) struct Ctx<'a> {
    pub snapshot: &'a Snapshot,
    pub phon: &'a PhonFeatureSystem,
    pub table: &'a CharDefTable,
    pub table_id: TableId,
    pub natclass_by_guid: &'a HashMap<String, NatClassId>,
    pub natclass_by_name: &'a HashMap<String, NatClassId>,
    pub natural_class_defs: &'a [NaturalClass],
    pub any_nc: NatClassId,
    pub null_bdry: CharDefId,
    pub morph_bdry: CharDefId,
    pub phoneme_of: &'a HashMap<String, CharDefId>,
    pub boundary_of: &'a HashMap<String, CharDefId>,
    /// Phonemes and boundary markers dropped for a duplicate representation; a loss that names one never refuses the load.
    pub duplicate_skipped: &'a hashbrown::HashSet<String>,
    /// Set when a lookup just failed on a definition skipped for a duplicate representation; the next rejection consumes it and is then not fatal.
    pub(super) skip_reference_pending: std::cell::Cell<bool>,
    /// Pattern nodes dropped for a skipped reference while the current rule is built; `rules::build` reports them against that rule.
    pub(crate) dropped_nodes: RefCell<Vec<String>>,
    pub syn: &'a SynFeatureSystem,
    pub pos: &'a features::PosTable,
    pub stem_name_by_guid: &'a HashMap<String, StemNameId>,
    pub mpr: &'a mpr::MprTables,
    /// Every declared environment, by guid — resolved lazily wherever an allomorph/MSA references one.
    pub env_by_guid: &'a HashMap<&'a str, &'a pg_snapshot::phonology::Environment>,
    pub environment_resolutions: RefCell<BTreeMap<String, EnvironmentResolution>>,
    pub default_vernacular_ws: Option<String>,
    pub default_analysis_ws: Option<String>,
    /// The snapshot-to-grammar selection recorder every owner below writes its considered/selected/represented/rejected/synthesized calls into; behind a `RefCell` since `Ctx` itself is shared by shared reference everywhere.
    pub recorder: RefCell<SelectionRecorder>,
    /// Rich source facts published by the deciding owner, supplementing the coarse inventory issue.
    pub owner_warnings: RefCell<Vec<pg_snapshot::Warning>>,
    /// Which owner published which `represented` keys, read only by `inventory::finalize`.
    pub lineage: RefCell<Lineage>,
    /// Refusals on affix-owned rules, left open until reachability compaction says whether the rule survives.
    pub pending_rule_refusals: RefCell<Vec<PendingRuleRefusal>>,
    /// Per-gate effects the owners that read each allomorph's gates actually applied.
    pub allomorph_gates: RefCell<GateOutcomes>,
    /// Which MSA each loader site loads in an MSA's place under `<HC><MergeMSAs>`.
    pub msa_merge: &'a msa_merge::MsaMerge<'a>,
}

impl Ctx<'_> {
    pub(crate) fn environment_resolution(
        &self,
        env: &pg_snapshot::phonology::Environment,
    ) -> EnvironmentResolution {
        if let Some(result) = self.environment_resolutions.borrow().get(&env.guid) {
            return result.clone();
        }
        let result =
            environment::resolve_environment_expression(&env.guid, &env.representation, self);
        if let Some(token) = result
            .class_tokens
            .iter()
            .find(|token| token.natural_class_index.is_none())
        {
            self.owner_warnings.borrow_mut().push(
                pg_snapshot::Warning::new(
                    ImportWarningCode::EnvironmentMissingNaturalClass,
                    format!(
                        "Environment {:?} names nonexistent natural class {}; the entire environment is discarded, as in FieldWorks and C# HermitCrab.",
                        env.representation, token.token_text
                    ),
                )
                .with_subject(
                    pg_snapshot::FwObjectRef::new(pg_snapshot::FwClass::PhEnvironment)
                        .guid(env.guid.clone())
                        .name(env.representation.clone())
                        .field("StringRepresentation"),
                ),
            );
        }
        self.environment_resolutions
            .borrow_mut()
            .insert(env.guid.clone(), result.clone());
        result
    }

    /// Records an attachment/expansion/setting `key` as sourced (object identities are seeded once in `inventory::seed_authored_from_snapshot` instead).
    pub(crate) fn authored(&self, key: InventoryKey) {
        self.recorder.borrow_mut().authored(key);
    }

    pub(crate) fn considered(&self, key: InventoryKey) {
        self.recorder.borrow_mut().considered(key);
    }

    pub(crate) fn selected(&self, key: InventoryKey) {
        self.recorder.borrow_mut().selected(key);
    }

    pub(crate) fn represented(&self, key: InventoryKey) {
        self.recorder.borrow_mut().represented(key);
    }

    pub(crate) fn represented_with_effective_value(
        &self,
        key: InventoryKey,
        effective_value_json: String,
    ) {
        self.recorder
            .borrow_mut()
            .represented_with_effective_value(key, effective_value_json);
    }

    pub(crate) fn synthesized(&self, key: InventoryKey) {
        self.recorder.borrow_mut().synthesized(key);
    }

    pub(crate) fn record_load_decision(&self, draft: pg_snapshot::LoadDecisionDraft) {
        self.recorder.borrow_mut().record_load_decision(draft);
    }

    /// Whether this compile is grammar-only, so loops whose sole effect is recording inventory can be skipped.
    pub(crate) fn is_lean(&self) -> bool {
        self.recorder.borrow().is_lean()
    }

    pub(crate) fn has_load_decision(&self, key: &InventoryKey) -> bool {
        self.recorder
            .borrow()
            .has_load_decision(key, pg_snapshot::LoadPipelineStage::Compile)
    }

    pub(crate) fn not_considered(&self, key: InventoryKey, reason: pg_snapshot::LoadReasonCode) {
        self.not_considered_in_context(key, String::new(), reason);
    }

    pub(crate) fn not_considered_in_context(
        &self,
        key: InventoryKey,
        context: String,
        reason: pg_snapshot::LoadReasonCode,
    ) {
        self.recorder
            .borrow_mut()
            .not_considered(key, context, reason);
    }

    /// As [`Ctx::represented`], but publishes `key` into the lineage under `target` so compaction can revoke it by name.
    pub(crate) fn represent_via(&self, target: LineageTarget, key: InventoryKey) {
        inventory::represent_via(
            &mut self.recorder.borrow_mut(),
            &mut self.lineage.borrow_mut(),
            target,
            key,
        );
    }

    /// Records a nonfatal issue at the selected inventory owner.
    pub(crate) fn reject(
        &self,
        key: InventoryKey,
        code: ImportWarningCode,
        class: IssueClass,
        msg: impl Into<String>,
    ) {
        self.reject_with_source(key, code, class, None, msg);
    }

    pub(crate) fn reject_with_subjects(
        &self,
        key: InventoryKey,
        code: ImportWarningCode,
        class: IssueClass,
        warning: pg_snapshot::Warning,
    ) {
        assert_eq!(warning.code, code.wire());
        self.reject(key, code, class, warning.message.clone());
        self.owner_warnings.borrow_mut().push(warning);
    }

    pub(crate) fn reject_with_source(
        &self,
        key: InventoryKey,
        code: ImportWarningCode,
        class: IssueClass,
        source: Option<pg_snapshot::SourceRef>,
        msg: impl Into<String>,
    ) {
        self.record_rejection(key, code, class, source, msg.into(), false);
    }

    /// The message for a reference to `guid` that did not resolve; flags the next rejection as skip-caused when `guid` was skipped for a duplicate representation.
    pub(crate) fn unresolved_reference(&self, what: &str, guid: &str) -> String {
        if self.duplicate_skipped.contains(guid) {
            self.skip_reference_pending.set(true);
        }
        format!("unknown {what} {guid:?}")
    }

    /// Marks the next rejection as skip-caused, for a loss the caller derived from nodes already dropped for a skip.
    pub(crate) fn mark_skip_caused(&self) {
        self.skip_reference_pending.set(true);
    }

    /// Whether `guid` names a definition skipped for a duplicate representation, or a natural class dropped because of one.
    pub(crate) fn is_skipped_reference(&self, guid: &str) -> bool {
        self.duplicate_skipped.contains(guid)
    }

    fn record_rejection(
        &self,
        key: InventoryKey,
        code: ImportWarningCode,
        class: IssueClass,
        source: Option<pg_snapshot::SourceRef>,
        message: String,
        fatal: bool,
    ) {
        let source = source.or_else(|| warnings::source_for_key(self.snapshot, &key));
        let caused_by_skip = self.skip_reference_pending.take();
        let fatal = fatal && !caused_by_skip;
        self.recorder.borrow_mut().rejected(
            key,
            ConversionIssue {
                code,
                class,
                source,
                fatal,
                message,
            },
        );
    }

    /// Publishes one gate effect; see [`GateOutcomes::record`] for how several reads combine.
    pub(crate) fn record_gate(&self, outcome: AllomorphGateOutcome) {
        self.allomorph_gates.borrow_mut().record(outcome);
    }

    pub(crate) fn note(
        &self,
        code: ImportWarningCode,
        class: IssueClass,
        source: SourceRef,
        msg: impl Into<String>,
    ) {
        inventory::note(&mut self.recorder.borrow_mut(), code, class, source, msg);
    }

    /// As [`Ctx::reject`], but fatal -- for a construct attached to something already active, where dropping it would change what the grammar accepts. Fatal refusals are reported through the structured issue result.
    pub(crate) fn refuse(
        &self,
        key: InventoryKey,
        code: ImportWarningCode,
        class: IssueClass,
        msg: impl Into<String>,
    ) {
        self.refuse_with_source(key, code, class, None, msg);
    }

    pub(crate) fn refuse_with_source(
        &self,
        key: InventoryKey,
        code: ImportWarningCode,
        class: IssueClass,
        source: Option<pg_snapshot::SourceRef>,
        msg: impl Into<String>,
    ) {
        self.record_rejection(key, code, class, source, msg.into(), true);
    }

    /// The `authored → considered → selected → represented|rejected` sequence every attachment-resolution site repeats; `resolved` picks the branch.
    pub(crate) fn record_attachment(
        &self,
        key: InventoryKey,
        resolved: bool,
        code: ImportWarningCode,
        class: IssueClass,
        msg: impl Into<String>,
    ) {
        self.authored(key.clone());
        self.considered(key.clone());
        self.selected(key.clone());
        if resolved {
            self.represented(key);
        } else {
            self.reject(key, code, class, msg);
        }
    }
}
