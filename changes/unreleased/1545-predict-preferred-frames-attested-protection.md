---
breaking: false
semantics: false
---
- `predict` no longer lets zero-count synthesized `preferredFrames` candidates evict attested (`TRNG`) or open-document (`documentStats`) words from `maxCandidates`; `PREFERRED_FRAME_DISCOUNT_UNITS` is now bounded to a tie-breaker (`0.01 * UNIT`) applied only to unseen synthesized candidates, and general prefix mode reserves a bounded tail quota (`min(maxCandidates / 4, 4)` when `maxCandidates >= 4`) for unseen `preferredFrames` matches while keeping leading slots for attested/open-document words (#1545)
