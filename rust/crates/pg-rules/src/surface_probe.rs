//! Runs this stratum's synthesis cascade over a shape -- the build-time probing API
//! `SurfacePhonology` needs (`Variants`/`DeletionJunctions`), built on the existing engine
//! machinery rather than cloning it. See
//! `crate::rewrite`'s "F2 prerequisite" module note for the position-preserving mechanism
//! (soft-delete instead of physical removal) this builds on and why it reproduces C#'s node-count
//! arithmetic exactly.
//!
//! C# `SurfacePhonology.SurfaceNodes` (`SurfacePhonology.cs:305-322`) runs a fresh `Word` (no
//! lexical entry, no morphological rules -- just a bare segmented shape) through EVERY stratum's
//! phonological-rule cascade, in `language.Strata` order, unconditionally: there is no "which
//! stratum owns this word" entry gate the way the real per-word `SynthesisStratumRule.Apply` has,
//! because this probe `Word` is not associated with any lexical entry at all. `probe_synthesize`
//! mirrors that exactly.

use pg_featstruct::{flat_unifiable, FeatureStruct};
use pg_grammar_model::chardef::{CharDefId, CharDefKind, CharDefTable};
use pg_grammar_model::model::{Grammar, MprSet};
use pg_shape::{CdSet, EffectiveCdSet, NodeKind, Shape, NO_CHAR_DEF};

use crate::cache::RuleCache;
use crate::rewrite;
use crate::rewrite::mut_shape::MutShape;
use crate::rewrite::prule_cache::ProbeOutcome;

/// One SEGMENT-kind node surviving a probe cascade (boundaries/anchors already excluded -- C#
/// `SurfaceNodes`'s `Where(n => n.Annotation.Type() == HCFeatureSystem.Segment)`,
/// `SurfacePhonology.cs:321` -- boundaries never appear in `Variants`/`DeletionJunctions`
/// rendering at all, only in the verbatim `underlying` string each seeds its own result with).
#[derive(Clone, Debug)]
pub struct ProbeSeg {
    pub char_def: u32,
    /// The spellings an abstract (`NO_CHAR_DEF`) node may take, such as a segment modified to a segment class; unread for a concrete node.
    pub cd_set: CdSet,
    pub lanes: Vec<u64>,
    pub deleted: bool,
    /// Whether this node was present in the segmented input rather than inserted by a rewrite.
    pub from_input: bool,
}

/// Run every stratum's phonological-rule cascade over `shape` (C# `SurfacePhonology.SurfaceNodes`),
/// then filter to SEGMENT-kind nodes only, preserving positions (deleted nodes are marked, never
/// dropped -- see `crate::rewrite`'s module note). Returns `None` iff the cascade reaches a
/// structurally-unrepresentable rule (`ProbeOutcome::Refused` -- an empty-LHS/Epenthesis rule or a
/// metathesis rule; verified absent from the three reference grammars, see `crate::rewrite`'s note).
///
/// `cache` (built ONCE by the caller, e.g. `SurfacePhonology::new` -> `RuleCache::build`, and reused
/// across every probe) is not optional here: `SurfacePhonology` probes an affix underlying form
/// against every alphabet representative (up to alphabet² for `DeletionJunctions`), so recompiling
/// each rule's FST per call -- rather than once, up front -- turns Amharic's already-known-slow
/// 417-segment-alphabet probing (the plan's own ~112s C# figure) into something orders of magnitude
/// worse. See `crate::rewrite::prule_cache::probe_apply_rule_cached`'s doc for the measured motivation.
pub fn probe_synthesize(g: &Grammar, shape: &Shape, cache: &RuleCache) -> Option<Vec<ProbeSeg>> {
    probe_synthesize_for(g, shape, cache, &FeatureStruct::EMPTY, &MprSet::EMPTY)
}

/// `probe_synthesize` for a word whose syntactic FS and MPR set are known, so part-of-speech and MPR gated subrules apply exactly as they would to that word.
pub fn probe_synthesize_for(
    g: &Grammar,
    shape: &Shape,
    cache: &RuleCache,
    syn_fs: &FeatureStruct,
    mpr: &MprSet,
) -> Option<Vec<ProbeSeg>> {
    let mut ms = MutShape::from_shape(shape);
    for sd in &g.strata {
        if let ProbeOutcome::Refused = rewrite::prule_cache::probe_synthesize_stratum(
            g, &sd.prules, &mut ms, cache, syn_fs, mpr,
        ) {
            return None;
        }
    }
    Some(
        ms.nodes
            .iter()
            .filter(|n| n.kind == NodeKind::Segment)
            .map(|n| ProbeSeg {
                char_def: n.char_def,
                cd_set: n.cd_set.clone(),
                lanes: n.lanes.clone(),
                deleted: n.deleted,
                from_input: n.from_input,
            })
            .collect(),
    )
}

/// C# `SurfacePhonology.RenderNodes` (`SurfacePhonology.cs:173-190`): render `segs` to their
/// surface string, OMITTING any deleted node, returning `None` if a SURVIVING node has no single
/// matching representation (an under-specified node -- ported for fidelity to the C# `null`-return
/// contract; never expected to fire for a concretely-segmented probe node in practice).
pub fn render_nodes(table: &CharDefTable, segs: &[ProbeSeg]) -> Option<String> {
    let mut out = String::new();
    for seg in segs {
        if seg.deleted {
            continue;
        }
        let reps = matching_reps(table, seg.char_def, &seg.cd_set, &seg.lanes);
        let first = reps.into_iter().next()?;
        out.push_str(&first);
    }
    Some(out)
}

/// `render_nodes` over a shape as it stands, no cascade: what `table` spells each SEGMENT node's bundle as, which is how a final table spells a root entered on an inner stratum (hc.dll `CharacterDefinitionTable.GetMatchingStrReps`).
pub fn render_shape(table: &CharDefTable, shape: &Shape) -> Option<String> {
    render_shape_marked(table, shape, "")
}

/// [`render_shape`] with each boundary node written as `boundary`, so a word that holds boundaries reads back as the text it was segmented from.
pub fn render_shape_marked(table: &CharDefTable, shape: &Shape, boundary: &str) -> Option<String> {
    let mut out = String::new();
    for (i, kind, char_def, _) in shape.interior() {
        if kind == NodeKind::Boundary {
            out.push_str(boundary);
            continue;
        }
        if kind != NodeKind::Segment {
            continue;
        }
        let seg = ProbeSeg {
            char_def,
            cd_set: match shape.node_cd_set(i) {
                EffectiveCdSet::Members(bits) => CdSet::Members(bits.clone()),
                EffectiveCdSet::Singleton(_) | EffectiveCdSet::Unrestricted => CdSet::Unrestricted,
            },
            lanes: shape.node_lanes(i).to_vec(),
            deleted: false,
            from_input: true,
        };
        out.push_str(&render_nodes(table, std::slice::from_ref(&seg))?);
    }
    Some(out)
}

// Cross-table character indices are unrelated; feature bundles provide the correspondence.
pub(crate) fn matching_cd_ids(
    table: &CharDefTable,
    char_def: u32,
    cd_set: &CdSet,
    lanes: &[u64],
) -> Vec<CharDefId> {
    let feature_bearing_table = char_def != NO_CHAR_DEF
        && (char_def as usize) < table.len()
        && table.unifiable_cds(CharDefId(char_def)).is_some();
    let mut out = Vec::new();
    for (id, cd) in table.iter() {
        if cd.kind() != CharDefKind::Segment {
            continue;
        }
        let member = if char_def == NO_CHAR_DEF {
            // NO_CHAR_DEF (post-rewrite abstract node): lane unification, gated only by the spellings it was restricted to.
            match cd_set {
                CdSet::Members(bits) => bits.contains(id.0),
                CdSet::Unrestricted => true,
            }
        } else if feature_bearing_table {
            let src = table.get(CharDefId(char_def));
            id.0 == char_def
                || !(src.is_featureless() && cd.is_featureless())
                    && !(src.is_provisional() && cd.is_provisional())
        } else {
            id.0 == char_def
        };
        if member && flat_unifiable(lanes, &cd.matching_lanes()) {
            out.push(id);
        }
    }
    out
}

/// Whether the resolver's complete spelling set is a singleton, including every representation.
pub fn has_single_spelling(
    table: &CharDefTable,
    char_def: u32,
    cd_set: &CdSet,
    lanes: &[u64],
) -> bool {
    let reps = matching_reps(table, char_def, cd_set, lanes);
    reps.first()
        .is_some_and(|first| reps.iter().all(|rep| rep == first))
}

/// Every representation of every char-def `matching_cd_ids` selects, in table document order.
pub fn matching_reps(
    table: &CharDefTable,
    char_def: u32,
    cd_set: &CdSet,
    lanes: &[u64],
) -> Vec<String> {
    matching_cd_ids(table, char_def, cd_set, lanes)
        .into_iter()
        .flat_map(|id| table.get(id).representations().iter().cloned())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use pg_grammar_model::chardef::{RawCharDef, RawFeatureValue};
    use pg_grammar_model::featsys::{PhonFeatureSystem, RawFeature};

    #[test]
    fn matching_cd_ids_keeps_distinct_provisional_segments_apart() {
        let feat_sys = PhonFeatureSystem::from_raw(vec![RawFeature {
            xml_id: "f_voi".into(),
            name: "voi".into(),
            symbols: vec![("sym_p".into(), "+".into()), ("sym_m".into(), "-".into())],
            default_symbol: None,
        }])
        .unwrap();
        let mut table = CharDefTable::from_raw(
            "t".into(),
            None,
            ["v", "t", "q", "g"]
                .into_iter()
                .map(|rep| RawCharDef {
                    xml_id: rep.into(),
                    source_guid: None,
                    kind: CharDefKind::Segment,
                    representations: vec![rep.into()],
                    feature_values: if rep == "v" {
                        vec![RawFeatureValue {
                            feature_xml_id: "f_voi".into(),
                            symbol_xml_ids: vec!["sym_p".into()],
                        }]
                    } else {
                        Vec::new()
                    },
                })
                .collect(),
            &feat_sys,
        )
        .unwrap();
        let q = table.lookup_nfd("q").unwrap();
        let g = table.lookup_nfd("g").unwrap();
        let t = table.lookup_nfd("t").unwrap();
        table.mark_provisional(q);
        table.mark_provisional(g);
        let q_lanes = table.get(q).matching_lanes();
        let g_lanes = table.get(g).matching_lanes();
        let t_lanes = table.get(t).matching_lanes();
        assert_eq!(
            matching_cd_ids(&table, q.0, &CdSet::Unrestricted, &q_lanes),
            vec![q]
        );
        assert_eq!(
            matching_cd_ids(&table, g.0, &CdSet::Unrestricted, &g_lanes),
            vec![g]
        );
        assert_eq!(
            matching_cd_ids(&table, t.0, &CdSet::Unrestricted, &t_lanes),
            vec![t]
        );
    }
}
