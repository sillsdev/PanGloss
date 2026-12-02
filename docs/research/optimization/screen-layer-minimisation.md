# screen-layer-minimisation

Ledger entry (format: `.claude/skills/optimization-research/references/ledger-format.md`). Back to the [ledger](README.md).

Tags: VERIFIED (code read), MEASURED (real runs), PROPOSED (not built).

- **Status:** in-progress (PR for #669, stacked on #662). MEASURED by the investigation (`swh-screen-speed.md` in the cascade-backend lane reports); the numbers below are that investigation's until the PR's own run replaces them.
- **Blowup it targets:** the cascade yes/no screen builds a DFA whose state is a set of layer-state tuples. Each raw layer is an unreduced NFA, so redundant states inside one layer multiply into the tuple count. MEASURED on one Bantu grammar: Zone 0 has 2,318 states of which about 37 are distinct; 56 words made 1,584,421 interned tuples (mean 15,380 per DFA state, 243 MB). The seven phonology layers contribute a factor of about 1.0, so the adjacent-pair pruning already catches their nondeterminism.
- **Mechanism (VERIFIED against the PR):** read each layer as an automaton over `(input, output)` pairs, with an epsilon input or output as an ordinary symbol, and determinise, trim and minimise it once per grammar before the screen's subset construction. The accepted pair strings are exactly the layer's relation, so the screen's answers are identical, not a superset. Tags and weights are dropped (the screen never reads them); a layer with edit arcs is left raw so the screen still refuses it. The subset construction is capped (`ReduceCaps`); past the cap the layer falls back to its strong-bisimulation quotient, then to the raw layer.
- **Where in PanGloss:** `rust/crates/pg-foma-runtime/src/cascade/layer/reduce.rs` (`ScreenLayers`, `NfaLayer::reduced`); the screen reads the result through `Layer`. Not a parser change: no C# counterpart.
- **Measured (MEASURED, investigation prototype, cold first pass, one process):** Bantu grammar A, 4,030 words: about 170 ms (lane run) or about 100 ms per word raw, about 100 us per word with determinised and minimised layers; yes 3,306 / no 724 in every variant. Bantu grammar B (5 layers), 3,000 words: 225 us per word raw, 54 us with the reduction. The PR's own numbers are in `reports/screen-detmin.md` of the lane.
- **Pair co-reachability pruning (MEASURED, rejected as the fix):** on (Lex, Zone 0), 6.78M reachable pairs and 2.91M live pairs, and it pruned zero extra tuples on 56 words. The tuples are live; they are redundant. Reducing the layers is the fix, a stronger prune is not.
- **Expected gain:** about 1000x on the screen's cold time on grammar A (work steps are not the unit here: the screen is not the parser, so no step count exists; wall time and tuple counts are reported).
- **Parity risk:** none for HC parses. The screen may over-accept but must never answer `no` where HC parses. The reduction preserves each layer's relation exactly, so the screen language is unchanged. Guarded by a fuzz comparison of the screen on reduced and on raw layers (identical yes/no), four planted mutations that must go red (final from the first subset member, refinement stopped after one round, quotient ignoring outputs, epsilon-input pairs dropped), named tests for the quotient and raw fallbacks, and a recall run against HC.
- **Memo/cache?** no (a once-per-grammar transformation of the layer tables, no per-word state).
- **Prior art:** subset construction and Moore partition refinement (textbook DFA minimisation); strong-bisimulation quotient for the nondeterministic fallback.
- **Issues:** sillsdev/PanGloss#669 (this), #662 (the screen DFA it speeds up).
- **Next step:** land the PR after the full recall run reads 0 losses against HC.
- **History:** 2026-12-01 measured (investigation); 2026-12-01 in-progress (PR for #669).
