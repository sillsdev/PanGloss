# Where the prior work is

## Ledger
- `docs/research/optimization/README.md` (index and entries); `docs/research/optimization/drafts/` (unmerged results from other agents).

## Issues (search all states; closed means rejected or landed)
- `gh issue list -R sillsdev/machine --label performance --state all --limit 200`
- `gh issue view 601 -R sillsdev/machine` (dead ends, do-not-re-propose) and PanGloss #103 (port check).
- PanGloss: `gh issue list -R sillsdev/PanGloss --state all --search "perf OR speedup OR memo OR slow"`; open ports: #66, #23; related: #90, #15, #144, #260.

## Existing research and design notes (`docs/research/` unless noted)
- `analysis-memo-explosion.md`, `2026-09-10-analysis-memo-fixes-for-machine.md`: the analysis memo OOM, three causes, what to port.
- `memo-is-a-net-cost.md`, `memo-sena-bisect.md`, `memo-entry-work-value.md`, `memo-eviction-tuning.md`, `docs/divergences/045-memoization-removed.md`: memo value and removal.
- `per-word-search-work-cap.md`, `step-cap-default-measurements.md`: the work cap (containment, not correctness).
- `live-frontier-memory-bound.md`, `word-memory-trace.md`: where per-word memory lives.
- `circumfix-cross-product-loading.md`: why a circumfix entry loads as a cross-product (loading cost and correctness).
- `pg-foma-typology-speedup.md`: per-construct engine timing harness (FST engine; context only, no FST work without the owner).
- `search-tree-failure-attribution.md`: attribution of failure to objects in a shared-prefix search tree.
- `docs/design/parse-cost.md`: the cost formula and where instructions are measured.
- Landing and sweeps: `.claude/skills/land-an-optimization/`; weights: `.claude/skills/retune-parser-work/`.
- Earlier sweep records and the grammar inventory live in the owner's lane tree (`optimization-workflow/`), not in the repo.

## The screen (FST cascade), when the owner asks for screen research
The guardrail "no FST work unless the owner asks" still holds; this list is for when the owner has asked.
- Code: `rust/crates/pg-cascade/src/screen.rs` (the backward pre-image screen), `rust/crates/pg-cascade/src/layer/reduce.rs` and
  `rust/crates/pg-cascade/src/layer/reduce/nfa.rs` (the one refinement and the automaton reduction), `rust/crates/pg-cascade/src/query.rs`
  (the marked screen), `rust/crates/pg-foma/src/cascade_intersect/build.rs` (how a grammar becomes the layer stack).
- Contract: `docs/adr/0017-screen-never-loses-an-hc-reading.md` (the only defect is a `no` for a word HermitCrab accepts; a cap hit is
  `undecided`), `docs/formats/screen.md` (rows, summary counters, reason codes, queries).
- Ledger rows: every row whose name starts with `screen-` in `docs/research/optimization/README.md`, and its "2026-12-08 screen pass" section
  (ranked list and the dead ends, with the number that killed each).
- Earlier notes: `docs/research/screen-morpheme-query.md`, `docs/research/cascade-copies-between-parts-and-modify.md`,
  `docs/research/cascade-simultaneous-deletion-environments.md`, `docs/fst-plan/candidate-filter-assessment.md`,
  `docs/fst-plan/cascade-vs-enumeration-experiment.md`, `docs/fst-plan/recipe-optimizer-literature.md`.
- Issues and PRs (search all states): `gh issue list -R sillsdev/PanGloss --state all --search "screen in:title"`. History in one line: #662
  forward lazy-DFA screen with a cross-word memo; #669 per-layer reduction; #703 layer-run composition; #949 and PR #997 replaced all three
  with the backward screen and removed the memo and the composition (owner decision 2026-12-08: no cross-word state).
- Counters, not wall time: the screen summary reports `preimages`, `cycleSkips`, `peakStates`, `steps` and `tableBytes`; `steps` is the
  work unit to quote. Wall time on a loaded box is provisional, as for the parser.
- A screen change has no C# counterpart: there is no Machine issue to open, and the parity argument is ADR 0017's (never a `no` for a word
  in the stack's relation), checked by `cascade_screen_agreement`, `cascade_screen_conformance_gate` and the `pg-cascade` unit tests.

### Literature read for the screen (2026-12-08; each was fetched, with what was taken)
- Berstel, Boasson, Carton, Fagnot, "Minimization of automata", https://arxiv.org/abs/1010.5318: Moore's rounds equal the depth of the
  automaton (section 4); Revuz minimises an acyclic automaton in one bottom-up pass by height, merging equal signatures (section 7).
- Allauzen, Riley, Schalkwyk, "A generalized composition algorithm for weighted finite-state transducers", Interspeech 2009,
  https://www.isca-archive.org/interspeech_2009/allauzen09_interspeech.html: composition filters remove useless epsilon paths and push
  labels forward; dynamic composition costs 5% to 10% over static.
- Allauzen, Mohri, "3-way composition of weighted finite-state transducers", https://arxiv.org/abs/0802.1465: composing three machines
  in one product, choosing per state which side drives the match.
- D'Antoni, Veanes, "Minimization of symbolic automata", POPL 2014, https://doi.org/10.1145/2535838.2535849: classical minimisation
  lifted to predicate-labelled arcs; Hopcroft's algorithm can blow up exponentially on symbolic alphabets and a symbolic variant avoids it.
- Clemente, Mayr, "Efficient reduction of nondeterministic automata with application to language inclusion testing",
  https://arxiv.org/abs/1711.09946: simulation-based quotients with transition pruning reduce more than a bisimulation quotient and cost
  more per call.
- HFST symbol documentation, https://hfst.github.io/python/3.12.1/Symbols.html: the identity symbol matches any symbol and writes the
  same one; the unknown symbol stands for every symbol outside the alphabet.
- foma `apply.c`, https://github.com/mhulden/foma/blob/master/foma/apply.c: flat arc arrays, a per-state index by symbol for high-degree states, and binary search on sorted arcs for states without flags.
- "Mata: a fast and simple finite automata library", https://arxiv.org/abs/2310.10136: useless states are removed in a single pass and
  transition lists are built by appending to ordered vectors; simulation reduction "does not help much" once its own time is counted.
- Cox, "Regular expression matching with a trigram index", https://swtch.com/~rsc/regexp/regexp4.html: a necessary-condition
  prefilter built from the n-grams every match must contain.
