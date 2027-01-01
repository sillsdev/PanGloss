---
semantics: false
---
- `why-not` and `screen` now accept `--guess[=true|false]` and `--refuse-listed-stem-guesses` (exit 2 when guessing is off). `why-not` reports a dedicated `listed_stem_guess_refused` failure naming the refused guessed stem and matched listed stem when a pattern-root candidate's guess is dropped; `screen` stays ADR 0017 sound without FST changes (#2160).
