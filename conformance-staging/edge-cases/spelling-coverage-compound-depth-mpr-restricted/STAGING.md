# Compound depth with an MPR production restriction

Pins the `RecursiveCompoundMprRestriction` refusal: two compounding rules whose head and non-head
stems are restricted to the MPR feature `m1`, applied up to three stems (`MaxRoots: 3`). The suite
folded the neighbouring depth cases into `spelling-coverage-compound-depth-mpr-output`, whose
output-side MPR cause is a different refusal; this restriction-side case has no suite survivor, so
the refusal lost its only end-to-end test when the frozen copy was retired (PanGloss #602).
All lexemes are invented.

FieldWorks-producible: compounding rules with head and non-head production restrictions.
Upstream PR: not opened; the conformance lead owns upstream PRs, so this row sits in
`upstream-baseline.txt` until one exists.

Oracle: founding-oracle (every signature is what C# returned on 2026-11-19; see the provenance
line in `words.yaml`).
