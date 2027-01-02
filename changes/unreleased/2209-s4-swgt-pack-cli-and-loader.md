---
semantics: false
---
- `pangloss pack` gains `--attach-weights <weights.toml>` and `--strip-weights` to embed, validate, or remove unsigned `.pgpack` v2 `SWGT` speller weights while preserving signatures and other unsigned sections, and `Session::open_pack` now validates and stores embedded `SWGT` weights per slot via `Session::speller_weights_of` (`#2209`).
