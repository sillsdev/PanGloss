---
breaking: false
semantics: false
---
- `predict` no longer lets zero-count synthesized `preferredFrames` or `preferredClasses` candidates evict attested (`TRNG`) or open-document (`documentStats`) words from `maxCandidates`; their discounts are now bounded tie-breakers (`0.01 * UNIT` and `0.005 * UNIT`) applied only to unseen synthesized candidates, and general prefix mode reserves a bounded tail quota (`min(maxCandidates / 4, 4)` when `maxCandidates >= 4`) for unseen `preferredFrames` matches while keeping leading slots for attested/open-document words (#1545)
