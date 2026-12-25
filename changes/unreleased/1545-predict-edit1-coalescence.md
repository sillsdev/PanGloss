---
breaking: false
semantics: false
---

Extend the read-only `predict` serve op (`#1545` Slice D) with `maxEdits: 1` Damerau-Levenshtein fuzzy prefix matching (with optional `pangloss.costTable/1` weighting) across official and `pgl_...` supplied root tries and attested `SurfaceWordCounts`, grading final candidate `edits` and `kind` (`"exact" | "prefix" | "edit"`) from the realized surface word so stem-final softening (e.g. `kitab` -> `kitap` -> `kitabı`) returns `edits: 0, kind: "prefix"`. Add a lazily cached, bounded pure-Rust 1–2 edge-prefix surface coalescence table so phonologically fused prefix pairs (e.g. `tu- + a- -> twa-`, `ku- + e- -> kwe-`) match at `maxEdits: 0`.
