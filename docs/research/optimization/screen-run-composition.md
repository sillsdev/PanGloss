# screen-run-composition

Ledger entry (format: `.claude/skills/optimization-research/references/ledger-format.md`). Back to the [ledger](README.md).

Tags: VERIFIED (code read), MEASURED (real runs), PROPOSED (not built).

- **Status:** in-progress (PR on main, after #669, #683, #693 and #697). MEASURED below.
- **Blowup it targets:** the cascade yes/no screen walks a tuple of one state per layer. After per-layer minimisation (#669) a grammar with many small adjacent phonology layers still pays the product of their widths for every nondeterministic tuple, so the DFA the screen builds per word stays wide. MEASURED on an iterative-phonology grammar T (28 layers: two large lexical layers, 23 phonology layers, then three post-phonology layers of 1 to 4 states): 227 ms per word on the first 300 words of a 4,200-word list with the layers reduced one by one, 6 flushes of the screen DFA.
- **Mechanism (VERIFIED against the PR):** read each reduced layer as an automaton over `(input, output)` pairs. Compose each maximal run of adjacent layers that write no tags, have no edit arcs and can be determinised, left to right, and determinise, trim and minimise after every step (`TableLayer::compose`, `ScreenLayers::build`). Epsilon moves use the one-bit filter of Mohri, Pereira and Riley (2002): between two matched moves, every first-layer move that writes nothing comes before every second-layer move that reads nothing. The screen reads the relation of the whole stack, so replacing a run by its composition changes no answer. A step past a state, arc or work cap (`ReduceCaps::max_compose_*`) ends the run, the layers composed so far are kept, and the layer that did not fit starts the next run; `max_compose_states = 0` composes nothing (the baseline). Tagged layers stay apart because the analysis probe reads their tags; layers with edit arcs stay apart because the screen refuses them. A layer whose minimal form is past the size allowance (so it stays raw or a quotient on its own) still joins a run: it is determinised again for the composition.
- **Where in PanGloss:** `rust/crates/pg-foma-runtime/src/cascade/layer/reduce.rs` (`ScreenLayers::build`, `minimise_pairs`) and `layer/reduce/compose.rs` (`TableLayer::compose`). Not a parser change: no C# counterpart.
- **Measured through `pangloss screen` (MEASURED, pg-test-opt build with foma-tools, cold single pass, one process, loaded box; main at #693 and #697 plus this change; composition off is `max_compose_states = 0`):**

| grammar, words | composition | undecided (budget) | yes | no | us per word | dstates | flushes | tuples |
|---|---|---|---|---|---|---|---|---|
| T, first 300 | off | 0 | 184 | 116 | 226,931 | 183 | 6 | 390,134 |
| T, first 300 | on | 0 | 184 | 116 | 893 | 1,635 | 0 | 29,394 |
| T, all 4,200 | on | 0 | 2,314 | 1,886 | 149 | 12,056 | 0 | 95,448 |
| S, all 4,200 | off | 0 | 1,721 | 2,479 | 660 | 10,414 | 0 | 421,996 |
| S, all 4,200 | on | 0 | 1,721 | 2,479 | 162 | 10,353 | 0 | 168,638 |

  Rows are identical between off and on wherever both ran. Joined layers: grammar T, layers 2 to 27 (23 phonology layers, then the three post-phonology layers) into one: 95 states before (sum of the 26 reduced layers), 762 states and 11,763 arcs after. Grammar S (simultaneous deletion, 14 layers), layers 2 to 13 (nine phonology layers and the three post-phonology layers) into one: 73 states before, 118 states and 3,587 arcs after. The two large lexical layers write tags and stay apart. The composition is larger than the sum of its parts and the screen is still cheaper, because the composed layer is one deterministic factor in the tuple instead of many nondeterministic ones. Losses against HermitCrab (words it parses that the screen answers `no`): 0 of 719 on T and 0 of 1,015 on S.
- **Cost bound:** `max_compose_states` (50,000), `max_compose_arcs` (500,000) and `max_compose_work` (50,000,000) cap each step before it is reduced; past a cap the run ends and the answers stay equal to the per-layer screen's. `max_subset_work` and `max_states` still bound the determinisation of every step.
- **Conformance gate (MEASURED):** `the_screen_loses_no_conformance_reading`, scope all: 258 grammars, 268 runs, 189 grammars admitted, 0 losses, `rawDifferential` 13,554 compared and 0 differences; `cascade_w6_fuzz` 53 passed.
- **Memo/cache?** no (a once-per-grammar transformation of the layer tables, no per-word state).
- **Parity risk:** none for HermitCrab parses. Composition keeps the relation exactly, so the screen language is unchanged. Guarded by a fuzz of random layer stacks comparing screens and bounded relations of the composed against the sequential layers (0 mismatches over 60 stacks), named tests (deletion then insertion, insertion then deletion, an empty relation in a run, tagged and edit layers never join, a layer past the size allowance joins), cap tests (state, work and zero caps keep every answer), and four planted mutations that must go red (finals from the first operand only, first-operand epsilon-output moves dropped, second-operand epsilon-input moves blocked after an epsilon-output move, a tagged layer admitted into a run).
- **Prior art:** Mohri, Pereira and Riley (2002), "Weighted finite-state transducers in speech recognition": the epsilon-filter composition; textbook subset construction and Moore minimisation after each step.
- **Issues:** sillsdev/PanGloss#662 (the screen DFA), #669 (per-layer reduction); no issue of its own yet.
- **Next step:** land with the stack; then check whether the analysis probe can read a composed run (it cannot while tags stay in separate layers).
- **PROPOSED:** keep a composition only when it is not wider than the per-layer form it replaces; today every step keeps its composition, whatever its size, until a cap fires.
- **History:** 2026-12-02 in-progress, measured.
