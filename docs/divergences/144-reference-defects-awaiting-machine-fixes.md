# 144: Five suite reference-defect cases where the reference gives a wrong or missing answer and the Machine fix is unmerged or awaits an oracle pin refresh

Kind: behavioural (C# defects, confirmed reference defects).
Status: temporary: delete each case from the line below when its sillsdev/machine fix lands, the suite's row closes and the oracle pin moves. Delete this entry when the line is empty.

Reference-defect rows: `edge-cases/compound-metathesis-root-drop` (sillsdev/machine#500; PanGloss#1242), `edge-cases/simultaneous-rule-deleted-node-shift` (sillsdev/machine#691, #692; PanGloss#1245), `edge-cases/underspecified-phoneme-cells-featureless` (sillsdev/machine#687; PanGloss#1260), `edge-cases/simultaneous-subrule-genuine-overlap` (sillsdev/machine#727; PanGloss#1544; `зи` on sillsdev/machine#701), `edge-cases/epenthesis-then-swap-with-root-keeps-its-edge` (sillsdev/machine#650). Each row is a temporary divergence from hc.dll; delete a case from this line when its row closes.

## What hc.dll does

- **Compound plus metathesis (`aspa`).** hc.dll returns an analysis with no root morph, because the zero-width morph takes the one node the root owns and the compounding rule then rebuilds the morphs from node parents. PanGloss keeps the root and counts each route.
- **Simultaneous rule after a deletion (`bmn`).** hc.dll pairs a simultaneous rule's output with the contiguous node range of the match, deleted nodes included (`FeatureSynthesisRewriteSubruleSpec.cs:30-34`), so the output shifts past a deleted node. PanGloss skips deleted nodes, so every root that generates `bmn` is found.
- **Odd runs under a self-overlapping simultaneous rule (`kyyy`, `kyyyyy` and the other `simultaneous-subrule-genuine-overlap` words with an `intended` row).** hc.dll does not give the intended answer; the suite's `Won't fix:` rows (`sillsdev/machine#727`, ADR 0014) pass on either the expected or `intended` answer. PanGloss unapplies every site of a simultaneous rule from the surface shape (PanGloss#1544) and passes `зи` (`sillsdev/machine#701`, PanGloss#1700). The overlapping rules are reported by `rule-diagnostics` (`change-many-overlap`).
- **A swap after an epenthesis (`mimimi`, `mimiim`).** hc.dll rebuilds overlapping morph ranges after a swap, so its next swap skips a pair: it rejects `mimimi` and reads `mimiim`. PanGloss answers both as the suite's `intended` rows say (sillsdev/machine#650).
- **Featureless letters (`non`, `noq`, `kity`, `gkity`).** The reference loader gives a featureless letter an empty feature structure, so two featureless letters unify; HCLoader keeps them apart by their spelling. PanGloss does not yet answer these four words as the suite's `intended` rows say (PanGloss#1260, pending in `PENDING_REFERENCE_DEFECT_ROWS`).

The suite's `status.yaml` rows hold the exact `intended` answers and the evidence. Cases PanGloss answers as intended are in `rust/tools/known-conformance-divergences.txt`, because the C# driver grades `words.yaml` and cannot read `intended`.
