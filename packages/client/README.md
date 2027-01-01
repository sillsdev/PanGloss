# `@pangloss/client`

Thin, typed, transport-neutral JS/TS runtime client over the generated
[`@pangloss/service-types`](../service-types/index.d.ts) contract. Zero runtime
dependencies.

## Subpath Exports

| Subpath | Runtime deps | Purpose |
| --- | --- | --- |
| `@pangloss/client` | None (pure ESM) | `PanGlossClient`, `createClient`, `PanGlossError`, pure helpers, and re-exported types |
| `@pangloss/client/types` | Types only | Generated service types plus `ServiceOp`, `OpRequest`, `OpParams`, `AnswerMeta`, `OpAnswer`, `OpPartial`, `OpResult`, `PanGlossTransport`, `TransportSendOptions`, `RequestLane`, `TransportErrorCode`, `PanGlossErrorCode` |
| `@pangloss/client/helpers` | None (pure ESM, DOM-free) | `diffSuggestion`, `splitGraphemes`, `utf16RangeForCodePoint`, `flattenSuggest` |
| `@pangloss/client/wasm` | None (Web/Worker/Node) | `createWasmTransport`, `openWasmSession` over `pg-wasm` |
| `@pangloss/client/node` | `node:child_process`, `node:readline`, `node:buffer` | `createServeTransport`, `MAX_REQUEST_LINE_BYTES`, `DEFAULT_SCHEMA_VERSION` |

## Build & Test

```sh
node scripts/build.mjs
node --test test/*.test.mjs
```

`scripts/build.mjs` copies `src/` into `dist/` and copies
`../service-types/index.d.ts` into `dist/service-types.d.ts` so the generated
schema types are never committed twice. `dist/` is gitignored.

## Error Semantics

- `client.call(op, params, opts)` resolves with `OpAnswer<Op>` and rejects with
  `PanGlossError` on `"type": "error"` frames or transport failures.
- `client.callRaw(op, params, opts)` returns the raw `Response` union without
  throwing on `"type": "error"` frames (transport failures still reject with
  `PanGlossError`).
- Protocol cancellations answer `"type": "result"` with
  `stopReason: "cancelled"` (not an `ErrorCode`). Only a client-side
  `AbortSignal` that drops a queued request before dispatch rejects with
  `PanGlossError("cancelled", ...)`.
