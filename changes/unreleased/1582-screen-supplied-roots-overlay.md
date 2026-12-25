---
semantics: false
---
- Screen plain `screen` requests (without mark queries) with active supplied roots via a bounded (`1 MiB`) root-only overlay layer (`ExtraTop` / `TopMode::Union`), sharing the prebuilt grammar cascade with zero rule-layer recompilation; add `TopMode::Replace` as the seam for `#1698`. Oversized overlays, compounding non-head matches, wildcards, and mark-query requests continue returning `undecided(lexicon.supplied-roots)` (#1582).
