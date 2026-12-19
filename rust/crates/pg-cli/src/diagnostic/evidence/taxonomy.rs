//! Diagnostic event taxonomy tuples and decision classification.
use super::*;

pub(super) type Tuple = [&'static str; 5];

pub(super) const INVALID: Tuple = ["none", "reject", "input", "invalid_shape", "shape"];
pub(super) const FOUND: Tuple = [
    "analysis",
    "observe",
    "lookup",
    "lookup_completed",
    "lookup",
];
pub(super) const NO_SEED: Tuple = ["analysis", "reject", "lookup", "lookup_no_seed", "lookup"];
pub(super) const LOOKUP_FS: Tuple = [
    "analysis",
    "reject",
    "lookup",
    "lookup_features",
    "features",
];
pub(super) const MPR_REQUIRED: Tuple = [
    "analysis",
    "observe",
    "lookup",
    "required_mpr_features",
    "features",
];
pub(super) const MPR_EXCLUDED: Tuple = [
    "analysis",
    "observe",
    "lookup",
    "excluded_mpr_features",
    "features",
];
pub(super) const STEM_REQUIRED: Tuple = [
    "analysis",
    "observe",
    "lookup",
    "required_stem_name",
    "stem_name",
];
pub(super) const ROOT_PRUNE: Tuple = ["analysis", "reject", "lookup", "root_not_viable", "lookup"];
pub(super) const SLOT_ANALYSIS: Tuple = [
    "analysis",
    "reject",
    "template",
    "required_slot_unfilled",
    "template_slot",
];
pub(super) const SLOT_UNCOVERABLE: Tuple = [
    "analysis",
    "reject",
    "template",
    "required_slot_uncoverable",
    "template_slot",
];
pub(super) const SLOT_SYNTHESIS: Tuple = [
    "synthesis",
    "reject",
    "template",
    "required_slot_unfilled",
    "template_slot",
];
pub(super) const NO_TEMPLATE: Tuple = [
    "synthesis",
    "reject",
    "completion",
    "applicable_templates_not_applied",
    "template_slot",
];
pub(super) const NONFINAL: Tuple = [
    "synthesis",
    "reject",
    "completion",
    "nonfinal_template_last",
    "template_slot",
];
pub(super) const REMAINING_STRATUM: Tuple = [
    "synthesis",
    "reject",
    "completion",
    "remaining_rules_in_stratum",
    "count",
];
pub(super) const REMAINING_PARSE: Tuple = [
    "synthesis",
    "reject",
    "completion",
    "remaining_analyzed_rules",
    "count",
];
pub(super) const BOUND_ROOT: Tuple = ["synthesis", "reject", "validity", "bound_root", "none"];
pub(super) const ALLOMORPH_BLOCKED: Tuple = [
    "synthesis",
    "reject",
    "validity",
    "allomorph_blocked",
    "none",
];
pub(super) const ALLOMORPH_BLOCKED_SYNTHESIS: Tuple = [
    "synthesis",
    "reject",
    "morphology",
    "allomorph_blocked",
    "none",
];
pub(super) const SURFACE: Tuple = [
    "synthesis",
    "reject",
    "surface",
    "surface_mismatch",
    "shape",
];

pub(super) const TEMPLATE_INELIGIBLE: Tuple = [
    "synthesis",
    "observe",
    "template",
    "template_ineligible",
    "template_slot",
];
pub(super) const TEMPLATE_INELIGIBLE_ANALYSIS: Tuple = [
    "analysis",
    "observe",
    "template",
    "template_ineligible",
    "template_slot",
];
pub(super) const CUT_PATH_CAP: Tuple = ["none", "cut", "search", "path_cap", "none"];
pub(super) const CUT_BUDGET: Tuple = ["none", "cut", "search", "budget", "none"];
pub(super) const CUT_UNATTRIBUTED: Tuple = ["none", "cut", "search", "cut_unattributed", "none"];
pub(super) const VALIDITY_REJECTED: Tuple = [
    "synthesis",
    "reject",
    "validity",
    "validity_rejected",
    "none",
];
pub(super) const OPTIONAL_ANALYSIS: Tuple = [
    "analysis",
    "observe",
    "template",
    "optional_slot_skipped",
    "template_slot",
];
pub(super) const OPTIONAL_SYNTHESIS: Tuple = [
    "synthesis",
    "observe",
    "template",
    "optional_slot_skipped",
    "template_slot",
];
pub(super) const AFTER_FINAL: Tuple = [
    "synthesis",
    "reject",
    "morphology",
    "nonpartial_rule_prohibited_after_final_template",
    "template_slot",
];
pub(super) const AFTER_NONFINAL: Tuple = [
    "synthesis",
    "reject",
    "morphology",
    "nonpartial_rule_required_after_nonfinal_template",
    "template_slot",
];
pub(super) const ENVIRONMENT: Tuple = [
    "synthesis",
    "reject",
    "validity",
    "environment",
    "environment",
];
pub(super) const ENVIRONMENT_UNMET: Tuple = [
    "synthesis",
    "reject",
    "validity",
    "environment_unmet",
    "environment_unmet",
];
pub(super) const REWRITE_ANALYSIS: Tuple = [
    "analysis",
    "observe",
    "phonology",
    "pattern_no_output",
    "shape",
];
pub(super) const REWRITE_SYNTHESIS: Tuple = [
    "synthesis",
    "observe",
    "phonology",
    "pattern_no_output",
    "shape",
];
pub(super) const MORPH_ANALYSIS: Tuple = [
    "analysis",
    "observe",
    "morphology",
    "pattern_no_match",
    "shape",
];
pub(super) const MORPH_SYNTHESIS: Tuple = [
    "synthesis",
    "observe",
    "morphology",
    "pattern_no_match",
    "shape",
];
pub(super) const COMPOUND_NONHEAD_NOT_ROOT: Tuple = [
    "analysis",
    "observe",
    "morphology",
    "compound_nonhead_not_root",
    "shape",
];
pub(super) const HEAD_PATTERN_OBSERVE: Tuple = [
    "synthesis",
    "observe",
    "morphology",
    "head_pattern",
    "shape",
];
pub(super) const HEAD_PATTERN_REJECT: Tuple =
    ["synthesis", "reject", "morphology", "head_pattern", "shape"];
pub(super) const NONHEAD_PATTERN_OBSERVE: Tuple = [
    "synthesis",
    "observe",
    "morphology",
    "nonhead_pattern",
    "shape",
];
pub(super) const NONHEAD_PATTERN_REJECT: Tuple = [
    "synthesis",
    "reject",
    "morphology",
    "nonhead_pattern",
    "shape",
];
pub(super) const HEAD_SYNTACTIC: Tuple = [
    "synthesis",
    "reject",
    "morphology",
    "head_required_syntactic_features",
    "features",
];
pub(super) const NONHEAD_SYNTACTIC: Tuple = [
    "synthesis",
    "reject",
    "morphology",
    "nonhead_required_syntactic_features",
    "features",
];
pub(super) const HEAD_PRODUCTIVITY: Tuple = [
    "synthesis",
    "reject",
    "morphology",
    "head_productivity_features",
    "features",
];
pub(super) const NONHEAD_PRODUCTIVITY: Tuple = [
    "analysis",
    "observe",
    "morphology",
    "nonhead_productivity_features",
    "features",
];
pub(super) const MORPH_MPR_REQUIRED: Tuple = [
    "synthesis",
    "observe",
    "morphology",
    "required_mpr_features",
    "features",
];
pub(super) const MORPH_MPR_EXCLUDED: Tuple = [
    "synthesis",
    "observe",
    "morphology",
    "excluded_mpr_features",
    "features",
];
pub(super) const PHON_MPR_REQUIRED: Tuple = [
    "synthesis",
    "observe",
    "phonology",
    "required_mpr_features",
    "features",
];
pub(super) const PHON_MPR_EXCLUDED: Tuple = [
    "synthesis",
    "observe",
    "phonology",
    "excluded_mpr_features",
    "features",
];
pub(super) const MERGE_ANALYSIS: Tuple = [
    "analysis",
    "observe",
    "merge",
    "equivalent_history",
    "merge",
];
pub(super) const MERGE_SYNTHESIS: Tuple = [
    "synthesis",
    "observe",
    "merge",
    "equivalent_history",
    "merge",
];

pub(in crate::diagnostic) const TUPLES: &[Tuple] = &[
    INVALID,
    FOUND,
    NO_SEED,
    LOOKUP_FS,
    MPR_REQUIRED,
    MPR_EXCLUDED,
    STEM_REQUIRED,
    ROOT_PRUNE,
    SLOT_ANALYSIS,
    SLOT_SYNTHESIS,
    SLOT_UNCOVERABLE,
    NO_TEMPLATE,
    NONFINAL,
    REMAINING_STRATUM,
    REMAINING_PARSE,
    BOUND_ROOT,
    ALLOMORPH_BLOCKED,
    ALLOMORPH_BLOCKED_SYNTHESIS,
    SURFACE,
    TEMPLATE_INELIGIBLE,
    TEMPLATE_INELIGIBLE_ANALYSIS,
    CUT_PATH_CAP,
    CUT_BUDGET,
    CUT_UNATTRIBUTED,
    VALIDITY_REJECTED,
    OPTIONAL_ANALYSIS,
    OPTIONAL_SYNTHESIS,
    AFTER_FINAL,
    AFTER_NONFINAL,
    ENVIRONMENT,
    ENVIRONMENT_UNMET,
    REWRITE_ANALYSIS,
    REWRITE_SYNTHESIS,
    MORPH_ANALYSIS,
    MORPH_SYNTHESIS,
    COMPOUND_NONHEAD_NOT_ROOT,
    HEAD_PATTERN_OBSERVE,
    HEAD_PATTERN_REJECT,
    NONHEAD_PATTERN_OBSERVE,
    NONHEAD_PATTERN_REJECT,
    HEAD_SYNTACTIC,
    NONHEAD_SYNTACTIC,
    HEAD_PRODUCTIVITY,
    NONHEAD_PRODUCTIVITY,
    MORPH_MPR_REQUIRED,
    MORPH_MPR_EXCLUDED,
    PHON_MPR_REQUIRED,
    PHON_MPR_EXCLUDED,
    MERGE_ANALYSIS,
    MERGE_SYNTHESIS,
];

pub(super) fn decision_tuple(decision: &Decision<'_>) -> Tuple {
    match decision {
        Decision::InvalidShape { .. } => INVALID,
        Decision::LookupCompleted {
            no_matches: true, ..
        } => NO_SEED,
        Decision::LookupCompleted { .. } => FOUND,
        Decision::LookupFeatures { .. } => LOOKUP_FS,
        Decision::LookupMpr { excluded: true, .. } => MPR_EXCLUDED,
        Decision::LookupMpr { .. } => MPR_REQUIRED,
        Decision::LookupStemName { .. } => STEM_REQUIRED,
        Decision::RootNotViable { .. } => ROOT_PRUNE,
        Decision::RequiredSlotUnfilled { analysis: true, .. } => SLOT_ANALYSIS,
        Decision::RequiredSlotUnfilled { .. } => SLOT_SYNTHESIS,
        Decision::ApplicableTemplatesNotApplied { .. } => NO_TEMPLATE,
        Decision::NonfinalTemplateLast { .. } => NONFINAL,
        Decision::RemainingRulesInStratum { .. } => REMAINING_STRATUM,
        Decision::RemainingAnalyzedRules { .. } => REMAINING_PARSE,
        Decision::BoundRoot { .. } => BOUND_ROOT,
        Decision::AllomorphBlocked { .. } => ALLOMORPH_BLOCKED,
        Decision::AllomorphBlockedAtSynthesis { .. } => ALLOMORPH_BLOCKED_SYNTHESIS,
        Decision::SurfaceMismatch { .. } => SURFACE,
        Decision::TemplateIneligible { analysis: true, .. } => TEMPLATE_INELIGIBLE_ANALYSIS,
        Decision::TemplateIneligible { .. } => TEMPLATE_INELIGIBLE,
        Decision::Cut {
            cause: CutCause::PathCap,
            ..
        } => CUT_PATH_CAP,
        Decision::Cut {
            cause: CutCause::Unattributed,
            ..
        } => CUT_UNATTRIBUTED,
        Decision::Cut { .. } => CUT_BUDGET,
        Decision::ValidityRejected { .. } => VALIDITY_REJECTED,
        Decision::OptionalSlotSkipped { analysis: true, .. } => OPTIONAL_ANALYSIS,
        Decision::OptionalSlotSkipped { .. } => OPTIONAL_SYNTHESIS,
        Decision::FinalTemplatePolicy {
            after_final: true, ..
        } => AFTER_FINAL,
        Decision::FinalTemplatePolicy { .. } => AFTER_NONFINAL,
        Decision::Environment { alternatives, .. } if all_unmet(alternatives) => ENVIRONMENT_UNMET,
        Decision::Environment { .. } => ENVIRONMENT,
        Decision::RewriteNoOutput { analysis: true, .. } => REWRITE_ANALYSIS,
        Decision::RewriteNoOutput { .. } => REWRITE_SYNTHESIS,
        Decision::MorphPatternNoMatch { analysis: true, .. } => MORPH_ANALYSIS,
        Decision::MorphPatternNoMatch { .. } => MORPH_SYNTHESIS,
        Decision::CompoundNonHeadNotRoot { .. } => COMPOUND_NONHEAD_NOT_ROOT,
        Decision::CompoundPattern {
            member: CompoundMember::Head,
            reject: false,
            ..
        } => HEAD_PATTERN_OBSERVE,
        Decision::CompoundPattern {
            member: CompoundMember::Head,
            ..
        } => HEAD_PATTERN_REJECT,
        Decision::CompoundPattern {
            member: CompoundMember::NonHead,
            reject: false,
            ..
        } => NONHEAD_PATTERN_OBSERVE,
        Decision::CompoundPattern { .. } => NONHEAD_PATTERN_REJECT,
        Decision::CompoundSyntactic {
            member: CompoundMember::Head,
            ..
        } => HEAD_SYNTACTIC,
        Decision::CompoundSyntactic { .. } => NONHEAD_SYNTACTIC,
        Decision::CompoundHeadProductivity { .. } => HEAD_PRODUCTIVITY,
        Decision::CompoundNonHeadProductivity { .. } => NONHEAD_PRODUCTIVITY,
        Decision::MprGate {
            owner: MprGateOwner::RewriteSubrule { .. },
            excluded: true,
            ..
        } => PHON_MPR_EXCLUDED,
        Decision::MprGate {
            owner: MprGateOwner::RewriteSubrule { .. },
            ..
        } => PHON_MPR_REQUIRED,
        Decision::MprGate { excluded: true, .. } => MORPH_MPR_EXCLUDED,
        Decision::MprGate { .. } => MORPH_MPR_REQUIRED,
    }
}
