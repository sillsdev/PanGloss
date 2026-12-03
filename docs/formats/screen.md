# `pangloss screen`, version 1

`pangloss screen <grammar> <wordforms.tsv> --summary-out <path> [--out <path>] [--morphemes none] [--query <queries.json>]`
answers, for each wordform, whether the grammar's FST (the cascade, edit distance 0, no HermitCrab
confirm) accepts it. It requires a build with `foma-tools`, which every released binary is.
The contract is ADR 0017: a `no` is never a wordform HermitCrab parses, and anything the FST cannot
prove is `undecided`, counted apart from `no`. Without `--query` it reports no morpheme sets and keeps no cache.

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
unchanged (`ScreenReason::code` in `pg-foma-runtime`, for example `construct.unknown-character` for a character outside the cascade alphabet and `budget.screen-states` for the DFA state cap). A grammar whose `GuessRoots` setting is on is reported like a refused build (`build.status` `refused`, `build.reason` `construct.guess-roots`) and answers `undecided` with `construct.guess-roots` for every wordform, counted in `undecidedByReason`, never `no`: HermitCrab then parses roots the lexicon lacks, which the cascade cannot model. `--guess=false` (the flag `batch` has) overrides the project's setting and screens such a grammar: a `no` is then relative to guessing off, which is what the summary's `guessRoots` records (`effective`, and `source` `flag` or `project`); `--guess` or no flag with a guessing project keeps the refusal. Reasons only grow.

## Summary: `pangloss.screen` version 1 (JSON)

Written to `--summary-out`, which is required. Every diagnostic lives here or in the rows; nothing
goes to stderr.

- `pangloss`, `fstBuildId`: the binary's version and build identity.
- `grammar.fingerprint`: `sha256:` of the grammar file's bytes.
- `morphemes`: `none`.
- `guessRoots`: `effective` (bool, the `GuessRoots` setting the answers are relative to) and `source` (`flag` for `--guess[=bool]`, `project` otherwise).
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

## Queries: `--query queries.json`

`--query` asks, for every wordform and every named query, whether some HermitCrab analysis of the
wordform may use a member of the query. The answer is one-sided like the screen's own `no`:

- `no`: HermitCrab has no analysis of the wordform that uses any member of the query.
- `maybe`: nothing beyond "not excluded"; HermitCrab confirms.
- `undecided`: the engine could not prove either; never counted as `no`.

Each query is answered for every wordform on its own marked screens; a word the screen rejects is `no` unless that query's own budget ran out (`undecided`). Absent `--query`, rows and summary are
byte-identical to a run without the flag.

The file is a JSON document `{"schema": "pangloss.screen-queries", "schemaVersion": 1, "queries": [...]}`.
Each query is `{"name": "q1", "roots": [...], "rules": [...], "phonRules": [...], "compound": true}`; the
members are ORed and at least one must be present. Ids are the grammar's authored ids: `roots` are
lexical entry ids (a root counts when used as a head or as a compound member), `rules` are a
morphological rule's own id attribute for any rule kind (a compounding rule named by id answers `undecided` with `construct.compounding-rule-by-id`; use `compound`, which is checked against HermitCrab), and `phonRules` are
phonological rule ids, where "used" means the rule changed the word (a non-identity pair in that
rule's layer). A phonological `no` assumes each rule layer's tape equals HermitCrab's intermediate form at that rule, which no gate proves per layer (#728); in a grammar that has both a deleting phonological rule and partial rules, where HermitCrab keeps deleted material for the partial rule to re-spell, every phonological query is `undecided`. On snapshot and `.fwdata` input `roots` are LexEntry guids and `rules` are the morpheme (MSA) guids. `compound` counts any non-head root and every compounding rule. Names are non-empty and
unique, and ids are non-empty. An unknown field, an unknown id, a query with no member, a duplicate name, a wrong schema and
more than 64 queries are each a `bad_request` raised before anything is written; there is no silent `no`.

Rows gain `queries`, an object from query name to `maybe`, `no` or `undecided`, in file order. A row with
an undecided query also carries `queryReasons`, from query name to the reason code (the screen's own
codes, `budget.query-build` when the marked layer passed the build budget, and
`construct.phonology-rule-not-modelled` for a phonological rule with no layer, `construct.phonology-deletion-with-partial-rules` for any phonological query in a grammar with a deleting rule and partial rules, `budget.query-carriers` when more than 16 layers carry the query). A grammar the screen
refuses answers every query `undecided` with the screen's reason, after the ids are checked.

The summary gains `queries`: `max` (64) and `answered`, one object per query with `counts` and
`tokenCounts` (`maybe`, `no`, `undecided`), `undecidedByReason`, `carrierLayers` (layers holding the
query's arcs; zero means no derivation can use it), `buildSeconds`, `runSeconds` and the marked
screen's `screen` table counters. The queries are answered one after another, so memory is that of one
query, not of the file. One query holds at most 16 carrier screens (more is `undecided`, `budget.query-carriers`), and their memoised tables share one 1 GiB budget (each screen gets 1 GiB divided by its carrier count, at most the 256 MiB of a plain screen); a screen over its share answers `undecided` with `budget.screen-bytes`, never `no`. Each carrier also holds its own reduced copy of the cascade, so a query costs up to 16 cascades plus 1 GiB of tables.
