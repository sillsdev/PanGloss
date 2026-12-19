---
breaking: false
semantics: false
---

- Carry optional corpus training-text morpheme counts (`pangloss.morpheme-stats/2`) inside `.pgpack` container v2 `TRNG` sections (`#1340`), outside `package_fingerprint` and the Ed25519 publisher signature, with `pangloss pack --training-counts` (including in-place attach/replace on signed `.pgpack` files) and additive `ready.trainingCounts` / `ready.grammars[].trainingCounts` reporting.
