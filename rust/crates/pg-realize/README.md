# pg-realize

Resolves a `pg-parse` word analysis into display data, as an additive layer on top of the frozen
parity engine.

- `gloss_bundle(grammar, analysis)` resolves the analysis's morpheme ordinals against
  `Grammar::morphemes` into a `GlossBundle` (each token's `<Gloss>`, `<Properties>` and whether it
  is the root).
- `leipzig(bundle, word)` renders a bundle as a Leipzig-style gloss string (`house-pl`).

Callers: `pangloss parse --gloss` and `pg-wasm`'s per-analysis `leipzig` and `morphemeIds`.
Nothing here changes `result_signature` or any other parity output.

English realization (the IR, the construction tables and the GF sources) was retired in #974.

```
pwsh rust/tools/pg.ps1 -Mode test -Package pg-realize
```
