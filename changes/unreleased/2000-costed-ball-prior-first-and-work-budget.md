---
semantics: false
breaking: false
---
- Reordered costed edit-2 ball survivors prior-first (after `pool_cap` truncation by `(cost, word)`) with NFC normalization before `surface_prior_hint` and sound remaining-floor early stopping under dynamic signals, preserving `(cost, word)` order when dynamic signals are inactive.
- Wired `SuggestWorkBudget` into `suggest` under `BudgetConfig::parse_only(max_candidates)`, keeping `candidatesTried` synchronized via `charge_parse`, recording screen probes passively without charging `maxCandidates`, and releasing the `RootNgram` reserve when `ball_screen(2)` returns a filter. Part of #2000.
