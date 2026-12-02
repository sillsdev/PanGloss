# `pangloss screen`, version 1

`pangloss screen <grammar> <wordforms.tsv> --summary-out <path> [--out <path>] [--morphemes none]`
answers, for each wordform, whether the grammar's FST (the cascade, edit distance 0, no HermitCrab
confirm) accepts it. It requires a build with `foma-tools`, which every released binary is.
The contract is ADR 0017: a `no` is never a wordform HermitCrab parses, and anything the FST cannot
prove is `undecided`, counted apart from `no`. Slice 1 reports no morpheme sets and keeps no cache.

## Input

The grammar is anything `batch` reads: HC XML, snapshot JSON, FieldWorks `.fwdata`.
The word list is UTF-8, one `wordform<TAB>count` per line; a line with no count counts once, `count`
is a non-negative integer, a leading byte-order mark and CR before the newline are dropped, and a
blank line is skipped (it still advances `index`). More than two fields, a bad count, an empty
wordform or an empty file is a `bad_request` naming the line, raised before anything is written.
Wordforms are NFD-normalised before the FST sees them; one writing system per run. Repeated
wordforms each get a row; `wordforms.distinct` counts the NFD-distinct ones.

## Rows: `pangloss.screen-row` version 1 (JSONL)

One line per non-blank input line, in input order, to `--out` (stdout when absent):

| Field | Meaning |
| --- | --- |
| `type` | `screen-row` |
| `index` | 0-based input line, blank lines counted |
| `wordform` | the input wordform, exactly as written |
| `outcome` | `yes` (the FST accepts), `no` (it rejects) or `undecided` |
| `reason` | `undecided`: a stable code; `no`: `shape.invalid` when the character table cannot segment the wordform, otherwise absent |

A wordform whose characters the grammar's character table cannot segment is `no`, as the parser
rejects it; the row carries `reason: "shape.invalid"` and the summary counts these in `noByReason` and `noTokensByReason`. A grammar the cascade cannot model, or cannot build within its budgets, gives one
`undecided` row per wordform and never `no`. Reason codes follow ADR 0017: `construct.<name>` for a
construct the cascade has no layer for (for example `construct.phonology-rules`) and `budget.<name>`
for a spent budget (for example `budget.construction`). The screen engine's own reasons pass through
unchanged (`ScreenReason::code` in `pg-foma-runtime`, for example `construct.unknown-character` for a character outside the cascade alphabet and `budget.screen-states` for the DFA state cap). A grammar whose `GuessRoots` setting is on is reported like a refused build (`build.status` `refused`, `build.reason` `construct.guess-roots`) and answers `undecided` with `construct.guess-roots` for every wordform, counted in `undecidedByReason`, never `no`: HermitCrab then parses roots the lexicon lacks, which the cascade cannot model. Reasons only grow.

## Summary: `pangloss.screen` version 1 (JSON)

Written to `--summary-out`, which is required. Every diagnostic lives here or in the rows; nothing
goes to stderr.

- `pangloss`, `fstBuildId`: the binary's version and build identity.
- `grammar.fingerprint`: `sha256:` of the grammar file's bytes.
- `morphemes`: `none`.
- `budgets`: `build.{bytes,steps}` and `screen.{maxDstates,maxTuples,maxBytes}`.
- `build`: `status` `built` or `refused`; a refusal carries `reason` and `detail`.
- `grammarWarnings`: `count`, at most 20 `listed`, `truncated`.
- `loadSeconds`, `buildSeconds`, `runSeconds`.
- `wordforms`: `rows`, `distinct`, `blankLinesSkipped`.
- `counts` and `tokenCounts`: `yes`, `no`, `undecided` by row and weighted by `count` (`total` too).
- `noByReason`, `noTokensByReason`: `shape.invalid` counts.
- `undecidedByReason`, `undecidedTokensByReason`: per reason code.
- `screen`: the lazy tables' `dstates`, `tuples`, `bytes`, `flushes`, `prunedTuples`; null when refused.

## Flags and errors

`--morphemes sets` is refused with the typed error `not_implemented` (exit 1) before any row is
written; it is never ignored. A failure is also a `pangloss.error` document (`code`, `message`, `hint?`, `detail?`) written to `--summary-out` once the output paths are known safe, and printed on stdout under `--json` (a usage error found before the paths are known is on stdout only: no path is yet safe to write); stderr carries the same line. Error codes: `usage`, `grammar_load_failed`, `bad_request`,
`not_implemented`, `output_unwritable`, `internal`; exit codes are the shared table in
[error.md](error.md). The rows are bounded by the input: one per line.

Run one thread, one screen: the DFA tables are memoised for the life of the run, so the cost per
wordform falls as the list grows.
