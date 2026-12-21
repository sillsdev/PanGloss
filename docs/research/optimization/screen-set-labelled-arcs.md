# screen-set-labelled-arcs

Ledger entry (format: `.claude/skills/optimization-research/references/ledger-format.md`). Back to the [ledger](README.md).

Tags: VERIFIED (code read), MEASURED (real runs), PROPOSED (not built).

- **Status:** landed (#1093, per-word automaton, merged 2026-12-10; #1164, reducer, table and product, merged 2026-12-11). The numbers below were measured before both.
- **Blowup it targets:** every arc of the pre-image automaton carries one token, and every class arc of a layer is stored once per member token. VERIFIED: `Table::read` probes each state with each token and stores one arc per hit (`rust/crates/pg-cascade/src/screen.rs`), `pair_arcs` expands class arcs per member (`layer/reduce.rs`), and in `preimage` a layer state with an epsilon-output class arc adds one automaton arc per member for every node it meets. So a layer that deletes "any segment of class C" makes the pre-image insert every member of C, as parallel arcs to one target, and the refinement then sorts and compares all of them. Work per automaton state grows with the alphabet.
- **Measured (MEASURED, release build of the backward screen, `pangloss screen`, summary counters; steps are the screen's own work unit):**

| grammar | words | pre-images per word | steps per pre-image | peak states | steps per pre-image per peak state |
|---|---|---|---|---|---|
| Sena | 2,000 | 3.3 | 477 | 21 | 23 |
| Swahili lane grammar (W) | 2,000 | 10.7 | 439 | 45 | 10 |
| Tamil lane grammar (T) | 2,000 | 28.0 | 2,935 | 324 | 9 |
| Northern Sami lane grammar (S) | 2,000 | 36.0 | 2,391 | 133 | 18 |
| Indonesian | 70 | 10.5 | 10,258 | 105 | 98 |
| Aweti | 206 | 29.1 | 18,020 | 134 | 134 |
| Amharic | 30 | 16.4 | about 3,200,000 | 1,559 | about 2,000 |

  The last column is the signal: the three grammars at the bottom do 5 to 200 times more work per automaton state than the lane grammars. On Amharic 23 of 30 words end `undecided: budget.screen-steps` at the 50,000,000-step cap after about 2.6 s each.
- **Parallel arcs (MEASURED 2026-12-08, throwaway counters in a measurement build: arcs of every reduced pre-image automaton against its distinct `(source, target)` pairs, which is what set labels would store):**

| grammar | alphabet (tokens) | pre-images counted | arcs | distinct pairs | arcs per pair |
|---|---|---|---|---|---|
| Sena | 43 | 1,656 | 69,736 | 32,806 | 2.1 |
| Swahili lane grammar (W) | 34 | 5,357 | 243,686 | 111,002 | 2.2 |
| Tamil lane grammar (T) | 51 | 13,972 | 3,164,917 | 1,368,823 | 2.3 |
| Northern Sami lane grammar (S) | 81 | 18,000 | 3,911,046 | 1,668,431 | 2.3 |
| Indonesian | 68 | 736 | 718,788 | 53,770 | 13.4 |
| Aweti | 130 | 2,930 | 3,779,648 | 165,560 | 22.8 |
| Amharic (one word, the only one the counters finished on) | 547 | 5 | 1,562,341 | 57,460 | 27.2 |

  So the wide-alphabet grammars carry 13 to 27 arcs where a set label would carry one, and the lane grammars about two. The tables show the same thing at build time: one Amharic layer has 2 states and 143,936 explicit arcs (any member of one class rewritten to any member of another), and that layer is most of the grammar's 2.0 MB of tables.
- **Mechanism (PROPOSED):** label an automaton arc with a token set, and keep the three arc shapes of a layer state apart in the screen's table: explicit `(output, input)` arcs as today, identity arcs over a set (`x:x` for `x` in `S`), and epsilon-output arcs over a set (the input is any member of `S`). A pre-image step then makes one arc where it makes `|S|` today: an identity-set arc against an automaton arc labelled `R` gives one arc labelled `S ∩ R`; an epsilon-output set arc gives one arc labelled `S`. The quotient compares, per target block, the union of the label sets, which is exactly bisimulation on the expanded automaton. The sets are found once per grammar when the table is read, by grouping a state's arcs by target and shape; the layer reduction is unchanged.
- **Where in PanGloss:** `rust/crates/pg-cascade/src/screen.rs` (`Table`, `preimage`, `top_writes_into`), `layer/reduce/nfa.rs` (`TokenNfa` arcs and the signature in `reduced`). Not a parser change: no C# counterpart.
- **Expected gain (estimate from the measured ratio):** arcs stored and compared fall 13x on Indonesian, 23x on Aweti and about 27x on Amharic; steps fall by less, because a set intersection costs alphabet / 64 word operations: 5x to 10x fewer steps on Indonesian and Aweti is the working estimate. On Amharic the automata are also wide in states (peak 1,559 to 1,922), so set labels alone may not bring the capped words under the step cap. About 2x fewer arcs, and no clear gain, on T, S, W and Sena. A relation arc over two sets (any of `S` rewritten to any of `R`) is needed for the Amharic layer above; the three shapes in Mechanism do not cover it.
- **Parity risk:** none for HermitCrab parses if labels are exact. A set-labelled arc stands for the same strings as its expansion; the per-target union keeps the quotient equal to today's. A label that is too wide only adds strings (over-acceptance, allowed by ADR 0017); a label that is too narrow would be a lost reading, so the test is expansion equality: expand every set-labelled automaton and compare it with the token-labelled one on random stacks with class arcs, and plant a mutation that drops one member.
- **Build cost and memory:** tables shrink (one arc per set, plus the interned sets: alphabet / 8 bytes each). The per-word automaton shrinks by the same factor. Set intersection costs alphabet / 64 word operations per arc pair, so tiny alphabets must not pay for it: keep single-token labels as a plain token.
- **Memo/cache?** no. Interned label sets live in the per-grammar table; sets made during a word are scratch for that word.
- **Prior art:** D'Antoni and Veanes, "Minimization of symbolic automata" (POPL 2014, https://doi.org/10.1145/2535838.2535849): automata with predicate-labelled arcs and minimisation lifted to them; taken: the label is a set and minimisation must compare labels per target, never enumerate members. HFST's identity and unknown symbols (https://hfst.github.io/python/3.12.1/Symbols.html): one arc standing for "any other symbol, copied"; taken: the identity-over-a-set arc shape.
- **Issues:** interacts with sillsdev/PanGloss#957 (restoring phonology environments enlarges these automata; set labels are what keeps that affordable) and #941 (multi-token focus rules add class arcs). No issue of its own yet.
- **Next step:** the count is done (table above). Next is the smallest build: set labels in the automaton and its quotient only (`TokenNfa` arcs become `(set, target)`, the pre-image groups its output by target), tables unchanged, measured in steps on Indonesian and Aweti with rows byte-identical. The table-side shapes come second.
- **History:** 2026-12-08 idea; 2026-12-08 measured (13 to 27 parallel arcs per state pair on three wide-alphabet grammars).  2026-12-10 slice 2 built (draft).
