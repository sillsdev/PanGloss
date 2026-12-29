//! Phonological rule definitions (rewrite rules, metathesis rules, and skipped rule records).

use pg_featstruct::SymbolBits;

use super::{MprSet, Pattern, VarTable};

#[derive(Copy, Clone, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
pub enum RewriteMode {
    Iterative,
    Simultaneous,
}

#[derive(Copy, Clone, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
pub enum Dir {
    LeftToRight,
    RightToLeft,
}

/// One `<PhonologicalRuleDefinitions>` member: either a `<PhonologicalRule>` (C# `RewriteRule`) or a
/// `<MetathesisRule>` (C# `MetathesisRule`). A single unified, ordered `Vec` (rather than two
/// parallel per-kind `Vec`s) because C#'s own `Stratum.PhonologicalRules` is one ordered
/// `IPhonologicalRule` list — the two kinds can be freely interleaved via a stratum's
/// `phonologicalRules` id-list, and that document/id-list order is what the synthesis/analysis
/// cascades apply in.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub enum PhonRuleDef {
    Rewrite(RewriteRuleDef),
    Metathesis(MetathesisRuleDef),
}

fn parse_skipped_rule_kind(s: &str) -> Result<&'static str, String> {
    match s {
        "rewrite" => Ok("rewrite"),
        "metathesis" => Ok("metathesis"),
        other => Err(format!("unknown skipped rule kind {other:?}")),
    }
}

fn parse_skipped_rule_status(s: &str) -> Result<&'static str, String> {
    match s {
        "not_compiled" => Ok("not_compiled"),
        "disabled" => Ok("disabled"),
        other => Err(format!("unknown skipped rule status {other:?}")),
    }
}

/// A source phonological rule that is not in `Grammar::prules`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct SkippedPhonRule {
    pub guid: String,
    pub name: Option<String>,
    /// `rewrite` or `metathesis`.
    pub kind: &'static str,
    /// `not_compiled` (the build failed) or `disabled` (the loader does not load it).
    pub status: &'static str,
    pub reason: String,
}

impl<'de> serde::Deserialize<'de> for SkippedPhonRule {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        struct Wire {
            guid: String,
            name: Option<String>,
            kind: String,
            status: String,
            reason: String,
        }
        let wire = Wire::deserialize(d)?;
        Ok(SkippedPhonRule {
            guid: wire.guid,
            name: wire.name,
            kind: parse_skipped_rule_kind(&wire.kind).map_err(serde::de::Error::custom)?,
            status: parse_skipped_rule_status(&wire.status).map_err(serde::de::Error::custom)?,
            reason: wire.reason,
        })
    }
}

/// `<PhonologicalRule>` → C# `RewriteRule`.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct RewriteRuleDef {
    pub xml_id: String,
    pub name: Option<String>,
    pub mode: RewriteMode,
    pub dir: Dir,
    pub vars: VarTable,
    /// `PhoneticInput` — empty pattern if absent (epenthesis rules).
    pub lhs: Pattern,
    pub subrules: Vec<RewriteSubruleDef>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct RewriteSubruleDef {
    /// `requiredPartsOfSpeech` as a POS symbol set (C# builds `FS{POS: set}`; empty = no
    /// constraint — attribute absent).
    pub required_pos: Option<SymbolBits>,
    pub required_mpr: MprSet,
    pub excluded_mpr: MprSet,
    /// `PhoneticOutput` — empty pattern if absent (deletion rules).
    pub rhs: Pattern,
    pub left_env: Option<Pattern>,
    pub right_env: Option<Pattern>,
    /// P13: whether analysis un-application of
    /// this subrule must repeat to a fixpoint (C# `AnalysisRewriteRule`'s `ReapplyType.
    /// SelfOpaquing`) rather than run once (`ReapplyType.Normal`). Computed ONCE at grammar-load
    /// time (`pg_grammar::load::load_rewrite_subrule`) — a static fact about the rule's own
    /// patterns, no per-word state — mirroring `required_pos`/`required_mpr`'s own
    /// computed-at-load-and-stored-here convention.
    ///
    /// - **Feature** subrule (`lhs.len() == rhs.len()`, both nonzero): `rule.mode ==
    ///   Simultaneous && ` some RHS segment constraint is not unifiable (features, alpha
    ///   variables, `StrRep`) with every segment constraint of the subrule's own left/right
    ///   environment (C# `AnalysisRewriteRule.cs:106-120`'s
    ///   `IsUnifiable` precheck, `AnalysisRewriteRule.cs:75-80`). `false` whenever `rule.mode ==
    ///   Iterative` (Iterative's `AnalysisRewriteRule.Apply` `Normal` branch, one pass, no fixpoint
    ///   needed regardless of unifiability).
    /// - **Epenthesis** subrule (`lhs.len() == 0`): `rule.mode == Simultaneous`, unconditionally —
    ///   no unifiability precheck for this branch (`AnalysisRewriteRule.cs:75-80`).
    /// - **Narrow/Expansion** subrule (`0 < rhs.len() < lhs.len()` or `rhs.len() > lhs.len() > 0`):
    ///   irrelevant, always `false` — analysis for this kind is already unconditionally the
    ///   Simultaneous+Deletion-reapply shape regardless of `rule.mode`
    ///   (`ana_narrow_deletion`/`ana_narrow_general`), so this
    ///   field is never read for that kind.
    pub self_opaquing: bool,
}

/// `<MetathesisRule>` → C# `MetathesisRule`. Reorders (synthesis) / feature-unions (analysis) two
/// captured spans of one match pattern — see `pg_rules::metathesis` for the engine, and
/// `rust/docs/phase2-completed/metathesis-w4.md` for the C# class map this ports.
///
/// No MPR/POS gating fields: C#'s `MetathesisRule` has no `PhonologicalSubrule`-equivalent (the whole
/// rule is one pattern, not a list of gated subrules), and both
/// `AnalysisMetathesisRuleSpec.IsApplicable`/`SynthesisMetathesisRuleSpec.IsApplicable` hardcode
/// `return true` — the DTD's `<MetathesisRule>` element offers no `requiredMPRFeatures`/
/// `excludedMPRFeatures`/`requiredPartsOfSpeech` attribute at all, so this is not just an unimplemented
/// gate but a construct with no XML surface to author it.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct MetathesisRuleDef {
    pub xml_id: String,
    pub name: Option<String>,
    pub dir: Dir,
    /// `StructuralDescription > PhoneticTemplate`: the full match pattern (anchors + plain nodes),
    /// document order. Same node vocabulary `RewriteRuleDef.lhs` uses; no `Group` node kind exists
    /// (see the loader's `load_metathesis_rule` doc for why one isn't needed) — the two switch
    /// members are instead identified positionally by `left_switch`/`right_switch` below.
    pub pattern: Pattern,
    /// Index into `pattern.nodes` (full node-list space, anchors included) of the element tagged by
    /// the `leftSwitch`/`rightSwitch` XML attribute respectively. `XmlLanguageLoader.LoadMetathesisRule`
    /// binds `MetathesisRule.LeftSwitchName` to whichever pattern element the `leftSwitch` IDREF
    /// points at (internally renamed `"r"`; the C# naming is an implementation detail, not a
    /// "physically left" claim — see the loader doc for the full derivation).
    ///
    /// What ends up FIRST in the synthesized output is whichever of `left_switch`/`right_switch`
    /// is physically LAST in `pattern.nodes` — tag-name-agnostic, driven purely by document-order
    /// position and NOT by which member carries which tag (verified by direct trace of
    /// `pg_rules::metathesis::synthesize_cached_traced`'s own `synthesis_reorder`/`move_nodes_after` algorithm).
    /// Every attested grammar tags the physically-last of the two `left_switch` — the only
    /// convention any real HermitCrab fixture this repo has seen uses, e.g.
    /// `conformance/languages/metathesis-phase-isolation`'s `mrSimpleMeta`/`mrComplexMeta`
    /// — so there tag order and physical order agree. They do NOT agree under the reverse tagging
    /// (`left_switch` physically first), which is DTD-legal and reachable via
    /// `pg_grammar_gen::build::metathesis::build`'s own recipe; see
    /// `pg_rules::metathesis::build_analysis_pattern`'s doc for the citation trail and how the
    /// analysis side was fixed to match this real behavior.
    pub left_switch: u32,
    pub right_switch: u32,
}
