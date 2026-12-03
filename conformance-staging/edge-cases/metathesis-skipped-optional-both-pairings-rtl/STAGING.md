# STAGING: metathesis-skipped-optional-both-pairings-rtl

The sibling of `metathesis-skipped-optional-both-pairings` with `pr1` `rightToLeftIterative` (PanGloss #392,
divergence 132, sillsdev/machine#649). hc.dll's pairing of a skipped optional node depends on the matcher
direction: with a right-to-left analysis it keeps the clean pairing (the switch with the other switch) and
misses the pairing that hands the skipped node to a switch. PanGloss keeps both pairings in either direction.

- Red on origin/main: `asa` gave `R0|asa` and `R1|asa` without `PRE+R0|+?asa`, `astt` gave `R2|astt` and
  `R3|astt` without `PRE+R2|+?astt`, and `+asa` gave no parse. Green with the `metathesis.rs` change.
- Every row is generation truth, from `pangloss generate` and from hc.dll's own `GenerateWords`
  (docs/divergences/evidence/132/generate-probe-rtl.tsv). hc.dll's parser (sillsdev/machine
  `d492d100`) finds `R0|asa`, `R1|asa`, `R2|astt` and `R3|astt` only. The matching entry is in
  `rust/tools/oracle-conformance-known-divergences.json`.
- Graduation: `conformance/edge-cases/metathesis-skipped-optional-both-pairings-rtl/`. The suite's rows are
  the reference's; `pangloss_expectations` in the known-divergences file excuses the three mismatches.

upstream: https://github.com/sillsdev/fieldworks-parser-conformance/pull/110

Oracle: forward-synthesis; hc.dll (sillsdev/machine d492d100, hc-conformance self-check) lacks `PRE+R0|+?asa` and `PRE+R2|+?astt`.
