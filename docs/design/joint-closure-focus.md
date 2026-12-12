# The joint closure applies a rule's output only to rows its focus accepts

`IntermediateBundles::build_joint` (`rust/crates/pg-foma/src/lower/intermediate.rs`) closes the
attested segment rows under every rewrite rule of a grammar, so the cascade has a token for each
feature bundle a rule can leave behind. Every rule's net is laid over every row, so the number of
rows is the cost of the build.

## What a row is

A row is a vector of feature lanes. A zero lane stands for any value (`compatible` reads it as a
wildcard), which is how an alpha variable's output is held in one row.

## What each output node makes

Synthesis (`apply_synthesis_site` in `pg-rules`, by `Kind`) fixes what the output node `k` of a
subrule is. There are two shapes that produce a row.

**Feature change** (the focus and the subrule's output have the same length). Output node `k` is the
segment that focus node `k` matched, with the node's pins written over its lanes and the alpha
lanes bound from the match. A segment whose row is not compatible with focus node `k` is not
matched by it, so the rule has no site there and makes nothing of that row. The row an output can
be is therefore `apply(update_k, base)` for a base compatible with focus node `k`, and nothing else:
the output node's own lanes alone (`fresh`) are not an output, because no segment is built from
them.

**Insertion, narrowing and expansion** (the lengths differ). Every output node is a new segment
(`new_seg_node`) whose lanes are the node's `node_full_lanes`, whatever the matched segments were;
the matched segments are deleted. The row is `apply(update_k, fresh)` and no base row feeds it.

A deletion has no output node and no row.

## The closure

Let `R0` be the attested rows. The set of rows a rule list can leave behind is the least `R` with
`R0` in `R`, and for every rule, subrule and output node `k`:

- feature change: `apply(update_k, base)` is in `R` for every `base` in `R` compatible with focus
  node `k`;
- created: `apply(update_k, fresh_k)` is in `R`.

The closure computes exactly that least fixed point (the rows reopen on every row added, and a pair
rule's `Exact` plan adds the images synthesis makes of its focus rows). Before the change a
feature-change node was applied to every row, so each cell of a grammar that folds independent
cells multiplied the feature variants of all the others; the fixed point above contains none of
those rows because no site of that rule can reach them.

## What is and is not read

The subrule's environments, `requiredPartsOfSpeech` and MPR gates are not read. Each only removes
sites, so leaving them out keeps `R` a superset of what synthesis reaches and never drops a row it
makes. The closure is exact in the focus class and an over-approximation in the environments.

A focus with no node-by-node correspondence to the output (a quantified or multi-segment target,
where site positions do not line up with the output nodes) and a grammar with no phonological
features (rows match by spelling) are left unrestricted, the closure as before.

## Pinned by

`a_rule_rewrites_only_rows_of_its_focus_class`, `an_inserted_segment_adds_its_own_row_and_what_later_rules_make_of_it`
and `the_overlap_fixture_closes_to_its_attested_rows` in `joint_close_tests.rs`.
