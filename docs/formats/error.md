# Errors and exit codes

Every `pangloss` command exits by one table, and a command that takes `--json` prints one typed error document when it fails.

## Exit codes

| Code | Meaning |
|---|---|
| 0 | The command ran. An honest non-answer is still 0, with the verdict in its output: an `unknown` why-not verdict, and for `parse` a stop at a work cap, timeout or invalid word shape. Plain-text `parse` prints the same stdout as a word with no analysis and puts the verdict only in its stderr note (`parse incomplete: ...`); a host that needs it from stdout reads `parse --trace --json` (`stopped`, `completed`, `invalidShape`), the `serve` `parse` response, or the `batch` status column. |
| 1 | The command ran and failed, or refused the request (an unreadable or uncompilable grammar, a refused export, an unwritable output). The message is on stderr. |
| 2 | Usage error: an unknown or repeated flag, a missing or bad value, conflicting flags, a wrong argument count. Nothing ran. |
| 3 | A prerequisite is missing: an earlier step's output the command needs is absent, such as a stats cache without per-object facts (`stats`, `facts`) or a `batch` table without `--cost-column` (`cost-compare`). |

`pangloss --describe` declares the codes each command can return under `commands[].exitCodes`; a test fails when a command returns a code it does not declare.

## The error document (`pangloss.error`, version 1)

With `--json`, a failure prints exactly one JSON document on stdout, then exits per the table. The same text still goes to stderr. Without `--json`, stdout is empty and stderr is the only output. Every command declares the bare flag except `serve`, which reports a `fatal` line, and `fst-verify`, whose report goes to `--report-out`. On a command whose output is not an answer document (`batch`, `generate`, `import` and the rest) `--json` means only this and the handler never sees it; a failure after rows were already written to stdout puts the document last.

A usage error is found before any output path is known, so no file can safely hold its document: stdout under `--json` is the one place a script or MCP caller gets it. `screen` also writes the document to `--summary-out` once the paths are valid. A failure before a command name is known (`pangloss bogus`, no command) has no command to put in the document and is stderr only.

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
