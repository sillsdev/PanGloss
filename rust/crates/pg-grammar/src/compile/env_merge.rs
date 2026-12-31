//! Merges adjacent far-side environment passes of one FieldWorks affix allomorph.

use crate::model::{AffixAllomorphDef, EnvironmentDef, SourceMorphPlacement};

pub(super) type BuiltAffixAllomorph = (Vec<String>, SourceMorphPlacement, AffixAllomorphDef);

#[derive(Debug)]
struct Span {
    lo: usize,
    hi: usize,
    envs: Vec<EnvironmentDef>,
}

/// Merges contiguous passes of one FieldWorks allomorph whose only differences are `environments` and `env_guids`.
pub(super) fn merge_far_side_envs(mut built: Vec<BuiltAffixAllomorph>) -> Vec<BuiltAffixAllomorph> {
    if built.len() < 2 {
        return built;
    }
    let spans = find_merge_spans(&built);
    if spans.iter().all(|s| s.hi - s.lo < 2) {
        return built;
    }
    let mut out = Vec::with_capacity(spans.len());
    let mut drain = built.drain(..);
    for span in spans {
        let mut first = drain.next().expect("span is non-empty");
        for (_, _, rest) in drain.by_ref().take(span.hi - span.lo - 1) {
            append_unique(&mut first.2.environments, rest.environments);
            append_unique(&mut first.2.env_guids, rest.env_guids);
        }
        out.push(first);
    }
    out
}

fn find_merge_spans(built: &[BuiltAffixAllomorph]) -> Vec<Span> {
    let mut spans = Vec::new();
    let mut i = 0;
    while i < built.len() {
        let mut end = i + 1;
        let mut envs = built[i].2.environments.clone();
        while end < built.len()
            && pair_mergeable(&built[end - 1], &built[end])
            && !has_overlapping_env(&envs, &built[end].2.environments)
        {
            for env in &built[end].2.environments {
                envs.push(env.clone());
            }
            end += 1;
        }
        spans.push(Span {
            lo: i,
            hi: end,
            envs,
        });
        i = end;
    }

    // Revalidate against post-merge neighbors until fixed point so merges neither create nor alter free fluctuation.
    loop {
        let mut changed = false;
        for idx in 0..spans.len() {
            if idx + 1 >= spans.len() {
                break;
            }
            let left_merged = spans[idx].hi - spans[idx].lo >= 2;
            let right_merged = spans[idx + 1].hi - spans[idx + 1].lo >= 2;
            if !left_merged && !right_merged {
                continue;
            }
            let orig_eq = constraints_eq_with_envs(
                &built[spans[idx].hi - 1].2,
                &built[spans[idx].hi - 1].2.environments,
                &built[spans[idx + 1].lo].2,
                &built[spans[idx + 1].lo].2.environments,
            );
            let post_eq = constraints_eq_with_envs(
                &built[spans[idx].hi - 1].2,
                &spans[idx].envs,
                &built[spans[idx + 1].lo].2,
                &spans[idx + 1].envs,
            );
            if orig_eq || post_eq {
                if left_merged {
                    let peel = spans[idx].hi - 1;
                    spans[idx].hi = peel;
                    spans[idx].envs = collect_envs(&built[spans[idx].lo..spans[idx].hi]);
                    spans.insert(
                        idx + 1,
                        Span {
                            lo: peel,
                            hi: peel + 1,
                            envs: built[peel].2.environments.clone(),
                        },
                    );
                } else {
                    let peel = spans[idx + 1].lo;
                    spans[idx + 1].lo = peel + 1;
                    spans[idx + 1].envs =
                        collect_envs(&built[spans[idx + 1].lo..spans[idx + 1].hi]);
                    spans.insert(
                        idx + 1,
                        Span {
                            lo: peel,
                            hi: peel + 1,
                            envs: built[peel].2.environments.clone(),
                        },
                    );
                }
                changed = true;
                break;
            }
        }
        if !changed {
            break;
        }
    }
    spans
}

fn pair_mergeable(a: &BuiltAffixAllomorph, b: &BuiltAffixAllomorph) -> bool {
    let (ga, pa, da) = a;
    let (gb, pb, db) = b;
    // Exact duplicate environments free-fluctuate in HermitCrab and must stay separate.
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

fn has_overlapping_env(existing: &[EnvironmentDef], next: &[EnvironmentDef]) -> bool {
    next.iter().any(|env| existing.contains(env))
}

fn constraints_eq_with_envs(
    a: &AffixAllomorphDef,
    a_envs: &[EnvironmentDef],
    b: &AffixAllomorphDef,
    b_envs: &[EnvironmentDef],
) -> bool {
    a.required_mpr == b.required_mpr
        && a.excluded_mpr == b.excluded_mpr
        && a.lhs == b.lhs
        && a.required_syn_fs == b.required_syn_fs
        && env_set_equal(a_envs, b_envs)
}

fn env_set_equal(a: &[EnvironmentDef], b: &[EnvironmentDef]) -> bool {
    a.iter().all(|x| b.contains(x)) && b.iter().all(|y| a.contains(y))
}

fn collect_envs(slice: &[BuiltAffixAllomorph]) -> Vec<EnvironmentDef> {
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
    fn preserves_non_adjacent_duplicate_env_for_mutation_safety() {
        let out = merge_far_side_envs(vec![
            built_item("a1", 0, vec![env(1, "e1")], vec!["e1"]),
            built_item("a1", 0, vec![env(2, "e2")], vec!["e2"]),
            built_item("a1", 0, vec![env(1, "e1-alias")], vec!["e1-alias"]),
        ]);
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].2.env_guids, vec!["e1", "e2"]);
        assert_eq!(out[1].2.env_guids, vec!["e1-alias"]);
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
    fn adjacent_runs_cannot_merge_into_equal_env_sets_or_stretch_free_fluctuation() {
        let same_set = merge_far_side_envs(vec![
            built_item("a1", 0, vec![env(1, "e1")], vec!["e1"]),
            built_item("a1", 0, vec![env(2, "e2")], vec!["e2"]),
            built_item("b1", 0, vec![env(1, "e1")], vec!["e1"]),
            built_item("b1", 0, vec![env(2, "e2")], vec!["e2"]),
        ]);
        assert!(same_set.windows(2).all(|w| !constraints_eq_with_envs(
            &w[0].2,
            &w[0].2.environments,
            &w[1].2,
            &w[1].2.environments
        )));

        let reversed = merge_far_side_envs(vec![
            built_item("a1", 0, vec![env(1, "e1")], vec!["e1"]),
            built_item("a1", 0, vec![env(2, "e2")], vec!["e2"]),
            built_item("b1", 0, vec![env(2, "e2")], vec!["e2"]),
            built_item("b1", 0, vec![env(1, "e1")], vec!["e1"]),
        ]);
        assert_eq!(reversed.len(), 4);

        let cascade = merge_far_side_envs(vec![
            built_item("a1", 0, vec![env(1, "e1")], vec!["e1"]),
            built_item("a1", 0, vec![env(2, "e2")], vec!["e2"]),
            built_item("b1", 0, vec![env(1, "e1")], vec!["e1"]),
            built_item("b1", 0, vec![env(2, "e2")], vec!["e2"]),
            built_item("b1", 0, vec![env(3, "e3")], vec!["e3"]),
            built_item("c1", 0, vec![env(3, "e3")], vec!["e3"]),
        ]);
        assert!(cascade.windows(2).filter(|w| w[0].0 != w[1].0).all(|w| {
            let is_orig_pair = w[0].0 == ["b1"] && w[1].0 == ["c1"];
            let eq = constraints_eq_with_envs(
                &w[0].2,
                &w[0].2.environments,
                &w[1].2,
                &w[1].2.environments,
            );
            eq == is_orig_pair
        }));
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
