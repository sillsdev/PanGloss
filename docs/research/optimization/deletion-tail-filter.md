# deletion-tail-filter: why it loses no reading

Back to the [ledger](README.md#deletion-tail-filter). The argument is on paper: read against the code and tested by fuzzing (last section), not checked by a proof tool.

## What is claimed

The filter restores a deleted segment at fewer gaps than undoing the deletion everywhere does. Where it acts, for every word that no work cap stops:

1. The parser finds every reading the grammar generates for the word.
2. So it finds every reading that the search without the filter finds, and every reading of HermitCrab, because both confirm a candidate by synthesis and so report only generated readings.

It can find more than either of them ([divergence](../../divergences/gh-1556-deletion-filter-finds-more.md)).

## The condition

Decided once, at load (`install` in `deletion_tail.rs`). The filter is off for the whole grammar unless all of this holds:

- **No features, no metathesis** (`unproved_rules` in `deletion_condition.rs`).
- **Every rewrite rule is of kind 1, 2 or 3:** (1) the target is exactly one sound, with any output and any number of subrules; (2) the target is two or more sounds, two places where it stands cannot share a sound, and every output is one sound; (3) one sound inserted at every place at once.
- **A morphology the tail test can read** (`TailFacts::of` in `deletion_tail.rs`): every affix allomorph is its base, all parts once and in order, with text before or after it or both; every compound is its two members side by side; the strata share one character table; no root is a pattern. Infixes, copied bases and changed bases fail this, because the test does not know what can stand right of a segment there. Soundness does not need more: see below.
- **No site undoes what another needs** (`unsound_rules` in `deletion_shapes.rs`), no rule makes a filtered segment out of another one, and no rule looks across a run of what it changes (`refusal`).

Anything the code cannot classify counts as not met.

## The invariant

Take a word and any one way the grammar generates it: a root, a sequence of steps, and the string after each step. A shape *accepts* a string if the string can be read through it: a required node once, an optional one at most once, a star any number of times, each time as any sound it holds.

> After undoing the steps back to some point, one surviving candidate has undone exactly these steps and its shape accepts the string at that point.

It holds for the word itself. Below, each kind of step keeps it, and so does every place that drops a candidate. At the end the shape accepts the root, the lookup finds it, and synthesis confirms the reading.

## Undoing a rewrite rule

Let the rule turn `t` into `v`, and let a shape accept `v`. The shape after undoing has to accept `t`.

- **Sites do not mix.** In kinds 1 to 3 the true sites of `t` share no sound, and neither do their outputs in `v`. Synthesis never applies a rule to its own output: an iterative cursor moves past it, and simultaneous sites are all found on the input (`synthesis.rs`).
- **Each site is found.** `unsound_rules` refuses a rule where a site can lose its environment for good. A simultaneous rule of equal length, or a deletion, is undone until nothing changes. A site that waits needs only sites inside its environment, and any ring of waiting sites holds two inside each other's environment, which is refused. For other changes of length one broken environment is refused. An iterative rule needs only its later sites checked. An earlier insertion subrule never waits for a later one.
- **Repeating is enough.** With star sets one pass of a change repeats until nothing changes, `feeds_itself` holds whenever an environment can hold the deleted sound, and `unapply_subrules` repeats the subrules while a round adds something.
- **Undoing a wrong site does no harm.** Undoing adds sounds to a node, adds an optional node, or makes a node optional. The one thing that takes a match away is the mark a changed node gets. With a target of one sound and no features a marked node already holds the whole target of every subrule. Merges and simultaneous insertions do not read the mark. This is where targets of several sounds, and features, fail.
- **The filter lets the true segment through.** `DeletionTail` reads the word from its end against the suffixes. Every sound right of the gap may have been kept, changed, deleted or inserted by any rule that can run before the deletion. A rule counts as not applying only while no filtered segment that it reads has been seen. Order of suffixes, optional nodes, stars and the size limit only allow more.
- **One star per gap.** The star holds every sound allowed there and is read in any order and number, so it stands for all segments deleted in that gap.

## Undoing an affix or a compound

The matcher returns every match, so one candidate is the base of the true derivation. A copied part keeps the stars next to it, and a part whose capture came out empty is put back from its own pattern, which admits whatever it held, so this candidate accepts the true base.

One allomorph can leave many candidates, and `push_unless_covered` drops one only when another that stays covers it (`covers` in `morph/duplicates.rs`): both need the same segments, and between two of these the optional nodes and stars of the dropped one stand in order among those of the other, where a star covers any number of equal nodes and is covered only by an equal star. Two facts are enough:

- *Covering means accepting more.* Read a string through the dropped shape. Send each node used to the node that covers it, and skip the others, which are optional. That is a reading through the shape that stays.
- *Covering carries over.* If A covers B and B covers C, A covers C. So when a new candidate replaces one that had covered others, it covers them too, and in the end every candidate is covered by one that stayed.

The steps undone, the allomorph and the syntactic features are the same for all of them. So the invariant holds for the one that stayed. This argument does not ask where the base stands, so it holds for a circumfix as for a prefix.

HermitCrab's `RemoveDuplicates`, which PanGloss followed before ([divergence](../../divergences/gh-1904-duplicate-only-when-covered.md)), compares only the segments that must be there. For prefixes and suffixes the longer candidate happens to cover the shorter. For the circumfix `p- -p` in `ppqppp` it does not, and the filter then lost a reading.

For a compound, the test compares heads the same way and also asks for the same root allomorph of the other member and the same affixes on it (`push_remove_duplicates_compound_pinned`). The other member's shape does not matter any more, because its root is fixed.

## Other places that drop a candidate

| Place | Why dropping is harmless |
|---|---|
| Seen sets of the rule cascade, the templates, `WordSet`, the merge of strata | they compare the whole word: shape with flags and sets, steps so far, morphemes, non-heads, stratum and template state. Equal words have equal futures; syntactic features are widened, not dropped |
| `merge_equivalent` | alternatives of one shape are kept and expanded after the lookup; one is dropped only if the same state is already there, or if that shape has no root |
| Twin replay (`twins.rs`) | twins differ only in which allomorph their steps name; the replay adds the same words under the twin's own steps, and is not used where a word was dropped or a cap was reached |
| `ShapeGraph`, split, root and affix memos | keyed by the whole shape and the rule or stratum; a hit returns the same rows. Nothing is kept from a stopped search |
| `optional_runs` | leaves out a match only if another gives the same shape, all node values and flags equal |
| `cleared_stars` | reads a star once only where no path of the pattern can take two constraints in a row from it |
| Seen states of the matcher (`pg-fst`) | exact state, position and registers; the length limits drop only paths that cannot accept, and a star lifts them |
| Compound pre-checks (`compound_head_gate`, prefix ends, whole-word skip), affixed non-head filter, required-slot look-ahead, edge index | each drops a candidate because no root or required affix can match it, not because of another candidate; stars count as any number |
| Root lookup (`root_trie`) | follows every edge, skips optional nodes, repeats stars; its seen set drops only identical entry and allomorph pairs |
| Pruning of redundant restorations (divergence 140) | not used with star sets |

The table of ways down (`pg-cascade`, `product.rs`) belongs to the screen; the parser does not use it.

## Work caps

A word that reaches the cap is reported as incomplete, with the filter or without it. The filter makes most words cheaper and a few dearer, so a word near the cap can be cut that was not before, and the other way round. HermitCrab has no cap.
