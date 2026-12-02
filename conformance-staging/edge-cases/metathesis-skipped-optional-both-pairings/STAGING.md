# STAGING: metathesis-skipped-optional-both-pairings

Pins PanGloss #392 (divergence 132, sillsdev/machine#649): when a metathesis rule's analysis steps
over an optional node a deletion's analysis restored between the switches, analysis must keep both
pairings, the switch with the other switch and the switch with the skipped node, because either can
be the one a lexical entry needs. Prefix `pp+`, rule `s a -> a s`, rewrite `p -> 0`; `saa` and `satt`
are nouns so the prefix cannot apply to them.

- Red on origin/main (`7d05c5c9c`): `asa` gave `R0|asa` and `R1|asa` without `PRE+R0|+?asa`, `astt` gave
  `R2|astt` and `R3|astt` without `PRE+R2|+?astt`, and `+asa` gave no parse. Green with the `metathesis.rs` change.
- Every row is generation truth (`pangloss generate` from each root).
  hc.dll (sillsdev/machine `1ddef2bd2f1503717de95556116df8e4a63846d6`, the cached driver the oracle tooling builds) finds `R0`, `PRE+R0` and
  `PRE+R2` but not `R1|asa` or `R3|astt`: it keeps only the pairing that hands the skipped p to a
  switch. The matching entry is in `rust/tools/oracle-conformance-known-divergences.json`.
- Suggested sillsdev/machine#649 acceptance criterion: analysis keeps both pairings; a fix that keeps
  only the clean pairing loses `PRE+R0|asa`.
- Related staged fixtures: `metathesis-skipped-optional-left-to-right-iterative` (same grammar, analysis matching left to right: hc.dll and PanGloss agree, no split) and `metathesis-restored-segment-left-to-right-iterative`.
- Graduation: `conformance/edge-cases/metathesis-skipped-optional-both-pairings/`, with `R1|asa` and `R3|astt` as `status.yaml` reference-defect rows citing machine#649.

Oracle: forward-synthesis; hc.dll (sillsdev/machine 1ddef2bd2f1503717de95556116df8e4a63846d6, hc-conformance self-check) lacks `R1|asa` and `R3|astt`.
