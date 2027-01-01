# `pangloss screen`, rows version 2, summary version 2

`pangloss screen <grammar> <wordforms.tsv> --summary-out <path> [--out <path>] [--morphemes none] [--deadline-ms N] [--query <queries.json>] [--template-stage on|off] [--guess[=true|false]] [--refuse-listed-stem-guesses] [--cache-dir <dir>] [--resource-profile low-memory|balanced|throughput]`
answers, for each wordform, whether the grammar's FST (the cascade, edit distance 0, no HermitCrab
confirm) accepts it. Every native build has it.
The contract is ADR 0017: a `no` is never a wordform HermitCrab parses, and anything the FST cannot
prove is `undecided`, counted apart from `no`. Without `--query` it reports no morpheme sets, and without `--cache-dir` it keeps no disk cache.

## Input

The grammar is anything `batch` reads: HC XML, snapshot JSON, FieldWorks `.fwdata`.
The word list is UTF-8, one `wordform<TAB>count` per line; a line with no count counts once, `count`
is a non-negative integer, a leading byte-order mark and CR before the newline are dropped, and a
blank line is skipped (it still advances `index`). More than two fields, a bad count, an empty
wordform or an empty file is a `bad_request` naming the line, raised before anything is written.
Wordforms are NFD-normalised before the FST sees them; one writing system per run. Repeated
wordforms each get a row; `wordforms.distinct` counts the NFD-distinct ones.

## Rows: `pangloss.screen-row` version 2 (JSONL)

One line per non-blank input line, in input order, to `--out` (stdout when absent):

| Field | Meaning |
| --- | --- |
| `type` | `screen-row` |
| `index` | 0-based input line, blank lines counted |
| `wordform` | the input wordform, exactly as written |
| `outcome` | `yes` (the FST accepts), `no` (it rejects) or `undecided`; the serve op with a `casePolicy` also answers `ignored` for a non-word. In a `--query` run a word every query answers `no` reads `undecided`, `reason` `screen.not-asked`: not a statement about the grammar (below) |
| `reason` | `undecided`: a stable code (`lexicon.supplied-roots` when the serve op's supplied-root overlay falls back, so nothing is `no`); `no`: `shape.invalid` when the character table cannot segment the wordform, otherwise absent |
| `unsegmentableAt` | `{charIndex, offset}` in `wordform` as written when `reason` is `shape.invalid`, otherwise absent |
| `form`, `ruleId` | serve op with a `casePolicy` only: see [serve-protocol.md](serve-protocol.md), "Op `screen`" |

A wordform whose characters the grammar's character table cannot segment is `no`, as the parser
rejects it; the row carries `reason: "shape.invalid"` and `unsegmentableAt` (`charIndex` counts scalar values from 0, `offset` is UTF-8 bytes), and the summary counts these in `noByReason` and `noTokensByReason`. A grammar the cascade cannot model, or cannot build within its budgets, gives one
`undecided` row per wordform and never `no`. Reason codes follow ADR 0017: `construct.<name>` for a
construct the cascade has no layer for (for example `construct.phonology-rules`) and `budget.<name>`
for a spent budget (for example `budget.construction`). The screen engine's own reasons pass through
unchanged (`ScreenReason::code` in `pg-cascade`, for example `construct.unknown-character` for a character outside the cascade alphabet and `budget.screen-states` for the cap on the states of one pre-image automaton). HermitCrab guesses roots only through lexical-pattern allomorphs. The cascade leaves such an allomorph out of its root lexicon, as HermitCrab's root trie does, so a grammar that has one builds a screen. With `GuessRoots` off, the screen answers as usual and a word that only a pattern root accepts is `no`. With `GuessRoots` on (or `--guess`), the screen also admits every string as a head root: it stays sound but decides less, and the screen refuses `--query` cascade queries and the template stage (`construct.pattern-root-allomorph`) and leaves a supplied stem set undecided (`lexicon.supplied-roots`). `--refuse-listed-stem-guesses` requires guessing to be enabled (exit 2 otherwise); because refusing listed-stem guesses strictly shrinks the accepted language, the plain screen stays ADR 0017 sound with no FST changes, and `--query` remains conservatively `undecided` (`construct.pattern-root-allomorph`) whenever the guess overlay is active.

### Rows of a `--query` run: `screen.not-asked`

With `--query` (the command, or the serve op without a `casePolicy`) the queries are answered first, and the plain screen is asked only about a word that some query did not answer `no`, or that needs no screen (`shape.invalid`, a refused screen). A word every query answers `no` has `outcome` `undecided`, `reason` `screen.not-asked` and `affected` `no`: it says nothing about whether the grammar accepts the word, and `affected` and `uses` are what they are when every word is screened. `counts`, `tokenCounts` and `undecidedByReason` count these words as `undecided`, and `screen.preimages` and `screen.steps` cover the screened words alone. To learn whether the grammar accepts each word, run without `--query`.

With four or more queries, the plain screen goes first over every word and the queries run on the words it did not answer `no`: a plain `no` already settles every screened answer `no`, so no chain runs for it. Every query's `counts`, `tokenCounts` and cells are the same as in the other order; a word the plain screen answers `no` now has `outcome` `no` with `affected` `no` rather than, when every query answered `no` for it, `screen.not-asked`, and `screen.preimages`, `screen.steps` and the queries' own `screen` counters cover the words the order gave them.

`screen.not-asked` is given only when every query has a proven `no`. A query that is `undecided` for the word, a refused query, and a supplied stem that leaves a `no` unproven (`lexicon.supplied-roots`) all make the plain screen be asked.

A plain `no` makes a screened query's answer `no` for the word, so a capped marked chain on such a word is not reported. A refused query keeps its answer, and a query that is `undecided` for every word keeps it unless the template stage is built.

## Summary: `pangloss.screen` version 2 (JSON)

Written to `--summary-out`, which is required. Every diagnostic lives here or in the rows; nothing
goes to stderr.

- `pangloss`, `fstBuildId`: the binary's version and build identity.
- `grammar.fingerprint`: `sha256:` of the grammar file's bytes.
- `morphemes`: `none`.
- `budgets`: `build.{bytes,steps}` and `screen.{maxStates,maxBytes,maxSteps}`, each per wordform: the most states of one pre-image, the bytes of the layer tables plus the automata kept to find a repeated layer block and, in a `--query` run, the word's plain chain kept for the queries, and the arc visits.
- `build`: `status` `built`, `refused` or `stopped`, a build the cancel or deadline ended (`--deadline-ms` or a signal on the command, the request's `cancel` or `wordTimeoutMs` on serve): `reason` is `cancelled` or `deadline`, no row is returned; on `serve` the build runs on in the background under the session's limits, so a later request finds it done; a refusal carries `reason` and `detail`; for `budget.construction` the detail is free text (branch on `reason`) naming the phonology rule whose net tripped the budget, what tripped it (the units spent, one operation charged over the per-operation cap, or a net over the arc cap) and the alphabet it was built over (closure rows and how many are attested), followed by `after N units` giving the foma units spent before it stopped. The cascade build meters each operation before it runs, so a grammar whose alphabet has blown up is refused in about a second. `refused` covers both a cascade that was not built and a built cascade whose layer tables the screen refused to read (the table bytes pass `budgets.screen.maxBytes`, `reason` `budget.screen-bytes`); in both every word is `undecided` with that `reason`. With `--template-stage on` a built screen also carries `templateStage` (absent by default, so the summary is the same bytes as without the option): `built` (the screen reads a cascade whose pass zones for strata whose templates add only suffixes are narrower than the plain zones, so it answers `no` for more words and never answers `no` where the plain screen answers `yes` for a word HermitCrab analyses), `none` (no stratum qualifies, so the plain screen answers alone), `none (vacuous)` (a stratum with a template of three or more slots qualifies but its template zone allows every rule sequence the plain zone does, so no second screen is built), `none (short templates)` (no template has three or more slots, a cost rule; on WSL (diagnostic) one sme-like grammar paid 1.25 s of start-up for no fewer false `yes`, while tam's 1000-word run fell by about 19% and breaks even near 380 words; skipping gives up only the stage's rejections of a repeated slot, a swapped slot pair, two passes with no ordinary rule between and a template opening on a stem that fails its requirement, and never changes a `no`), or a refusal code when the second screen could not be built or read (the plain screen then answers alone, and the answers stay sound). The stage only turns `yes` into `no` on words HermitCrab cannot analyse ([the design](../design/screen-template-stage.md)).
- `grammarWarnings`: `count`, at most 20 `listed`, `truncated`.
- `loadSeconds`, `buildSeconds`, `runSeconds`.
- `wordforms`: `rows`, `distinct`, `blankLinesSkipped`, and `done`, the rows answered (equal to `rows` unless the run stopped).
- `stopReason`: present only when the run stopped (`deadline` or `cancelled`); see "Stopping".
- `counts` and `tokenCounts`: `yes`, `no`, `undecided` by row and weighted by `count` (`total` too).
- `noByReason`, `noTokensByReason`: `shape.invalid` counts.
- `undecidedByReason`, `undecidedTokensByReason`: per reason code.
- `screen`: `tableBytes` (the layer tables, read once), `preimages` (each fused last-layer search counts as one), `cycleSkips` (layer blocks cut short by a repeated automaton), `peakStates` (the largest reduced automaton; the fused last-layer search builds none, so it is 0 for two layers), `steps` (the arc visits, including those of the early-`yes` tests); null when refused. When every layer above a pass contains the identity and the top layer can write a string of that pass, the word is `yes` at once and the passes nearer the top are never built, so `preimages`, `peakStates` and `steps` are smaller on such grammars (Amharic). A `yes` or `no` the screen reached before is unchanged; a word it left `undecided` with `budget.screen-steps` may now be `yes`, because the early tests' steps (at most 300 000 per tested pass) are counted in `steps` but not against `budgets.screen.maxSteps`, so a word's `steps` can exceed `maxSteps`.

## Stopping

`--deadline-ms N` is a total wall-clock budget for the build plus the run, counted from the start of the command (grammar load included). SIGTERM and SIGINT (Ctrl-C and Ctrl-Break on Windows; every unix target) stop the command the same way with `stopReason` `cancelled`; one interrupt serves both, the same one the `screen` serve op uses. It is checked between the build's construction operations and before each word on every `--threads` worker.

A present top-level `stopReason` means the run is incomplete. The rows written are final, and every input word without a row is `undecided`, never `no`. `wordforms.done` is in every summary: it equals `wordforms.rows` for a complete run, so `done < rows` is the uniform partial test, and a build stop has `done` 0. The stop reason has one name, `stopReason`, as in the `screen` serve answer; a stopped `build` carries `status` `stopped` and a `reason` equal to it, as on serve.

- Stopped during the build: `build.status` `stopped`, `build.reason` and `stopReason` say why, `wordforms.done` is 0 and no row is written.
- Stopped during the word loop: the rows already written are final and are a prefix of the input in order; `stopReason` is set and `wordforms.done` and `counts` cover only those rows. The words after them were not screened and have no row: a stop is never a `no`.
- On every stop the rows file (`--out`) and the summary are both written, the rows file empty when no row was, and the command exits 0 promptly: the verdict is in the summary, as for any honest non-answer ([error.md](error.md)). Grammar load is not interruptible: a stop request that arrives during it is acted on as soon as the build starts, and a second SIGTERM or SIGINT takes the default action and ends the process at once. A stop in the build still reports `queries` (each query refused with `stopped.<reason>` and no member report), and `budgets` are the limits the build ran under. With `--query` the queries run first and the plain screen after them (the other way round with four or more queries), and `--query` matching observes the same interrupt (between construction operations, before each layer is reduced and every 256 words answered): a query it had not finished is refused with `code` `stopped.deadline` or `stopped.cancelled`, undecided for every row and never `no`, the queries after it likewise, `wholeCorpus` is true, and no row is emitted. A stop that lands after the queries, in the plain screen, keeps the queries' answers and the rows before the first word still waiting.

Example summaries (other fields omitted): a stop in the build, in the query build and in the word loop.

```text
{"build":{"status":"stopped","reason":"deadline"},"stopReason":"deadline","wordforms":{"rows":2000,"distinct":0,"blankLinesSkipped":0,"done":0}}
{"build":{"status":"built"},"stopReason":"cancelled","wholeCorpus":true,"queries":{"q":{"status":"refused","code":"stopped.cancelled","counts":{"maybe":0,"no":0,"undecided":2000}}},"wordforms":{"rows":2000,"distinct":0,"blankLinesSkipped":0,"done":0}}
{"build":{"status":"built"},"stopReason":"cancelled","wordforms":{"rows":2000,"distinct":640,"blankLinesSkipped":0,"done":640}}
```

## Flags and errors

`--morphemes sets` is refused with the typed error `not_implemented` (exit 1) before any row is
written; it is never ignored. A failure is also a `pangloss.error` document (`code`, `message`, `hint?`, `detail?`) written to `--summary-out` once the output paths are known safe, and printed on stdout under `--json` (a usage error found before the paths are known is on stdout only: no path is yet safe to write); stderr carries the same line. Error codes: `usage`, `grammar_load_failed`, `bad_request`,
`not_implemented`, `output_unwritable`, `internal`; exit codes are the shared table in
[error.md](error.md). The rows are bounded by the input: one per line.

`--template-stage on|off` (default `off`) chooses the template stage. Off builds the plain screen alone and every output byte is as it was before the option; on builds the stage for grammars with suffix-only templates of three or more slots, which turns some `yes` into `no` and never a word HermitCrab analyses, at a cost in build time and per word (on the tam fixture about 3.8 times the plain screen's per-word cost and 49% more build, so it pays only on lists long enough that the HermitCrab parses it avoids outweigh that; see the PR's measurements). Any other value is a usage error. The option is on the command only. The `screen` op chooses by the length of the request: with 800 words or more, and a grammar the stage helps, it starts a second screen with the stage in the background on the first such request and keeps it for the session. The plain screen answers until the second one is ready, so no request waits for it, and for good if its build fails; that build is not tried again. `build.templateStage` says which one answered: `built`, `building`, `failed (...)` with the reason, `none (fewer than 800 words)` for a shorter request, or why the grammar has no stage. wasm, and a session opened from a pack's screen layers, use the layers they have. `batch --screen-first` makes the same choice ([batch-tsv.md](batch-tsv.md#screen-first)).

`--cache-dir <dir>` enables explicit opt-in disk caching of compiled `CascadeLayers` (encoded in the versioned `PGCL` binary format, magic `b"PGCL"`, `CASCADE_CODEC_VERSION`, validated against `DecodeLimits` before allocation) in `<dir>` (created if missing, `.pgcl` entries). When omitted, no ambient disk cache is read or written. Cache entries are keyed by the SHA-256 of the loaded grammar input bytes (plus sibling `WritingSystemStore/*.ldml` files for `.fwdata`), the build limits, the template-stage setting, the binary's `ENGINE_BUILD` (with the hash of the running program when it ends in `+unknown`; if that hash cannot be read the cache is off and one stderr line says so), and `CASCADE_CODEC_VERSION`, so both plain and `--query` runs (and `--template-stage on` runs) reuse compatible entries and produce byte-identical output rows. Each entry ends in a SHA-256 of its encoded layers. An entry that fails that check, or does not decode (damaged, truncated, incompatible, or written before the checksum), is treated as missing: it is rebuilt, atomically overwritten, and reported by one stderr line, `warning: --cache-dir: a damaged or outdated cache entry was rebuilt`. Entries in `<dir>` are bounded by least-recently-used eviction (256 MiB default) without touching unrelated files.

Beside the plain `.pgcl` entry, a completed plain screen run over at least `1,000` screened words (`ZERO_REJECT_MIN_WORDS`, counting only `yes` and non-`shape.invalid` `no` verdicts; `undecided` and `shape.invalid` are excluded) writes `<key>.pgss` under the exact same cache key. The JSON record stores only `version` (`1`), `words_screened`, and `words_rejected` (no wordforms are stored; unknown fields are rejected). If a later plain run observes at least one rejection while a zero-reject skip record is present, it updates the record even below `1,000` words so stale skip records clear promptly. When `batch --screen-first skip --cache-dir <dir>` finds a matching record with `words_screened >= 1000` and `words_rejected == 0`, and the template stage would not build (the run has fewer than `STAGE_PAYS_WORDS` (800) words to parse or the grammar's template stage does not apply), it skips building and loading the plain screen altogether, sends every word directly to the parser, and reports `status=skippedZeroReject` on the `SCREENFIRST` line (`SCREENFIRST<TAB>mode=skip<TAB>words=N<TAB>screened=0<TAB>status=skippedZeroReject<TAB>template_stage=none`). A plain-only `.pgss` written under `StageStatus::Off` or `StageStatus::FewWords` never suppresses a run where the template stage would build. Corrupt, oversized, unreadable, wrong-version, or unexpected-field `.pgss` files are ignored as absent until overwritten. Explicit screen requests (`pangloss screen`, `pangloss screen --query`, the `serve` `screen` op, and `batch --screen-first check`) ignore the skip record and always build and run the screen. Runs that use the template stage (`templateStage: "built"`), `--query`, `--guess=true`, a guess overlay, or stop early do not write `.pgss`.

`--threads N` (default: the logical CPUs, at most 8) screens the wordforms on N threads, each on its own screen: the layer tables are shared read-only, and each thread keeps only its own per-word state, so the rows and the summary's counts are the same as with `--threads 1`, in input order. Wordforms are taken in blocks of 32 and written in input order once screened. With `--query`, the queries build and match on N threads first, then the plain screen runs on the same N threads over the words some query did not answer `no`: shared plain layer reductions and tables are built once, query matching runs in blocks of 256 wordforms on each thread's own fork of the query set, and cells are recorded in query order, so the per-query counts and cells are the same as with `--threads 1`; the deadline and a cancel are asked before each block. The `screen` serve op is single-threaded. Peak resident memory grows by about the per-thread working state, which measured 0 to 6 MB per thread on tam, swh and sme (a 2,000-word list: tam 80 MB at 1 thread and 124 MB at 8; swh and sme unchanged at 93 and 149 MB); `--threads 1` gives the smallest footprint.

Each wordform is screened on its own, backward from the surface word:
the pre-image of every layer, bottom to top, each reduced by a bisimulation quotient, so the cost
of a wordform does not depend on the words before it. Within one wordform the copies of an unordered
stratum (identical adjacent layers) stop at the first automaton that repeats; what was kept is dropped
when the wordform ends. A state, byte or step cap makes the wordform `undecided` (`budget.screen-states`,
`budget.screen-bytes`, `budget.screen-steps`), never `no`.

`--resource-profile low-memory|balanced|throughput` (default `balanced`, the same values and wording as `serve`) sets the table byte budget of each `--query` batch to 128, 256 or 1024 MiB. It changes batching and peak memory only: every row and every verdict is the same under every profile, and no flag equals `balanced`. A run under a tight memory cap picks `low-memory`. Any other value is a usage error.

## Runtime/compiler seam

The screen engine splits execution from compilation ([ADR 0026](../adr/0026-cascade-runtime-compiler-seam.md)); the former `pg-foma-runtime` crate is retired:

- `pg-cascade` is the `wasm32`-clean runtime (`#![forbid(unsafe_code)]`): `CascadeLayers`, the `PGCL` v1 codec (`CASCADE_CODEC_VERSION`), `Screen`, `ball_build`, `PinScreen`, and `QueryEngine` (`pg_cascade::query_engine`, coordinating `QueryBase` reuse, Phase 1 `M_agg` pre-filtering, `SET_TABLE_BYTES` batching, and `clear_unfinished_states` on early stop).
- `pg-foma` is the compiler and confirmation host: `cascade_intersect`, query resolution, `head_class::HeadClasses`, `query::env_gate::EnvGate`, `env_witness::WitnessIndex`, fallible `pg-foma::meter::Meter`, `cascade_analyzer`, and `pin_confirm`.
- `pg-service` screens precompiled layers on every target, `wasm32` included (`pg-cascade`: `ScreenSession::from_layers`, `ScreenSession::from_layers_within`, `ScreenBuilds::from_layers`, `Session::with_screen_layers`, and `Session::with_slot_screen_layers`; refuses `supplied_roots` layers with `construct.supplied-roots`) Native targets also link `pg-foma`, which adds compilation, `--query` and the `--cache-dir` cache.

## Queries: `--query queries.json`

`--query` asks, for every wordform and every named query, whether some HermitCrab analysis of the
wordform may use an object of the query. The answer is one-sided like the screen's own `no`:

- `no`: HermitCrab has no analysis of the wordform that uses any object of the query.
- `maybe`: nothing beyond "not excluded"; HermitCrab confirms.
- `undecided`: the engine could not prove either; never counted as `no`.

Each followed query is answered for every wordform by one marked chain: the screen carries the plain pre-image and a marked one up the layers together, so a query costs about one screen however many layers carry it. A word the screen rejects is `no` unless that query's own budget ran out (`undecided`); a cap on either automaton is `undecided`, never `no`. Absent `--query`, rows and summary are
byte-identical to a run without the flag.

The file is `{"schema": "pangloss.screen-queries", "schemaVersion": 1, "queries": [...]}`. Each query is
`{"name": "<unique, non-empty>", "objects": [{"kind": "root", "id": "<guid>", "mayBeAbsent": false}, ...]}`;
the objects are ORed and never empty. There is no cap on the number of queries; the answers one run keeps
are bounded (1 GiB, twelve bytes per row and query: about 89 followed queries per million wordforms), and a query past that is refused with
`budget.query-answers`, never answered `no`; at that scale every query beyond the first 89 or so is undecided for every row (whole corpus) until the answers are stored more compactly (#739). The queries are answered one after another, so screen memory is that of one query.

```json
{"schema": "pangloss.screen-queries", "schemaVersion": 1, "queries": [
  {"name": "uses-root", "objects": [{"kind": "root", "id": "0f1e2d3c-4b5a-6978-8796-a5b4c3d2e1f0"}]},
  {"name": "added-affix", "objects": [{"kind": "affix", "id": "11111111-2222-3333-4444-555555555555", "mayBeAbsent": true}]},
  {"name": "compounds", "objects": [{"kind": "compound-default"}, {"kind": "template", "id": "t1"}]}
]}
```

The file is checked by [pangloss-screen-queries.schema.json](../pangloss-screen-queries.schema.json) (draft 2020-12). The schema leaves `kind` open and cannot say that query names are unique; the command refuses a repeated name as `bad_request`.

### Kinds and ids

| `kind` | `id` | Marks (every match, never a subset) |
| --- | --- | --- |
| `root` | LexEntry GUID | each stem entry with that GUID, every variant copy built from its stem MSAs, and every affix-process rule the entry owns (any MSA class) or that is built from its stem MSAs (a clitic entry or clitic variant is also loaded as a rule; an entry with a stem and an affix MSA marks both; a pure affix entry's `root` follows its rule) |
| `affix` | affix MSA GUID, or LexEntryInflType GUID | every morpheme built from that MSA or an MSA merged with it (variant copies included); an inflection-type GUID marks the null affix and the variant copies of that type |
| `compound-rule` | MoEndoCompound or MoExoCompound GUID | the rule, or both exocentric halves |
| `compound-default` | none; an `id` is `mark.unexpected-id` | both synthesised default compounding rules |
| `phon-rule` | phonological rule id | the rule's layer, in every stratum it is placed: a word is `maybe` when some accepting path has a site where the rule can fire, whether that path fired it or not (see "Phonological rules") |
| `natural-class` | PhNaturalClass GUID | every entry and morphological rule with a class reference in an allomorph environment, an affix or compounding input pattern or an output context (nested contexts included) |
| `environment` | PhEnvironment GUID | the owners (entries, affix and clitic rules) of every built pass from that GUID, whichever side of the environment became an `EnvironmentDef` and whichever went into the input pattern (a suffix's left side, a prefix's right side, an infix position, a circumfix's inner sides) |
| `feature` | MPR feature GUID (exception feature, inflection class, entry inflection type), or syntactic feature or value GUID | MPR: every entry, affix allomorph and compounding rule or subrule whose required, excluded, output or entry set holds the bit. Syntactic: every entry, rule, allomorph and compounding rule whose feature structure names the feature (nested included), the entries and rules that use a stem name whose regions name it, and rules that list it as obligatory |
| `template` | MoInflAffixTemplate GUID | `Direct(t) ∪ EnteringRules(t)`: every root/non-head entry up through the template's stratum whose syntactic features unify with `t.required_syn_fs`, plus every morphological rule in strata up through `t`'s stratum that can transition a reachable syntactic state outside `t.required_syn_fs` into `t.required_syn_fs` (with a sound `out`-based fallback if the closure hits 4096 states) |
| `slot` | MoInflAffixSlot GUID | the union of `Direct(t) ∪ EnteringRules(t)` over every active template `t` that hosts the slot |
| `category`, `part-of-speech` | PartOfSpeech GUID (or HC XML `PartOfSpeech/@id`) | `Direct(p) ∪ EnteringRules(p)` over `p` and all its descendant subcategories, plus rules and phonological subrules whose required POS is a non-empty subset of `p` and its descendants |

Ids resolve through the source GUIDs the compiler keeps (`LexEntryDef.source_guid`,
`MorphemeInfo.source_msa_guid` and `source_infl_type_guid`, `CompoundingRuleDef.source_guid`), never through
engine keys. A grammar with no source GUIDs (HC XML) is addressed by its authored ids: the entry `id`, the
morphological rule `id`, the compounding rule `id`. A phonological rule is addressed by its id in every grammar.
Allomorph ids are never sent: mark the owning entry or affix.

#### Following references (#738)

A reference kind marks every *referrer*: any derivation whose acceptance depends on the object contains one,
so a change that gains or loses a parse is `maybe` on the Baseline or the after run. Over-marking costs
precision only. The index reads the grammar model the cascade was built from, not source text. A reference
kind is `mark.reference-unresolved` when the grammar dropped a construct that could have carried the reference
(a rejected environment, natural class, allomorph, affix process, compounding rule, feature, rule feature, stem
name, MSA or phonological rule; any skipped definition in an HC XML grammar), because a changed object could make
that construct valid and no mark names it. The same code answers an environment GUID an allomorph names but no
environment object stands for (a position, or an environment the compiler dropped) and a syntactic feature
with a default value. A class or MPR feature that a phonological rule also names marks that rule's layer too (see "Phonological rules"). Further refusals by name:

- A phonological feature or value (any token set may change) is `mark.unfollowable.alphabet`; a part of speech is
  `mark.unfollowable.category`.
- A syntactic feature that an affix template's required structure names is `mark.unfollowable.template-structure`: an
  optional slot can accept a bare stem that uses none of the template's rules.
- A syntactic feature that a compounding rule's non-head requirement names is `mark.unfollowable.non-head-restriction`:
  the cascade keeps only the roots whose features unify with that requirement, so deleting the feature gives the
  rule roots the Baseline run has no path for. A rule's non-head exception features are not tested at all, so
  following one still reaches every root the rule could take.
- A syntactic feature that some requirement checks (an affix or realizational rule's required structure, or a
  compounding rule's head requirement) is `mark.unfollowable.category-track`, but only in a run where the head
  restriction below excludes roots: deleting it widens which roots can head a rule, which the restricted run has no
  path for. `out`-only and entry-only features stay followable.

### Compound heads

A query that marks a compounding rule runs that rule on a stack whose `Lex` holds only the roots that can head it;
the plain screen and every other query use the full `Lex`. A root can head a rule when some feature structure it
reaches by synthesis satisfies the rule's head requirement. The reach is the closure of the root's own structure under
every affix, realizational (`real_fs`) and compounding rule (a rule applies when its requirement unifies, then
`priority_union(unify(requirement, f), out)`), ignoring order, strata and counts, and projected onto the features some
requirement checks. A start whose closure passes 4096 structures admits every rule and is counted in `closureCapFallbacks`.
When every root can head the rule (default compounding, or no head requirement) the query is unchanged.

A query with other members runs as two parts: the compounding rules on the restricted stack, everything else on the
full one. The answer is `maybe` if either part says `maybe`, `no` only if both say `no`, and otherwise `undecided`
(with the reason of the undecided part). The query's summary gains `headRoots`: `status` (`restricted`, or `wide` when
the restricted `Lex` could not be built and the full one was used), `keptRoots`, `excludedRoots`,
`closureCapFallbacks`, and each part's `maybe`, `no` and `undecided` counts. Those part counts are the query's own passes over the words, before the screen's verdict: a word the screen answers `no` is `no` for the query in its rows and its `counts`, but the parts still count what each pass said of it.

The index is gated against changed parses (ADR 0017), not yet on every holder. `screen_affected_mutation.rs` edits or deletes an object, parses both corpora and requires every changed word to be `maybe` or `undecided` in one run (it also fails when a hand-edited snapshot has a key the snapshot types drop). It covers a class (affix and stem environments, a phonological rule), an environment (affix, stem, deleted), a syntactic feature on a derivational suffix and an exception feature (deletion refuses the after run; the holder mark is tested positively). `cascade_query_gate` asks class, environment and MPR-feature queries against plain HermitCrab, and plants a no-referrer defect and a feature-specific one.

Also gated by mutation cases (each requires the Baseline run alone to mark the changed words):
- a class in an affix process input part;
- an exception feature on a compounding rule's constituent, an inflection class on a compounding outcome (the subrule's `out_mpr`) and an exception feature on a phonological subrule;
- a syntactic feature in a stem name's region.

Pinned, not mutable: a class an affix process inserts is refused (`construct.class-modify-without-feature-lanes`). FieldWorks cannot express a class in a compounding pattern or a required or excluded exception feature on a compounding subrule, so those arms have no case.

The oracle gate (`cascade_query_gate`) also asks an MPR feature whose only holder is a phonological subrule (a feature that subrule excludes), and a fault that drops the phonological holders goes red.

A present object no referrer names is followed with an empty mark (every row `no`): nothing in the grammar uses it.
An object absent from the grammar is `mayBeAbsent` territory as for every kind: an id that matches nothing is
`mark.unknown-id` unless flagged (the compiler compacts away only unnamed classes, so a named class nothing uses is
present and followed with an empty mark).

Two classes that share a name are `mark.reference-unresolved` for `natural-class`: environment tokens and affix
patterns resolve a class by name, the first of equal names winning, so an edit can move a reference to a class that
was not queried.

Kinds PanGloss knows and does not follow answer `mark.unfollowable.<name>`: `stratum`, `character-table` and `phoneme` (`alphabet`). Any other kind is `mark.unknown-kind`; an
unknown kind is never a `bad_request`, so a new kind needs no schema change. A kind whose object can change
acceptance without any referrer in the derivation is refused, never marked as an empty set.

`mayBeAbsent` applies only when the id matches nothing in any family of the grammar: the object then marks
nothing, sound because a grammar without it has no parse using it (set it for an object added in the
baseline or deleted in the after run). A matching id ignores the flag. An id that matches only an object of
another kind is `mark.kind-mismatch`, flagged or not. An id that matches nothing and is not flagged is
`mark.unknown-id`. `compound-default` is absent, with no flag, when the grammar has no default compounding rules.

The default compounding rules exist only while the project has no compounding rule, so adding the first rule or
deleting the last switches them off or on, and the words that change parse use no rule the query names. A
`compound-rule` member that is absent (`mayBeAbsent`) therefore also marks the default compounding rules when the
grammar has them: its member stays `absent`, and the query is `followed` over the defaults.

### Status of a query

Per query the summary gives `status`:

- `followed`: every object is followed or absent-and-flagged, and at least one is followed; the query marks the union.
- `absent`: every object is absent; every row is `no` for the name.
- `refused`: one refused object refuses the whole query, never a followed subset; the name is `undecided` for every row, but only the summary says so (its `code`): a row
  carries nothing for a refused query, so the rows do not grow with the queries the run could not answer, and `affected`
  still counts the refused query as `undecided`. The run still exits 0. The codes are `mark.unknown-id`, `mark.unknown-kind`,
  `mark.kind-mismatch`, `mark.unexpected-id`, `mark.unfollowable.<name>`, `mark.reference-unresolved`, `budget.query-answers`,
  and, when the query's marked layers could not be built, `budget.query-build`
  (a word a built part of the query answers `maybe` stays `maybe`; no row is `no`).

When the serve op's supplied-root overlay is eligible ([#1582](https://github.com/sillsdev/PanGloss/issues/1582)), queries run over both official and supplied roots and accept `pgl_...` IDs under `kind: "root"` (active entries match in the overlay, superseded entries delegate to the official entry, inactive entries resolve as `absent`, and official-entry queries also mark active overrides). When the overlay falls back (`lexicon.supplied-roots`), the query summary's `counts` follow the cells, while `status` and the narrower figures (`envGate.answeredNo`, `headRoots`, `absent`) describe the grammar without the added stems, so a host must read the rows and cells for the answer.

A refused build or screen (`build.status` `refused`) makes every query `refused` with the build's `reason` as its `code`, whatever the query names. Rows stay one per input line (`outcome` `undecided`, `reason` the build's) and carry no `queryReasons`: the summary's `build.status` and `queriesRefused` say it once.

### Rows and summary

Rows gain, when `--query` is given:

- `uses`: the names that are `maybe`, in file order; absent when none. A followed query in neither `uses` nor `queryReasons` answered `no`.
- `affected`: `maybe` if any query is `maybe`, else `undecided` if any is, else `no`; a row the screen answers `no` is `no`.
- `queryReasons`: for each `undecided` query that was not refused, in a run whose build was not refused, its reason code (the screen's own codes, `budget.query-build`, `construct.phonology-rule-not-modelled`, `construct.phonology-deletion-with-partial-rules`, and, on the serve op `screen` when the supplied-root overlay falls back, `lexicon.supplied-roots`, see [#1582](https://github.com/sillsdev/PanGloss/issues/1582)).

Rows version 2 (#1035) drops the `queries` map (query name to `maybe`, `no` or `undecided` for every query, on every row) of version 1: `uses` lists the `maybe` names and `queryReasons` the `undecided` ones, so the map repeated what they say and cost one entry per query per word.

#### Environment gate (#839)

A followed query made only of `environment` objects may answer `no` for a word without running the marked screen, when
the word has no witness for any surface environment the query touches. A witness is a span-free test over the cascade's
closure rows through their spellings (classes by unification, boundary rows and unspelled rows skippable). The gate holds
for a query only while every owner it marks satisfies the per-run conditions: each queried pass has a compiled surface
environment of a gated shape (require, no alpha variable, no boundary literal, bounded quantifier) from a FieldWorks
environment; the allomorph keeps an environment outside the query; the non-queried neighbours of each block of queried
passes (a root allomorph and each sibling, also with the query removed from both) are not equal, where the query is the whole set of its environment members removed together, never one member at a time; and every member of the
query was followed. Stem-side-only passes, infixes, reduplication, stem-allomorph affix processes, HC XML allomorphs and a
mixed query (any non-environment member) stay on the whole marked screen. A grammar whose affixes write `Modify` or
`InsertContext` rows, or with several character tables, has no informative witness and is not narrowed.
The summary's query object gains `envGate`: `status` `applied` (with `environments` and `answeredNo`), `wide` (with the
`reason` the query kept the whole marked screen) or `unavailable` (with the `reason` no witness index exists). It is
absent for a query that is not an environment query. A circumfix pass has its own wide reason, `wide.circumfix`.

Contracts the caller must hold:

- One query per Proposal: send every changed environment of a Proposal as members of ONE query. The gate compares each
  allomorph and each neighbour pair with the whole set removed together; two queries that each name part of the set can both
  pass while the union would not (passes `[p, q1, q2, n]` with `p` equal to `n`).

#### Budget contract

`screen` is FST-only and has no per-word parse budget. A `no`, from the marked screen or from the environment gate, means
"the analyses are identical if both parses run to completion". The caller must treat as affected, whatever the screen says:

1. any word whose last real parse was capped, timed out or ran out of memory;
2. any word whose last parse used at least 90% of a cap (work, path or time): a screened edit can change HermitCrab's work
   through rejected tries without changing any analysis, so a word near its cap can newly exhaust it;
3. any word that is `maybe`, `undecided` or refused, as now.

A screen `no` guarantees identical analyses, not an identical HermitCrab search or work count: HermitCrab still tries rules
and allomorphs that cannot succeed, and an edit can change that work, without bound for a rule edit. The 90% headroom rule
forces such words in for a re-parse; a budget flip outside that margin is out of contract, and the once-per-round full-corpus
run is the backstop. Rule 1 (the baseline rule) is tracked in Motif as motif#1158.

This hole is shared by every screen `no`; the gate does not introduce it.

#### Phonological rules (#728)

Every derivation passes through every phonological rule, applying it or not, so an edit can change a derivation that did
not fire the old rule: a deleted obligatory rule makes the word it would have changed parse, and a widened environment
removes a parse that went through the old rule's identity. The mark is therefore not "the rule changed the word" but
"the rule could have fired on this word": a rule's layer is marked as its firing pairs plus the identity read of every
input that has a firing site (the skip image). A word that is `no` for the rule in both runs has no accepting path with a
firing-capable site in either grammar, so its analyses are equal in the two. The premise is that each phonological layer
contains HermitCrab's single-rule synthesis at HermitCrab's own intermediate forms (so the rest of a derivation survives
when one rule is skipped or removed), that the joint closure only grows with the rule set, and that HermitCrab's parse set
changes only through synthesis. The W6 whole-rule gate (`cascade_w6_fuzz.rs`, `w6_nets_contain_single_rule_synthesis_*`)
carries the containment on closure-row strings; a change that narrows a layer below it breaks #728 as well. The one known
case outside it, a deleting rule beside partial rules that re-spell the deleted material, answers `undecided` for every
phonological query of the grammar (`construct.phonology-deletion-with-partial-rules`). A rule with no layer (not modelled) is
`construct.phonology-rule-not-modelled`. Precision is the cost: a word is `maybe` for each rule whose environment the word
can meet, fired or not. A rule the layer builds without its environments (iterative epenthesis, iterative deletion) is restricted to the inputs where the rule's own one-pass net first changes something, since the first application of a rewrite checks its environment on the unchanged input (#774). A rule moved or reordered needs both rules named (the rest of a change is the changed objects).

The summary gains `queries`, an object keyed by query name (names are unique): each value holds `status`, `code` (when refused),
`expands` (`roots`, `rules`, `phonRules`, `layers`: what the query marked), `members` (one `{kind, id, status, code?, matched}` per
object, `matched` counting the entries and rules the id resolved to), `counts` and `tokenCounts`, `undecidedByReason`,
`carrierLayers` (layers holding the query's arcs), `buildSeconds`, `runSeconds` and the marked screen's `screen`
table counters. There is no limit on carrier layers (version 2 retired `budget.query-carriers`: a query whose rule sits on 41 copies of a stratum is answered). A query's tables, the plain ones and one marked table per distinct carrier table, share one 1 GiB budget; a word over it answers `undecided` with `budget.screen-bytes`. A query's `screen` counters describe its marked chain over every word it screened: `preimages` (the marked and sites pre-images and the plain pre-images of the marked automaton, not the plain chain of the word), `cycleSkips` (blocks of identical layers cut short, repeats found on the pair of the word's plain automaton and the marked one) and `tableBytes` (the plain and marked tables, each distinct table once). The plain chain of a word is computed once for all the queries of a run that share a layer stack and dropped with the word (#1078), so a query adds only its marked automaton (the plain chain has one step counter per word and set, each query's marked chain its own, so a query that once hit `budget.screen-steps` on the sum can now answer; a cap in the plain chain makes only the queries that read below the layer it stopped at `undecided`); the plain chain's own pre-images are in no query's counters, and a query's `runSeconds` is its share of the time of its set. Version 1 summed them over one screen per carrier. The summary also gains `queriesRefused`
(count of queries with status `refused`) and `wholeCorpus` (true when any query is refused or the build is refused).

File-level faults stay `bad_request`, raised before anything is written: bad JSON, wrong schema or version, an unknown field, a
duplicate or empty name, empty `objects`, an object with no `kind`, an empty or missing `id` where the kind needs one, a non-boolean `mayBeAbsent`.

Two runs, one per grammar (baseline and after), answer one queries file; `grammar.fingerprint` tells the summaries apart.

A simultaneous rewrite rule with a focus of two or more tokens is screened in two cases: when no two of its sites can share a segment (no shift of the focus where each overlapping pair of nodes may match one segment, by feature lanes, where a segment that leaves a feature unset matches every value of it, or by spelling in a grammar without phonological features), the layer is an optional any-value replace with the rule's environments dropped, a superset of HermitCrab's output; when sites may overlap and every subrule is same-length (`rhs.len() == lhs.len()` with simple focus and output nodes, and no boundary replacement on an all-segment focus), the layer is a context-gated optional parallel replace `x (->) Out*(x) || L_k _ R_k` closed over overlapping site updates with environments, gates, and alpha variables relaxed. A length-changing overlapping simultaneous multi-token focus (or a boundary replacement on an all-segment focus) still refuses the grammar with `construct.overlapping-simultaneous-multi-token-focus`.
