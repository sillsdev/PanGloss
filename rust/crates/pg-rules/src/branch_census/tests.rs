use super::*;
use pg_grammar_model::model::StratumId;

fn lookup(node: u64, hit: bool, work: u64) {
    charge_lookup(
        node,
        StratumId(0),
        &pg_shape::Shape::default(),
        hit,
        work,
        0,
    );
}

#[test]
fn liveness_climbs_edges_and_reaches_aliases_of_live_canonicals() {
    reset();
    // 1 -> 2 -> 3 (hit); 1 -> 4 (miss); 5 folded into 2; 6 -> 5 only.
    edge(1, 2);
    edge(2, 3);
    edge(1, 4);
    alias(2, 5);
    edge(6, 5);
    for n in [1, 2, 4, 6] {
        charge_analysis(n, 10, 0);
    }
    lookup(3, true, 7);
    lookup(4, false, 5);
    let s = snapshot();
    assert_eq!(s.work, 40);
    // Only node 4 is dead: 6 lives through its alias child 5, whose canonical 2 is live.
    assert_eq!(s.dead_work, 10);
    assert_eq!(s.dead_lookup_work, 5);
    assert_eq!(s.dead_leaf_work, 10);
    assert_eq!(s.dead_nodes, 1);
    reset();
}

#[test]
fn a_repeated_shape_charges_its_lookup_work_as_duplicate() {
    reset();
    lookup(1, false, 4);
    lookup(2, false, 6);
    let s = snapshot();
    assert_eq!(s.lookups, 2);
    assert_eq!(s.distinct_lookup_shapes, 1);
    assert_eq!(s.dup_lookup_work, 6);
    reset();
}

#[test]
fn a_dead_internal_node_that_may_compound_is_bucketed_apart() {
    reset();
    edge(1, 2);
    edge(3, 4);
    mark_may_compound(3);
    for n in [1, 2, 3, 4] {
        charge_analysis(n, 10, 0);
    }
    let s = snapshot();
    assert_eq!(s.dead_work, 40);
    assert_eq!(s.dead_leaf_work, 20);
    assert_eq!(s.dead_compound_work, 10);
    assert_eq!(s.dead_internal_plain_work, 10);
    reset();
}

#[test]
fn disjoint_analysis_buckets_partition_phase_work_without_double_counting_gates() {
    reset();
    charge_analysis(1, 20, 100);
    record_required_slot(7, 30, true);
    record_prule(5, 20);
    record_dedup(3, 10, true);
    record_early_root_check(4, 15);
    record_early_root_refusal();
    record_twin_replay(6);
    record_template_work(2);
    record_cascade_work(8);
    record_transition_work(1);
    // Gate sub-counters sit inside `work` and must not reduce `unassigned_work` twice.
    record_gate_head(9, 40, true);
    record_gate_required_root_work(3, 12);
    record_gate_required_root_refusal();
    record_gate_eligible_prefix(2, 8);
    record_gate_eligible_prefix_refusal();
    record_gate_root_ends(4, 16);
    record_prefix_root(true);
    record_prefix_root(false);
    record_analysis_phase(56, 500);

    let s = snapshot();
    assert_eq!(s.work, 20);
    assert_eq!(s.required_slot_work, 7);
    assert_eq!(s.required_slot_refusals, 1);
    assert_eq!(s.prule_work, 5);
    assert_eq!(s.dedup_work, 3);
    assert_eq!(s.dedup_merges, 1);
    assert_eq!(s.early_root_work, 4);
    assert_eq!(s.early_root_refusals, 1);
    assert_eq!(s.twin_work, 6);
    assert_eq!(s.twin_replays, 1);
    assert_eq!(s.template_work, 2);
    assert_eq!(s.cascade_work, 8);
    assert_eq!(s.transition_work, 1);
    assert_eq!(s.unassigned_work, 0);
    assert_eq!(s.gate_head_work, 9);
    assert_eq!(s.gate_head_refusals, 1);
    assert_eq!(s.gate_required_root_work, 3);
    assert_eq!(s.gate_required_root_refusals, 1);
    assert_eq!(s.gate_eligible_prefix_work, 2);
    assert_eq!(s.gate_eligible_prefix_refusals, 1);
    assert_eq!(s.gate_root_ends_work, 4);
    assert_eq!(s.prefix_root_hits, 1);
    assert_eq!(s.prefix_root_misses, 1);

    let tsv = s.to_tsv();
    for needle in [
        "required_slot_work=7",
        "prule_work=5",
        "dedup_work=3",
        "early_root_work=4",
        "twin_work=6",
        "template_work=2",
        "cascade_work=8",
        "transition_work=1",
        "unassigned_work=0",
        "gate_head_refusals=1",
        "gate_required_root_refusals=1",
        "prefix_root_hits=1",
    ] {
        assert!(tsv.contains(needle), "missing {needle} in {tsv}");
    }

    // Extra unattributed steps surface in `unassigned_work`.
    record_analysis_phase(11, 0);
    assert_eq!(snapshot().unassigned_work, 11);
    reset();
}

#[test]
fn scoped_overrides_and_restores_thread_census_flag() {
    let initial = enabled();
    {
        let _on = scoped(true);
        assert!(enabled());
        {
            let _off = scoped(false);
            assert!(!enabled());
        }
        assert!(enabled());
    }
    assert_eq!(enabled(), initial);
}
