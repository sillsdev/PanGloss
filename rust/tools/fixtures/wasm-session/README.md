# `.pgpack` fixtures for the browser session

Packs of the synthetic test grammars under `crates/pg-service/tests/data/`, read by `crates/pg-wasm/tests/session_packs.rs` and `tools/wasm-session-smoke.js`. Regenerate them with a `pangloss` built with `foma-tools` (from `rust/`, `pangloss` the built binary):

```
pangloss pack crates/pg-service/tests/data/screen-no-guess.fwdata --out tools/fixtures/wasm-session/screen.pgpack
pangloss pack crates/pg-service/tests/data/screen-no-guess.fwdata --out tools/fixtures/wasm-session/screen-compressed.pgpack --compress
pangloss pack crates/pg-service/tests/data/screen-no-guess.fwdata --out tools/fixtures/wasm-session/plain.pgpack --no-screen
pangloss pack crates/pg-service/tests/data/suggest-diacritic.xml --out tools/fixtures/wasm-session/refused.pgpack
```

- `screen.pgpack`: carries `SCRN`; `suggest` screens from its layers.
- `screen-compressed.pgpack`: the same, with gzip `RUNT` and `SCRN`.
- `plain.pgpack`: no `SCRN`; `suggest` parses and filters.
- `refused.pgpack`: the cascade build was refused (`pangloss pack` says so and writes no `SCRN`).

A pack's identity carries the engine build, so the files keep loading across builds; regenerate them when the container or `RUNT` format version moves.
