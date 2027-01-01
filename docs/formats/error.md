# Errors and exit codes

Every `pangloss` command exits by one table, and a command that takes `--json` prints one typed error document when it fails.

## Exit codes

| Code | Meaning |
|---|---|
| 0 | The command ran. An honest non-answer is still 0, with the verdict in its output: an `unknown` why-not verdict, and for `parse` a stop at a work cap, timeout or invalid word shape. Plain-text `parse` prints the same stdout as a word with no analysis and puts the verdict only in its stderr note (`parse incomplete: ...`); a host that needs it from stdout reads `parse --trace --json` (`stopped`, `completed`, `invalidShape`), the `serve` `parse` response, or the `batch` status column. |
| 1 | The command ran and failed, or refused the request (an unreadable or uncompilable grammar, a refused export, an unwritable output). The message is on stderr. |
| 2 | Usage error: an unknown or repeated flag, a missing or bad value, conflicting flags, a wrong argument count. Nothing ran. |
| 3 | A prerequisite is missing: an earlier step's output the command needs is absent, such as a stats cache without per-object facts (`stats`, `facts`) or a `batch` table without `--cost-column` (`cost-compare`). |
| 75 | Out of memory: the allocator refused a request and the process ended at once. Any command can return it, so `commands[].exitCodes` does not list it; `interfaces.error.outOfMemoryExit` in `--describe` names it. It is the one exit with no `--json` document on stdout: see below. |

`pangloss --describe` declares the codes each command can return under `commands[].exitCodes`; a test fails when a command returns a code it does not declare.

## The error document (`pangloss.error`, version 1)

With `--json`, a failure prints exactly one JSON document on stdout, then exits per the table. The same text still goes to stderr. Without `--json`, stdout is empty and stderr is the only output. Every command declares the bare flag except `serve`, which reports a `fatal` line, and `fst-verify`, whose report goes to `--report-out`. On a command whose output is not an answer document (`batch`, `generate`, `import` and the rest) `--json` means only this and the handler never sees it; a failure after rows were already written to stdout puts the document last.

A usage error is found before any output path is known, so no file can safely hold its document: stdout under `--json` is the one place a script or MCP caller gets it. `screen` also writes the document to `--summary-out` once the paths are valid. An unknown command, the removed `describe` subcommand, or `--describe` with extra arguments also emits a `pangloss.error` document (`code: "usage"`, `hint: "run \`pangloss --help\` for usage"`) when `--json` appears before `--`; bare `pangloss` (no command) has no command to put in the document and is stderr only.

```json
{"type":"error","schema":"pangloss.error","schemaVersion":1,"command":"why-not","code":"usage","message":"unknown flag --bogus","hint":"run `pangloss why-not --help` for usage"}
```

| Field | Meaning |
|---|---|
| `type` | Always `error`. |
| `schema`, `schemaVersion` | `pangloss.error`, `1`. |
| `command` | The subcommand that failed. |
| `code` | Branch on this, never on `message`. |
| `message` | What went wrong, for a person. |
| `hint` | Optional: the next step (`run \`pangloss <command> --help\` for usage`, or the command that produces the missing input). |
| `detail` | Optional: structured data behind the code. For `grammar_load_failed` from a compile refusal it is the compile-error report ([compile-errors.md](../compile-errors.md)); for a refused HC XML export it holds `refusals` and `refusalCount`. |

A command whose own result document reports the failure keeps it and prints no error document: `facts` exits 1 after writing a facts file whose `compile_status` is `refused`, and says so in its result.

### Codes

One vocabulary, shared with the `serve` protocol ([serve-protocol.md](serve-protocol.md)): `bad_request` and `internal` are serve's codes. The rest are the command-line forms of the same ideas.

| Code | Exit | Meaning |
|---|---|---|
| `usage` | 2 | The command line is wrong. |
| `missing_prerequisite` | 3 | A required earlier output is absent. |
| `grammar_load_failed` | 1 | The grammar or project could not be read or compiled; `detail` carries the compile report. |
| `bad_request` | 1 | The request was refused and did not run. |
| `internal` | 1 | The command ran and failed in a way with no more specific code. |

`export-hc-xml` and `facts` also keep the typed codes their stderr lines have always led with (`snapshot_unreadable`, `output_exists` and so on); `commands[].errorCodes` in `--describe` lists exactly the codes a command can return. `serve` reports its startup failures as a `{"type":"fatal","code":...}` line with the same codes, and exits 2 or 1 by the table.

### Out of memory (`run.out-of-memory`, exit 75)

When an allocation fails, the process cannot build a document: nothing may allocate, and rows already printed may sit in a stdout buffer that is never flushed. It writes one preformatted `pangloss.error` line to **stderr** with a raw write, then exits 75 without running destructors. The line is the same document as above:

```json
{"type":"error","schema":"pangloss.error","schemaVersion":1,"command":"batch","code":"run.out-of-memory","message":"memory allocation of 8589934592 bytes failed","hint":"lower --threads or --word-mem-cap-mib, or give the process more memory","detail":{"requestedBytes":8589934592}}
```

`command` is the subcommand's name (empty before one is known), `detail.requestedBytes` is the request that failed. Stdout may hold a partial result and is not a document; a caller reading it must check the exit status first. The exit status is the reliable signal (the record is best effort: stderr may be closed). It replaces the Rust allocator's abort text and the SIGABRT or fail-fast status that preceded it, so a host matching `memory allocation of ... bytes failed` should match exit 75 (or the `run.out-of-memory` code) instead. A word stopped at `--word-mem-cap-mib` is not this: that is a `MEMCAP` status in the data and exits 0. 75 is `EX_TEMPFAIL` in `sysexits.h`, clear of the 128+signal statuses and of every other status pangloss and its tools use.
