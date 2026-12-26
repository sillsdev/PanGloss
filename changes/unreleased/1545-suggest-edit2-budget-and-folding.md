---
breaking: false
semantics: false
---
- Bound edit-2 `ball_screen` to half the remaining request deadline (matching edit-1, staying unbounded when no deadline is set) and thread cooperative stop callbacks through edit-ball build, NFA reduction/determinisation, pre-image product, and survivor enumeration so `suggest` respects `timeoutMs` without multi-second overshoots (#1545).
- Enable Turkish `İ`/`I` surface-word folding in `suggest_signals` for Turkish grammar sessions so `suggest` ranking matches `TRNG` v2 and open-document surface word counts (#1545).
- Fix `stage_floors[2]` to use two minimum edits (`offset[2] + scaled(2 * min_edit)`) and cap dynamic-signal Stage-2 search after `min(maxSuggestions * 4, 64)` accepted edit-2 candidates once `maxSuggestions` results are held, keeping Stage 1 exhaustive (#1545).
