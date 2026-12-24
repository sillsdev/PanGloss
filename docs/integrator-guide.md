# PanGloss integrator guide

PanGloss exposes one shared service dispatcher (`pg-service`) across three embedding surfaces: a resident subprocess (`pangloss serve`), a native C ABI (`pg-ffi`), and a WebAssembly package (`pg-wasm`). All three speak the same JSON request/response contract and return identical `ready`, `result`, and `error` payloads for the same grammar and inputs.

Before coding against a surface, inspect its live capabilities:

- Subprocess: run `pangloss --describe` and read `ready.capabilities` at startup.
- C ABI / WASM: read `capabilities` and `schemaVersion` from the `ready` JSON returned at open/init.

## Surface comparison

| Surface | Input formats | Threading & `cancel` | `suggest` partials (`stageBound`) | `screen` / `keyboardCostTable` |
|---|---|---|---|---|
| **Subprocess** (`pangloss serve`) | `.fwdata`, `.json` snapshot, `.xml` | Serialized queue + concurrent stdin-thread `cancel` | Timer thread (`timer`) | Both built in (`screen` + CLDR/`kmx`) |
| **C ABI** (`pg-ffi`) | HermitCrab `.xml` | `Send + Sync` handles; multi-thread `hc_service_call` + `cancel` | Final frame only | No `screen` op and no `keyboardCostTable` |
| **Browser / Node** (`pg-wasm`) | HermitCrab `.xml` (`.pgpack` validation via `PgPack`) | Single-threaded (`pending` cancel before target only) | Synchronous `onPartial` callback (`poll`) | No `screen` op and no `keyboardCostTable`; `suggest` screens only with layers from a `.pgpack` |

---

## 1. Subprocess (`pangloss serve`)

`pangloss serve` keeps one compiled grammar resident in memory and speaks newline-delimited JSON (JSONL) over `stdin` and `stdout` (`pangloss.serve`, `schemaVersion` 4). `stdout` carries protocol lines only (flushed after each line); `stderr` carries logs and human-readable load warnings (mirrored structurally in `ready.diagnostics`).

```sh
pangloss serve --project path/to/project.fwdata \
  --dictionary fr=path/to/fr_pack \
  --spelling-marks qaa=path/to/marks.json \
  --document-stats-max-bytes 8388608 --document-stats-max-docs 8
```

### Startup and `ready`

On successful load, `pangloss serve` writes one `ready` line to `stdout`:

```json
{"type":"ready","schema":"pangloss.serve","schemaVersion":4,"loadMs":8421,"diagnostics":[],"engine":{"version":"0.40.0","build":"..."},"grammarId":"pg1:...","grammarIdParts":{...},"configHash":"...","inputsStamp":"...","capabilities":["parse","generate","inventory","match","effects","segment","check","suggest","stems","lexicon","wordLists","morphemeStats","documentStats","screen","keyboardCostTable"],"limits":{"workSteps":5000000000,"memMib":100},"suggestStaging":{"firstAnswerMs":1000,"timeoutMs":3000}}
```

If startup fails, it prints one `{"type":"fatal","code":...,"message":...}` line (`usage`, `grammar_load_failed`, or `bad_request`) and exits non-zero.

### Requests, `partial` frames, and `cancel`

Send one JSON object per line (max 1,048,576 bytes, non-empty `id` and `op`). Request-level failures return `{"id":...,"type":"error","code":...,"message":...}` and keep the process alive.

- **Staged `suggest` (`partial` frames):** Include `"firstAnswerMs"` (e.g. from `ready.suggestStaging`) alongside `"timeoutMs"`. A timer thread emits `{"id":"...","type":"partial","op":"suggest","stage":1,...}` at `firstAnswerMs` if the search is still running, followed by `{"id":"...","type":"result","op":"suggest","stage":2,...}`. Always replace the partial list with the final `result`—never append.
- **Cancellation:** Send `{"id":"c1","op":"cancel","target":"<in-flight id>"}`. The stdin reader answers it immediately with `state` (`"running"`, `"pending"`, or `"finished"`), and a running target stops with `stopReason: "cancelled"`.
- **Shutdown:** Send `{"id":"end","op":"shutdown"}` (answers `{"id":"end","type":"bye"}` and exits `0`), or close `stdin` to drain queued requests and exit `0`.

Full wire contract and TypeScript definitions: [`formats/serve-protocol.md`](formats/serve-protocol.md), [`formats/pangloss-service.schema.json`](formats/pangloss-service.schema.json), and [`packages/service-types/index.d.ts`](../packages/service-types/index.d.ts).

---

## 2. C ABI (`pg-ffi`)

`pg-ffi` exports a C-callable shared/static library (`pangloss_ffi`) declared in [`rust/crates/pg-ffi/include/pangloss.h`](../rust/crates/pg-ffi/include/pangloss.h). All byte slices are length-delimited UTF-8 and need not be NUL-terminated. No Rust panic crosses the ABI boundary: every entry point catches panics and reports `HC_ERR_PANIC`.

### ABI version and status codes

Call `hc_abi_version()` before trusting a loaded DLL/shared library:

```c
int32_t hc_abi_version(void); /* currently returns 8 */
```

Return codes: `HC_OK` (`0`), `HC_ERR_UTF8` (`1`), `HC_ERR_GRAMMAR_LOAD` (`2`), `HC_ERR_NULL_ARG` (`3`), `HC_ERR_PANIC` (`4`), `HC_ERR_INVALID_ARG` (`5`).

PanGloss-allocated output buffers use `HcResultBuf`:

```c
typedef struct { uint8_t *data; size_t len; size_t cap; } HcResultBuf;
typedef struct { int32_t code; int32_t _pad; HcResultBuf message; } HcError;

void hc_buf_free(HcResultBuf *buf);
```

Always release every non-empty `HcResultBuf` (including `error.message` on failure) with `hc_buf_free` (idempotent on null or zeroed buffers).

### Lifecycle (`hc_grammar_load` → `hc_service_open` → `hc_service_call` → `hc_service_free`)

```c
int32_t hc_grammar_load(const uint8_t *xml_utf8, size_t len, HcGrammarHandle *out, HcError *error);
void    hc_grammar_free(HcGrammarHandle handle);

int32_t hc_service_open(HcGrammarHandle grammar, const uint8_t *sources_json, size_t sources_len,
                        HcServiceHandle *out, HcResultBuf *ready, HcError *error);
int32_t hc_service_call(HcServiceHandle service, const uint8_t *request_json, size_t len,
                        HcResultBuf *out);
void    hc_service_free(HcServiceHandle service);
```

1. **Load the grammar:** Pass HermitCrab XML bytes to `hc_grammar_load`. It uses `EngineConfig::native_abi()` (50,000,000 work cap, 500,000 generation cap).
2. **Open a service:** Pass the grammar handle and optional `sources_json` (`{"spellingMarks":[<pangloss-spelling-marks/v1>, ...]}`, or `NULL`/`0` for none) to `hc_service_open`. Malformed sources or marks for a language the session does not hold fail with `HC_ERR_INVALID_ARG`. Marks belong to the service handle—not `grammarId` or `configHash`—so multiple services can share one grammar with different marks. Read `capabilities` and `schemaVersion` from `ready`, then free `ready` with `hc_buf_free`.
3. **Call the service:** `hc_service_call` accepts the same JSON request objects as `pangloss serve` and writes one final JSON response to `out` (there is no `partial` callback on the C ABI). Request-level errors (`"type":"error"`) return `HC_OK` with the error JSON in `out`; non-zero codes (`HC_ERR_NULL_ARG`, `HC_ERR_UTF8`, `HC_ERR_PANIC`) leave `out` empty.
4. **Free handles:** Call `hc_service_free` and `hc_grammar_free`. Because the service holds a reference-counted session, `hc_grammar_free` may be called before `hc_service_free`. Never free a handle while a call using it is in flight.

### Threading, cancellation, and legacy calls

- **Thread safety:** `HcGrammarHandle` and `HcServiceHandle` are `Send + Sync`. Concurrent `hc_service_call` calls from multiple threads on the same `HcServiceHandle` are supported.
- **Cancellation:** From another thread, call `hc_service_call` with `{"id":"stop","op":"cancel","target":"<in-flight id>"}`. It returns immediately, and the target call finishes with `stopReason: "cancelled"`.
- **Feature limits:** `hc_grammar_load` accepts HermitCrab XML only (no `.fwdata` importer or Hunspell `--dictionary` packs). `screen` and `keyboardCostTable` are not offered (`unknown_op`): a screen build would run inside one call, past its `timeoutMs` and out of reach of `cancel`, so `suggest` and `classify` answer as with no screen.
- **User words:** a host adds a user's words through `hc_service_call` only: the `lexicon` op (added stems; the host keeps the LexiconDocument and sends the whole of it) and the `wordLists` op (accepted and ignored words). See [ADR 0030](adr/0030-user-words-enter-through-the-service-only.md).
- **Structured analyses:** `{"id":"1","op":"parse","word":"w","verdict":true}` answers `verdict`, with each analysis in `verdict.structured`; `{"id":"2","op":"generate","analysis":{"revision":verdict.revision,"analysis":verdict.structured[0]}}` answers its `words`. See [serve-protocol.md](formats/serve-protocol.md).
- **Calls beside the service:** `hc_classification_matrix_json` and the `hc_classification_guide_*_json` functions in `pangloss.h` answer what no service op does yet.

---

## 3. Browser and Node (`pg-wasm`)

`pg-wasm` provides `wasm-bindgen` bindings over the same `pg_service` dispatcher in [`rust/crates/pg-wasm/src/lib.rs`](../rust/crates/pg-wasm/src/lib.rs). Build both `--target web` and `--target nodejs` packages with [`rust/tools/wasm-package.sh`](../rust/tools/wasm-package.sh), and use [`rust/tools/pg.ps1`](../rust/tools/pg.ps1) for workspace builds and checks.

Module initialization (`init()`) runs `start()`, which installs `console_error_panic_hook`.

### `PanGlossGrammar`

```ts
// Construction
const g = new PanGlossGrammar(xml);                  // EngineConfig::browser(): 10M work cap, 100k gen cap
// Or: PanGlossGrammar.withoutWorkLimits(xml)        // Unbounded (run off the UI thread)
// Or: PanGlossGrammar.withWordMemCapMib(xml, mib)   // 0 = unbounded

// Optional builder configuration (consumes the JS wrapper and returns the updated handle)
const configured = g
  .withSources(JSON.stringify({ spellingMarks: [/* pangloss-spelling-marks/v1 */] })) // "" for none
  .withDocumentStatsLimits(4 * 1024 * 1024, 8); // 0 disables live counting

const readyJson = configured.ready();           // Same JSON record as serve / hc_service_open
const gid = configured.grammarId;               // Getter: "pg1:..."
const cfg = configured.configHash;              // Getter
```

Dispatch requests with `call(requestJson, onPartial?)`:

```ts
const finalJson = configured.call(
  JSON.stringify({ id: "1", op: "suggest", word: "kitabo", firstAnswerMs: 1000, timeoutMs: 3000 }),
  (partialJson: string) => {
    const partial = JSON.parse(partialJson); // {"type":"partial","op":"suggest","stage":1,...}
    // Render provisional suggestions; replace completely when finalJson arrives.
  },
);
```

- **Poll-bound partials (`stageBound: "poll"`):** Because WebAssembly has no timer thread, `onPartial` runs synchronously before `call` returns when the search polls between two candidates. A synchronous `screen` build or one slow word verdict can delay `onPartial`. Without `onPartial`, only the final frame is returned. Exceptions thrown by `onPartial` are caught and ignored.
- **No mid-flight `cancel` in one thread:** Calling `cancel` while `call` blocks the thread is not possible without a worker host; only a `cancel` sent *before* its target (`pending`) takes effect on a single thread.
- **No throws from `call`:** Request refusals return a `"type":"error"` JSON string. (`withSources` throws a structured `{code, message, details}` JS error if sources are invalid or bind to an unheld language.)
- **User words:** send the `lexicon` and `wordLists` ops through `call`, with an inline `document`. `inventory` lists the classes a stem can be stored in (`stemClasses`). `classificationMatrix(req)` is the one method beside `call`.
- **Cleanup:** Call `configured.free()` when done to release WASM linear memory.

### `PgPack` and `ClassificationGuide`

- **`PgPack`:** `const pack = new PgPack(bytes)` validates a `.pgpack` container and enforces ADR 0004 `required ⊆ provided` runtime-feature compatibility without any FST/lexc compilation (throws `{code, message, details}` with `pack_container_invalid` or `pack_incompatible_runtime_features`). Exposes `grammarId()`, `signatureState()`, `fstHealthAdmission()`, `fstHealthReport()`, `requiredRuntimeFeatures()`, and `free()`.
- **`ClassificationGuide`:** `const guide = new ClassificationGuide(matrix)` exposes `answer(formId, judgment)`, `undo()`, `remainingSignatures()`, `nextForm()`, `allUsefulForms()`, `finalSelection()`, `matrix()`, and `free()`.

### WASM surface boundaries

- **No FieldWorks importer, FST compiler, or host filesystem:** `PanGlossGrammar` loads HermitCrab XML; ops that accept a `path` (`lexicon`, `wordLists`, `morphemeStats`) fail on WASM—pass inline `document` strings/objects instead.
- **`screen` and `keyboardCostTable`:** both ops are absent (`unknown_op`). `suggest` screens only when the `.pgpack` carried screen layers.

---

## 4. Common integration patterns

### A host's first LexiconDocument

The `lexicon` op takes the whole document ([Op `lexicon`](formats/serve-protocol.md#op-lexicon-replace-the-sessions-added-stems)). A host with none yet writes one:

1. Send `inventory`. `grammarName` is the document's `grammarName`, and each row of `stemClasses` is a class a stem can be stored in.
2. Put each class an entry uses in `signatures`: its row without `info` and `properNoun` (the document refuses them), with `entryCount` kept. An entry's `signatures` are the rows' `id`s.
3. Make each entry's `id`: `pgl_` followed by 16 random bytes as base64url without padding (22 characters).
4. Write `dateCreated` and `dateModified` as UTC `yyyy-MM-dd HH:mm:ss.fff` (23 characters, for example `2026-12-23 09:15:00.000`).

```json
{"schemaVersion":2,"grammarName":"<inventory grammarName>","sourceGrammarFingerprint":"","glossLanguage":"en",
 "signatures":["<a stemClasses row without info and properNoun>"],
 "entries":[{"id":"pgl_BwcHBwcHBwcHBwcHBwcHBw","stem":"pani","gloss":"water","signatures":["<that row's id>"],
   "dateCreated":"2026-12-23 09:15:00.000","dateModified":"2026-12-23 09:15:00.000","authority":"supplied","state":"active"}]}
```

The answer's `grammarFingerprint` is the value to store as `sourceGrammarFingerprint`, and its `revision` is what the next request can send as `expectedRevision`. A `gloss` that is not empty needs a `glossLanguage`; a `stem` of nothing but spaces refuses the document.


### `inputsStamp` and caching

- **Static identity:** `ready.grammarId` + `ready.configHash` identify the compiled grammar and static engine options. Never cache on project file bytes or mtime.
- **Spell-check cache key (`inputsStamp`):** `ready.inputsStamp` (64 hex chars, echoed on `check`, `lexicon`, and `wordLists` replies) hashes every session input `check` depends on: `grammarId`, `configHash`, exemplar characters, loaded Hunspell packs, `spellingMarks`, `wordLists`, and active supplied-lexicon state. Key `check` caches on `(inputsStamp, ...)` and discard stale in-flight replies whose `inputsStamp` no longer matches the latest one.
- **Never cache non-answers:** Do not cache any result with `status` in `CAP`, `MEMCAP`, `TIMEOUT`, `SKIPPED`, `CANCELLED`, or `complete: false`.

### `documentStats` stepping

Live document word-shape counts are scoped to a session (`documentId`, up to 256 UTF-8 bytes):

1. Open or update with `{"id":"...","op":"documentStats","documentId":"doc1","edits":[{"removed":"","added":"..."}]}` (or `"replace": "<full text>"` to initialize/resync).
2. Each call parses at most `maxChecks` new or pending distinct words (default `4096`) under the request's `maxWork` / `wordTimeoutMs`. If `coverage.state` is `"partial"` (`pendingTypes > 0`), continue stepping with `"edits": []` until `coverage.state === "complete"`.
3. Pass `"include": "stats"` to fetch the `pangloss.morpheme-stats` v2 summary, and `"close": true` when the document closes to free tracked bytes. If edits drift out of sync (`bad_request`, `reason: "document_drift"`), resend full text with `"replace"`.
4. Tune memory/doc caps with `--document-stats-max-bytes` / `--document-stats-max-docs` (`serve`) or `withDocumentStatsLimits(maxBytes, maxDocs)` (`pg-wasm`). Passing `0` disables live counting explicitly (`documents_full`).

### `maxCandidates` vs `timeoutMs` (`suggest`)

- `timeoutMs` (`1`–`10000`, default `1000`) sets a wall-clock deadline for the entire `suggest` request. Pair it with `firstAnswerMs` (from `ready.suggestStaging`) for responsive UIs.
- `maxCandidates` (`1`–`1000000000`) is the deterministic count-based counterpart: it bounds candidates tried (and edit-2 candidates generated in `costTable` mode), stopping with `stopReason: "work_limit"`. Use `maxCandidates` with a generous `timeoutMs` for reproducible results across machines.
- `maxWork`, `wordTimeoutMs`, and `maxMemMib` still bound each *individual candidate's* verification parse, not the whole `suggest` request.

### `costTable` and `weights`

- **Keyboard cost tables (`costTable`):** Pass a [`pangloss.costTable/1`](formats/cost-table.md) object in `suggest` (and optional `maxCost`, `0`–`200`) to score typing slips within each edit tier (`sub`, `ins`, `del`, `trans`). Generate tables from CLDR layouts or Keyman `.kmx` files using the `keyboardCostTable` op or `pangloss keyboard-cost-table`.
- **Ranking weights (`suggestWeights` / `suggestWeightsPath`):** Override tier offsets (`tier.edit1_offset`, `tier.edit2_offset`), variant costs, `keyboard.scale`, and corpus frequency blending (`frequency.units_per_nat`, `frequency.document_weight`) with a [`pangloss-suggest-weights/v1`](formats/suggest-weights.md) TOML document. Each `suggest` result group reports `weights: {language, sha}` for the file applied.
