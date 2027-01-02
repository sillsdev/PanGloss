---
semantics: false
---
- `pg-train calibrate-weights` refuses `--embed-swgt` when calibration falls back to uncalibrated prior defaults (`shrink_alpha == 0.0`), while preserving `META` alongside `SCRN`/`T0AC`/`TRNG`/`MLM1`/`MLV1`; `pg-train select-morphlm` deterministically selects winning Morph-LM parameters from `pangloss speller-bench` JSON reports while enforcing hijack, `rare_inflected_d1`, deadline, and comparison-key gates (`#2209`).
