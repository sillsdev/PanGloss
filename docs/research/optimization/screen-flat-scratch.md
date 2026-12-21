# screen-flat-scratch

Ledger entry (format: `.claude/skills/optimization-research/references/ledger-format.md`). Back to the [ledger](README.md).

Tags: VERIFIED (code read), MEASURED (real runs), PROPOSED (not built).

- **Status:** landed (#1053, flat scratch arena, merged 2026-12-09; #1471, generation-stamped dense index, merged 2026-12-18). The third change of #1042, epsilon removal fused into the product, was not built and is dropped: #1053 found that liveness needs the whole raw graph first, so fusing needs a different trim order. The profile and the time split below were measured before either; sentences that call the change PROPOSED are of that date.
- **Blowup it targets:** not a blowup, a constant factor paid 3 to 36 times per word. VERIFIED: one pre-image allocates a dense index of (layer states) x (automaton states) cells and fills it, two fresh vectors per product node, and then `TokenNfa::reduced` walks the result in about ten passes with about twenty more allocations (reverse arcs, liveness, epsilon closure rows, refinement buffers, merged rows, renumbered rows). The epsilon arcs the product writes are removed again one pass later. The block plan is recomputed per word although it depends only on the grammar.
- **Measured (MEASURED, earlier profile of the same code, 500 words of the Tamil lane grammar, instrumented timers and callgrind; recorded with PR #997):** product construction 17% of the run phase, `reduced` 55% (epsilon closure 10%, liveness 6%, refinement 31%, rebuild and renumber 8%), the rest 28%; about 20% of instructions are in malloc, realloc and free. One pre-image is about 300,000 instructions for an automaton of 100 to 320 states. A narrower attempt, flat triples inside the refinement only, gave no gain (+4% instructions) and was dropped.
- **Time split per grammar (MEASURED 2026-12-08, timers in a measurement build, optimised test profile, loaded box; shares of product + reduction + top test, wall time because the three parts share one step counter):**

| grammar | pre-images | product | reduction | top test | zeroing the dense index (inside product) |
|---|---|---|---|---|---|
| Tamil lane grammar (T) | 13,972 | 23% | 77% | 0.4% | 0.8% |
| Northern Sami lane grammar (S) | 18,000 | 28% | 71% | 0.4% | 6.7% |
| Swahili lane grammar (W) | 5,357 | 29% | 64% | 6.7% | 0.9% |
| Sena | 1,656 | 38% | 58% | 3.9% | 2.5% |
| Indonesian | 736 | 35% | 64% | 0.6% | 0.4% |
| Aweti | 2,930 | 40% | 60% | 0.2% | 0.1% |

  The reduction is the larger part everywhere. The dense index matters on one grammar today (S, whose second layer has 6,398 states: about 360,000 cells are cleared per word for one pre-image). With layer runs composed ([screen-run-composition](screen-run-composition.md)) that one clear becomes 30% of what is left on S (78 ms of 260 ms), so the stamped index of change (2) is worth building only together with composition.
- **Mechanism (PROPOSED):** three storage changes, no algorithm change. (1) The automaton becomes offset-plus-value arrays (CSR), and the screen owns one scratch arena that every pre-image of every word reuses; nothing in it survives a word. (2) The dense index is stamped with a generation number, or only the touched cells are reset, so a pre-image no longer pays for cells it never visits. (3) Epsilon removal moves into the product: only the start and the targets of token arcs become nodes, and the closure is taken while building, so the raw epsilon lists, their reverse index and one pass disappear. The per-grammar block plan is computed once in `Screen::new`. A fourth, optional change is a worklist in the refinement: after the first round, re-sign only the states with a successor whose block changed (the one-pass alternative is rejected, see [screen-one-pass-quotient](screen-one-pass-quotient.md)).
- **Where in PanGloss:** `rust/crates/pg-cascade/src/screen.rs` (`preimage`, `run`, `block`), `layer/reduce/nfa.rs` (`TokenNfa`, `reduced`), `layer/reduce.rs` (`refine` takes buffers). Not a parser change: no C# counterpart.
- **Expected gain (estimate):** 1.2x to 1.5x fewer instructions per word on every grammar: most of the 20% allocator share, the 8% rebuild, and part of the 10% closure. It does not change the number of pre-images or steps.
- **Parity risk:** none. The same automaton is computed; node numbering stays the discovery order the two index paths already share. Gate: rows byte-identical on every grammar, the `pg-cascade` unit tests and mutations unchanged, plus two tests that are missing today: the dense and the hash index give the same answer (the limit is a constant, so the hash path is untested), and a cap stops the fused closure.
- **Build cost and memory:** none at build. Per thread, one arena that grows to the largest pre-image of the run and is bounded by the existing byte cap; charge it to the cap (today the raw pre-image is not charged at all).
- **Memo/cache?** no. Scratch is cleared per pre-image; it holds no result of an earlier word.
- **Prior art:** foma `apply.c` (https://github.com/mhulden/foma/blob/master/foma/apply.c): flat arc arrays with a per-state index; taken: the layout. "Mata: a fast and simple finite automata library" (https://arxiv.org/abs/2310.10136): useless states are removed in a single pass, and transition lists are built by appending to ordered vectors; taken: trim and renumber in one pass over flat rows.
- **Issues:** conflicts with sillsdev/PanGloss#1000 (each thread's fork needs its own arena; do this after #1000 lands) and #1009 (same file). Its own issue is #1042.
- **Next step:** a callgrind before and after on 150 words of T and 20 of Aweti for change (1) alone; keep it only above a 10% instruction cut.
- **History:** 2026-12-08 idea; 2026-12-08 measured (time split).
  2026-12-09 built as a draft (#1042): one scratch arena per screen, flat rows, dense index reset by touched cells, block plan once. MEASURED (callgrind, 150 words of Tamil, 20 of Aweti, release): about 16% fewer instructions per word on T, about 1% on Aweti; rows and steps identical. The fused epsilon removal is not built: liveness needs the whole raw graph first.
