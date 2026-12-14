# The joint closure applies a rule's output only to rows its focus accepts

`IntermediateBundles::build_joint` (`rust/crates/pg-foma/src/lower/intermediate.rs`) closes the
attested segment rows under every rewrite rule of a grammar, so the cascade has a token for each
feature bundle a rule can leave behind. Every rule's net is laid over every row, so the number of
rows is the cost of the build.

## What a row is

A row is a vector of feature lanes. A zero lane stands for any value (`compatible` reads it as a
wildcard), which is how an alpha variable's output is held in one row.

## What each output node makes

Synthesis (`apply_synthesis_site` in `pg-rules`, by `Kind`) fixes what output node `k` of a subrule is.

**Feature change** (the focus and the subrule's output have the same length). Output node `k` is the
segment that focus node `k` matched, with the node's pins written over its lanes and the alpha
lanes bound from the match. That segment is a real node, whose lanes are already a row of the
closure, and the match needs it to be compatible with focus node `k` (`compatible` reads an unset lane
as matching any focus value). So the rows an output can be are exactly `apply(update_k, base)` for a
closure row `base` compatible with focus node `k`. A row that is not compatible has no site, so
the rule makes nothing of it. The node's own `fresh` row (the output node's lanes over an
unconstrained segment) is not an output: no synthesis step writes it.

**Insertion, narrowing and expansion** (the lengths differ). Every output node is a new segment
(`new_seg_node`) whose lanes are the node's `node_full_lanes`, whatever the matched segments were; the
matched segments are deleted. The row is `apply(update_k, fresh)` and no base row feeds it.

A deletion has no output node and no row.

## The closure

Let `R0` be the attested rows plus the rows the affix `Modify` and `InsertContext` actions seed. The
set of rows a rule list can leave behind is the least `R` with `R0` in `R`, and for every rule,
subrule and output node `k`:

- created node: `apply(update_k, fresh_k)` is in `R`;
- feature change: `apply(update_k, base)` is in `R` for every `base` in `R` compatible with focus
  node `k`.

Before the change a feature-change node was applied to every row (and its `fresh` row was seeded),
so each cell of a grammar that folds independent cells multiplied the feature variants of all the
others, and the unconstrained `fresh` row was a wildcard token that spells as every segment it is
compatible with. The set above contains none of those rows, because no site of that rule can reach
them.

## What is and is not claimed

The invariant is a superset claim: `R` contains every row a real application produces. A real
feature change rewrites a node whose lanes are a row of `R` and compatible with the focus, so its
image is in `R` by the second bullet; a real created node is the first bullet.

Dropping the feature-change `fresh` row was checked against both engines on a real Amharic project:
the 37 words it changes from `yes` to `no` are all rejected by HC-Rust and by C# `hc.dll`, so the row
only ever added over-reports. No word HC parses changed.

The subrule's environments, `requiredPartsOfSpeech` and MPR gates are not read. Each only removes
sites, so leaving them out keeps `R` a superset. The closure is exact in the focus class and an
over-approximation in the environments.

A focus with no node-by-node correspondence to the output (a quantified or multi-segment target,
where site positions do not line up with the output nodes) and a grammar with no phonological
features (rows match by spelling) are left unrestricted, the closure as before.

## Pinned by

`a_rule_rewrites_only_rows_of_its_focus_class`, `an_inserted_segment_adds_its_own_row_and_what_later_rules_make_of_it`
and `the_overlap_fixture_closes_to_its_attested_rows` in `joint_close_tests.rs`.
