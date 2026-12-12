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
lanes bound from the match. The match reads an unset lane as matching any focus value, which is what
`compatible` does with a lane that is full or zero. So the segment can be

1. a row of the closure that is compatible with focus node `k`; or
2. a segment of which nothing is known beyond what the focus requires, the **unconstrained node**
   `U` (every lane full): a bare node that no row stands for, such as one a lexical or created
   segment leaves unset on the lanes the focus does not pin. `apply(update_k, U)` is the node's own
   `fresh` row.

A row that is not compatible with focus node `k` is neither, so the rule has no site on it.

**Insertion, narrowing and expansion** (the lengths differ). Every output node is a new segment
(`new_seg_node`) whose lanes are the node's `node_full_lanes`, whatever the matched segments were; the
matched segments are deleted. The row is `apply(update_k, fresh)` and no base row feeds it.

A deletion has no output node and no row.

## The closure

Let `R0` be the attested rows. The set of rows a rule list can leave behind is the least `R` with
`R0` in `R`, and for every rule, subrule and output node `k`:

- always: `apply(update_k, fresh_k)` is in `R` (a created node's whole output; a feature-change
  node applied to `U`);
- feature change: `apply(update_k, base)` is in `R` for every `base` in `R` compatible with focus
  node `k`.

Before the change a feature-change node was applied to every row, so each cell of a grammar that
folds independent cells multiplied the feature variants of all the others. The set above contains
none of those rows, because no site of that rule can reach them.

## What is and is not claimed

The invariant is a superset claim: `R` must contain every row any real application produces. It is
the old closure with the applications a rule cannot make removed, and the old closure always held the
`U` rows, so none of those is lost.

`U` is not derived from a source this document can name. In a real Amharic project two rules suffice to
need it (a literal three-to-one narrowing rule, and a feature rule that removes consonant length); the
row `U` with the new length is what keeps twelve HC-parsed words answered `yes`, and dropping the
`fresh` row of feature-change nodes lost them. How a bare node reaches the feature rule there is not
identified, so the `fresh` seeding stays as the safe superset and a differential test pins it.

The subrule's environments, `requiredPartsOfSpeech` and MPR gates are not read. Each only removes
sites, so leaving them out keeps `R` a superset. The closure is exact in the focus class and an
over-approximation in the environments.

A focus with no node-by-node correspondence to the output (a quantified or multi-segment target,
where site positions do not line up with the output nodes) and a grammar with no phonological
features (rows match by spelling) are left unrestricted, the closure as before.

## Pinned by

`a_rule_rewrites_only_rows_of_its_focus_class`, `an_inserted_segment_adds_its_own_row_and_what_later_rules_make_of_it`
and `the_overlap_fixture_closes_to_a_few_rows_over_its_attested_ones` in `joint_close_tests.rs`.
