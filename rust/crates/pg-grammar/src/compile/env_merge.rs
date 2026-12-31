//! Merges adjacent far-side environment passes of one FieldWorks affix allomorph.

use crate::model::{AffixAllomorphDef, EnvironmentDef, SourceMorphPlacement};

pub(super) type BuiltAffixAllomorph = (Vec<String>, SourceMorphPlacement, AffixAllomorphDef);

/// Merges contiguous passes of one FieldWorks allomorph whose only difference is `environments`.
pub(super) fn merge_far_side_envs(mut built: Vec<BuiltAffixAllomorph>) -> Vec<BuiltAffixAllomorph> {
    if built.len() < 2 {
        return built;
    }
    let spans = find_merge_spans(&built);
    if spans.is_empty() {
        return built;
    }
    let mut out = Vec::with_capacity(built.len());
    let mut drain = built.drain(..);
    let mut cursor = 0;
    for (lo, hi) in spans {
        out.extend(drain.by_ref().take(lo - cursor));
        let mut first = drain.next().expect("merge span has at least two elements");
        for (_, _, rest) in drain.by_ref().take(hi - lo - 1) {
            append_unique(&mut first.2.environments, rest.environments);
            append_unique(&mut first.2.env_guids, rest.env_guids);
        }
        out.push(first);
        cursor = hi;
    }
    out.extend(drain);
    out
}

fn find_merge_spans(built: &[BuiltAffixAllomorph]) -> Vec<(usize, usize)> {
    let mut spans = Vec::new();
    let mut i = 0;
    while i < built.len() {
        let mut end = i + 1;
        while end < built.len() && pair_mergeable(&built[end - 1], &built[end]) {
            end += 1;
        }
        if end - i >= 2 {
            let (lo, hi) = shrink_to_preserve_neighbors(built, i, end);
            if hi - lo >= 2 {
                spans.push((lo, hi));
            }
        }
        i = end;
    }
    spans
}

fn shrink_to_preserve_neighbors(
    built: &[BuiltAffixAllomorph],
    run_start: usize,
    run_end: usize,
) -> (usize, usize) {
    let (mut lo, mut hi) = (run_start, run_end);
    while hi - lo >= 2 {
        let envs = merged_envs(&built[lo..hi]);
        if lo > 0 && boundary_changes(&built[lo - 1].2, &built[lo].2, &envs) {
            lo += 1;
            continue;
        }
        if hi < built.len() && boundary_changes(&built[hi].2, &built[hi - 1].2, &envs) {
            hi -= 1;
            continue;
        }
        break;
    }
    (lo, hi)
}

fn pair_mergeable(a: &BuiltAffixAllomorph, b: &BuiltAffixAllomorph) -> bool {
    let (ga, pa, da) = a;
    let (gb, pb, db) = b;
    // Exact duplicate adjacent environments free-fluctuate in HermitCrab and emit distinct readings.
    ga.len() == 1
        && ga == gb
        && pa == pb
        && !da.environments.is_empty()
        && !db.environments.is_empty()
        && !env_set_equal(&da.environments, &db.environments)
        && da.required_syn_fs == db.required_syn_fs
        && da.vars.vars == db.vars.vars
        && da.required_mpr == db.required_mpr
        && da.excluded_mpr == db.excluded_mpr
        && da.out_mpr == db.out_mpr
        && da.redup_hint == db.redup_hint
        && da.lhs == db.lhs
        && da.rhs == db.rhs
        && da.co_occurrence.is_empty()
        && db.co_occurrence.is_empty()
        && da.properties == db.properties
}

fn boundary_changes(
    neighbor: &AffixAllomorphDef,
    edge: &AffixAllomorphDef,
    merged: &[EnvironmentDef],
) -> bool {
    if !same_constraints_ignoring_envs(neighbor, edge) {
        return false;
    }
    env_set_equal(&neighbor.environments, &edge.environments)
        != env_set_equal(&neighbor.environments, merged)
}

fn same_constraints_ignoring_envs(a: &AffixAllomorphDef, b: &AffixAllomorphDef) -> bool {
    a.required_mpr == b.required_mpr
        && a.excluded_mpr == b.excluded_mpr
        && a.lhs == b.lhs
        && a.required_syn_fs == b.required_syn_fs
}

fn env_set_equal(a: &[EnvironmentDef], b: &[EnvironmentDef]) -> bool {
    a.iter().all(|x| b.contains(x)) && b.iter().all(|y| a.contains(y))
}

fn merged_envs(slice: &[BuiltAffixAllomorph]) -> Vec<EnvironmentDef> {
    let mut envs = Vec::new();
    for (_, _, def) in slice {
        for env in &def.environments {
            if !envs.contains(env) {
                envs.push(env.clone());
            }
        }
    }
    envs
}

fn append_unique<T: PartialEq>(dst: &mut Vec<T>, src: Vec<T>) {
    for item in src {
        if !dst.contains(&item) {
            dst.push(item);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{
        AllomorphId, EnvironmentSource, MprSet, NatClassId, Pattern, PatternNode,
        ReduplicationHint, SimpleContext, VarTable,
    };
    use pg_featstruct::FsId;

    fn env(nc: u32, guid: &str) -> EnvironmentDef {
        EnvironmentDef {
            require: true,
            left: None,
            right: Some(Pattern {
                nodes: vec![PatternNode::Context(SimpleContext {
                    nat_class: NatClassId(nc),
                    vars: Vec::new(),
                })],
            }),
            source: Some(EnvironmentSource {
                id: Some(guid.to_string()),
                guid: Some(guid.to_string()),
                text: None,
            }),
        }
    }

    fn built_item(
        guid: &str,
        lhs_nc: u32,
        envs: Vec<EnvironmentDef>,
        env_guids: Vec<&str>,
    ) -> BuiltAffixAllomorph {
        (
            vec![guid.to_string()],
            SourceMorphPlacement::Append,
            AffixAllomorphDef {
                id: AllomorphId(0),
                xml_key: String::new(),
                environments: envs,
                env_guids: env_guids.into_iter().map(str::to_string).collect(),
                co_occurrence: Vec::new(),
                required_syn_fs: FsId(0),
                vars: VarTable::default(),
                required_mpr: MprSet::EMPTY,
                excluded_mpr: MprSet::EMPTY,
                out_mpr: MprSet::EMPTY,
                redup_hint: ReduplicationHint::Suffix,
                lhs: vec![Pattern {
                    nodes: vec![PatternNode::Context(SimpleContext {
                        nat_class: NatClassId(lhs_nc),
                        vars: Vec::new(),
                    })],
                }],
                rhs: Vec::new(),
                properties: Vec::new(),
            },
        )
    }

    #[test]
    fn merges_two_distinct_far_side_envs_of_one_allomorph() {
        let out = merge_far_side_envs(vec![
            built_item("a1", 0, vec![env(1, "e1")], vec!["e1"]),
            built_item("a1", 0, vec![env(2, "e2")], vec!["e2"]),
        ]);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].2.environments.len(), 2);
        assert_eq!(out[0].2.env_guids, vec!["e1", "e2"]);
    }

    #[test]
    fn dedups_non_adjacent_duplicate_env_while_keeping_distinct_env_guids() {
        let out = merge_far_side_envs(vec![
            built_item("a1", 0, vec![env(1, "e1")], vec!["e1"]),
            built_item("a1", 0, vec![env(2, "e2")], vec!["e2"]),
            built_item("a1", 0, vec![env(1, "e1-alias")], vec!["e1-alias"]),
        ]);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].2.environments.len(), 2);
        assert_eq!(out[0].2.env_guids, vec!["e1", "e2", "e1-alias"]);
    }

    #[test]
    fn preserves_adjacent_duplicate_envs_for_free_fluctuation() {
        let out = merge_far_side_envs(vec![
            built_item("a1", 0, vec![env(1, "e1")], vec!["e1"]),
            built_item("a1", 0, vec![env(1, "e1-dup")], vec!["e1-dup"]),
        ]);
        assert_eq!(out.len(), 2);
    }

    #[test]
    fn keeps_empty_env_pass_separate_from_constrained_passes() {
        let out = merge_far_side_envs(vec![
            built_item("a1", 0, vec![env(1, "e1")], vec!["e1"]),
            built_item("a1", 0, vec![], vec![]),
        ]);
        assert_eq!(out.len(), 2);
    }

    #[test]
    fn preserves_order_for_mixed_far_and_near_side_passes() {
        let before = merge_far_side_envs(vec![
            built_item("a1", 0, vec![env(1, "e1")], vec!["e1"]),
            built_item("a1", 0, vec![env(2, "e2")], vec!["e2"]),
            built_item("a1", 9, vec![], vec!["near"]),
        ]);
        assert_eq!(before.len(), 2);
        assert_eq!(before[0].2.env_guids, vec!["e1", "e2"]);
        assert_eq!(before[1].2.env_guids, vec!["near"]);

        let after = merge_far_side_envs(vec![
            built_item("a1", 9, vec![], vec!["near"]),
            built_item("a1", 0, vec![env(1, "e1")], vec!["e1"]),
            built_item("a1", 0, vec![env(2, "e2")], vec!["e2"]),
        ]);
        assert_eq!(after.len(), 2);
        assert_eq!(after[0].2.env_guids, vec!["near"]);
        assert_eq!(after[1].2.env_guids, vec!["e1", "e2"]);

        let split = merge_far_side_envs(vec![
            built_item("a1", 0, vec![env(1, "e1")], vec!["e1"]),
            built_item("a1", 9, vec![], vec!["near"]),
            built_item("a1", 0, vec![env(2, "e2")], vec!["e2"]),
        ]);
        assert_eq!(split.len(), 3);
    }

    #[test]
    fn does_not_break_or_create_free_fluctuation_with_siblings() {
        let left = merge_far_side_envs(vec![
            built_item("b1", 0, vec![env(1, "e1")], vec!["e1"]),
            built_item("a1", 0, vec![env(1, "e1")], vec!["e1"]),
            built_item("a1", 0, vec![env(2, "e2")], vec!["e2"]),
        ]);
        assert_eq!(left.len(), 3);

        let right = merge_far_side_envs(vec![
            built_item("a1", 0, vec![env(1, "e1")], vec!["e1"]),
            built_item("a1", 0, vec![env(2, "e2")], vec!["e2"]),
            built_item("b1", 0, vec![env(2, "e2")], vec!["e2"]),
        ]);
        assert_eq!(right.len(), 3);

        let union = merge_far_side_envs(vec![
            built_item("a1", 0, vec![env(1, "e1")], vec!["e1"]),
            built_item("a1", 0, vec![env(2, "e2")], vec!["e2"]),
            built_item("b1", 0, vec![env(1, "e1"), env(2, "e2")], vec!["e1", "e2"]),
        ]);
        assert_eq!(union.len(), 3);

        let tail = merge_far_side_envs(vec![
            built_item("b1", 0, vec![env(1, "e1")], vec!["e1"]),
            built_item("a1", 0, vec![env(1, "e1")], vec!["e1"]),
            built_item("a1", 0, vec![env(2, "e2")], vec!["e2"]),
            built_item("a1", 0, vec![env(3, "e3")], vec!["e3"]),
        ]);
        assert_eq!(tail.len(), 3);
        assert_eq!(tail[2].2.env_guids, vec!["e2", "e3"]);
    }

    #[test]
    fn refuses_merge_when_non_env_fields_differ() {
        let mut diff_syn = built_item("a1", 0, vec![env(2, "e2")], vec!["e2"]);
        diff_syn.2.required_syn_fs = FsId(1);
        assert_eq!(
            merge_far_side_envs(vec![
                built_item("a1", 0, vec![env(1, "e1")], vec!["e1"]),
                diff_syn,
            ])
            .len(),
            2
        );

        let mut diff_mpr = built_item("a1", 0, vec![env(2, "e2")], vec!["e2"]);
        diff_mpr.2.out_mpr = MprSet::from_bits(1);
        assert_eq!(
            merge_far_side_envs(vec![
                built_item("a1", 0, vec![env(1, "e1")], vec!["e1"]),
                diff_mpr,
            ])
            .len(),
            2
        );

        let mut diff_guid = built_item("a2", 0, vec![env(2, "e2")], vec!["e2"]);
        diff_guid.0 = vec!["a2".to_string()];
        assert_eq!(
            merge_far_side_envs(vec![
                built_item("a1", 0, vec![env(1, "e1")], vec!["e1"]),
                diff_guid,
            ])
            .len(),
            2
        );
    }
}
