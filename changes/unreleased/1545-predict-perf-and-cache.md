---
breaking: false
semantics: false
---
- Cache `ClassCatalog` inside `EdgePrefixIndex`, replace Turkish `get_folded` linear scan with a sparse `O(1)` `folded_turkish` map in `SurfaceWordCounts`, defer Stage-1 `predict` live parsing to final winning attested candidates (reading `VerdictCache` only during Stage 1), add bounded doc-version-safe `PredictCache` on `WorkspaceOverlay`, align `predict` `complete: true` cap honesty with ADR 0032 (`deadline` wording), protect exact supplied stems ahead of official edit-1 stems in `merge_stems_with_quota` (and query the supplied overlay before official fuzzy trie walks), and merge required-suffix surface prefix states in `constrain` even when another template also accepts the prefix (#1545).
