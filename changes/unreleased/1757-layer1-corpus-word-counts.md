---
semantics: false
---
- Add `SurfaceWordCounts` (compact NFC-keyed lookup with sparse lowercase fallback), optional `TRNG` `PackMorphemeStats` `schemaVersion: 2` corpus `wordCounts` (preserving `schemaVersion: 1` when absent) with `pangloss pack --word-counts`, static corpus wiring in `suggest`, NaN guards, and non-clamping `max_surface_word_bonus - surface_word_bonus` shifting with sound `stage_floors` early-stop bounds (#1757, #1726). Shipped `weights/default.toml` keeps `attested_word_weight = 0.0` and `doc_word_weight = 0.0`.
