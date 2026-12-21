# screen-inert-layer-skip

Ledger entry (format: `.claude/skills/optimization-research/references/ledger-format.md`). Back to the [ledger](README.md).

Tags: VERIFIED (code read), MEASURED (real runs), PROPOSED (not built).

- **Status:** parked, measured on the uncomposed chain. 2026-12-21: with composed runs (#1047, #1134) and the last layer searched together with the top (#1184), the three lane grammars run 1 or 2 pre-images per word (`screen.preimages`, 5,000 words each), so the 47% to 74% below no longer exists there. Re-measure on Aweti or Amharic before building anything.
- **Blowup it targets:** the backward screen runs every layer for every word, and most layers do nothing to most words. A phonology rule that rewrites or deletes one segment class leaves a word without those segments untouched, yet the screen still builds the product of the layer with the word's automaton and reduces it, only to get the same automaton back. VERIFIED: `Screen::run` has no test that skips a layer (`rust/crates/pg-cascade/src/screen.rs`); the only skip is the repeat detection inside a block of identical layers.
- **Measured (MEASURED, throwaway counters in a measurement build of the backward screen, 2026-12-08; a pre-image is counted as unchanged when the reduced result equals its input automaton):**

| grammar | words | layers | pre-images | unchanged | share |
|---|---|---|---|---|---|
| Tamil lane grammar (T) | 500 | 30 | 13,972 | 6,911 | 49% |
| Northern Sami lane grammar (S) | 500 | 38 | 18,000 | 13,400 | 74% |
| Swahili lane grammar (W) | 500 | 12 | 5,357 | 3,879 | 72% |
| Sena | 500 | 5 | 1,656 | 806 | 49% |
| Aweti | 100 | 105 | 2,930 | 1,371 | 47% |
| Indonesian | 70 | 12 | 736 | 68 | 9% (38% have the same language in a different automaton) |

  An unchanged pre-image costs about as much as one that changes the automaton: the product and the reduction both walk the whole automaton.
- **Mechanism (PROPOSED):** per layer, once per grammar, compute a token set `touched` such that the layer restricted to strings without those tokens is exactly the identity. Per word, keep the set of tokens on the automaton's arcs; when it does not meet `touched`, the pre-image is the automaton itself and the step is skipped. `touched` is found by a fixpoint on the reduced layer: start from the outputs of every arc that is not `x:x` and the tokens that lead to a state with an epsilon-output arc, and add tokens until the part of the layer reachable over the rest is a total identity.
- **Where in PanGloss:** `rust/crates/pg-cascade/src/screen.rs` (`Screen::read` for the per-grammar sets, `run` for the test), `layer/reduce/nfa.rs` (the automaton's token set). Not a parser change: no C# counterpart.
- **Expected gain (estimate with a measured ceiling):** at most the shares above, so up to 2x on T and Sena and up to 4x on S and W. The token test finds fewer than the ceiling: a layer whose trigger token is in the word but whose context is not still runs. [screen-run-composition](screen-run-composition.md) removes the same waste more completely where it applies (after composition 3 of 998 pre-images on T are unchanged), so this entry is for the layers composition leaves alone: with untagged runs composed, 25% of the remaining pre-images on W are still unchanged, and Aweti keeps 105 layers.
- **Parity risk:** none for HermitCrab parses if `touched` is exact. Skipping is sound only when the true pre-image is contained in the automaton kept; an identity that is not total would make the kept automaton larger than the pre-image (over-acceptance, allowed by ADR 0017, but a row change), and a missed non-identity arc would make it smaller (a lost reading). So the fixpoint demands a total identity, and the gate is equality: rows byte-identical on every grammar, a property test that a skipped step equals the computed one on random layers and automata, and a mutation that drops one token from `touched`.
- **Build cost and memory:** one bitset of the alphabet per layer; one pass per layer at build. Per word, one bitset for the automaton, updated when a step adds arcs.
- **Memo/cache?** no. `touched` is a per-grammar table; the automaton's token set lives for one word.
- **Prior art:** foma `apply.c` (https://github.com/mhulden/foma/blob/master/foma/apply.c) indexes arcs by symbol so that an application step looks only at arcs the input can take; taken: decide from the symbols present before walking the machine.
- **Issues:** none yet. sillsdev/PanGloss#957 (richer phonology environments) raises the value: more layers, each touching few words.
- **Next step:** build `touched` in a measurement build and count how many of the unchanged pre-images the token test finds on T, S and W; build the skip only if it finds more than half and composition has not landed first.
- **History:** 2026-12-08 measured (ceiling).
