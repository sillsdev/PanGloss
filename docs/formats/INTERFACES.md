# PanGloss interfaces: one inventory

> This table is a v0.55.0 snapshot. For the surface of the release you run, read `pangloss --describe`; it wins where the two disagree.

Every command, serve op, output format, environment variable and WASM item PanGloss exposes, with its version and known callers.
`pangloss --describe` is the machine twin and wins where the two disagree; fix this table in the same PR that changes surface. `pangloss --help` and `pangloss <command> --help` print the same rows as text to stdout (exit 0).
Every command reads its argv through one parser driven by the flag rows `--describe` prints: an unknown flag, a missing or empty value, a value of the wrong type or outside its enum, a repeated flag (unless `repeatable`) and a wrong argument count are usage errors, written to stderr with exit 2. `--` ends flags; everything after it is positional, and `-h`/`--help` count only before it. Flags may sit among positionals; `--flag=value` and `--flag value` both work for a flag that needs a value, and an optional-value flag takes `=value` only. The grammar positional is spelled `<grammar>` everywhere. The exit-code table and the `pangloss.error` document are in [error.md](error.md): 0 ran (honest non-answers included), 1 ran and failed, 2 usage, 3 missing prerequisite; under `--json` a failure prints one error document on stdout. Each command declares its `exitCodes`, and a `--json` command its `errorCodes`, in `--describe` (`interfaces.error` names the schema and the shared codes).
Design rules for changing any of it: `.claude/skills/pangloss-api-design/SKILL.md`. Drift not yet fixed:
`.claude/skills/pangloss-api-design/references/known-debt.md`.

Snapshot: PanGloss v0.55.0. "Added" is the oldest CHANGELOG mention (approximate).
**Callers** are per Motif caller map, 2026-11-27 (source: Motif origin/main `src/`, non-test; Motif pins PanGloss 0.35.5 until its pin moves to v0.36.0 with the contract release, sillsdev/PanGloss#552): M = Motif calls it, L = lane scripts only, D = dev tooling,
V = Vern (the VS Code spell checker; sillsdev/PanGloss#908), none = no caller and no plan. No caller alone is not grounds for removal; retirement is an owner decision per surface, and a retired surface (**removed**) is deleted outright with no notice or alias.

**Level** (owner decision 2026-11-27): **experimental** = may change without coordinating with Motif; **stable** = changes only additively, or with a version bump coordinated with Motif; **frozen** = never grows. `--without` and `--retire` are stable; `--rule-costs`, `--query-fields` and `--include-selectable` are frozen. Other rows carry a provisional level (stable if Motif or a lane calls it, experimental for dev tooling) until the owner sets it. Showing the level in `--describe` is code: see the follow-up issue.

## CLI commands

| Command | What | Added | Version / output | Callers | Level |
|---|---|---|---|---|---|
| `batch` | parse a word list to TSV, about 35 flags | 0.3.x | `pangloss.batch-tsv` 5 ([batch-tsv.md](batch-tsv.md)); main output `--out <path>` | M, L | stable |
| `parse` | one word: trace, gloss, realize | 0.3.x | `pangloss.trace-details` 7, `pangloss.trace` 1 (`--json`) | M | stable |
| `serve` | resident parser, JSONL on stdin and stdout; `ready` and every `result` carry `grammarId` and `configHash` (#910) | 0.3.1 | `pangloss.serve` 4, JSONL ([serve-protocol.md](serve-protocol.md)) | M | stable |
| `import` | fwdata or fwbackup to snapshot; `--digest` (0.50.0) prints the [grammar digest](#grammar-digest) instead | 0.3.0 | `pangloss.snapshot` 4; output `--out <path>` | M | stable |
| `pack` | build a `.pgpack` container v2 language pack from a grammar or FieldWorks project (#138) | 0.48.0 (container v2) | `pangloss.pack` 1 (`--json`); output `--out <path>` | V (planned) | experimental |
| `export-spelling-marks` | FieldWorks project to a `pangloss-spelling-marks/v1` document of its correct and incorrect wordforms | 0.40.0 | `pangloss-spelling-marks` 1 ([spelling-marks.md](spelling-marks.md)) | V (via serve) | experimental |
| `import-fieldworks-words` | FieldWorks added-word `.dic` to the accepted words of a `pangloss-word-lists/v2` document | 0.43.1 | `pangloss-word-lists` 2 ([word-lists.md](word-lists.md)) | V (planned) | experimental |
| `export-hc-xml` | snapshot to the HC XML the C# loader reads; refuses what XML cannot say | 0.35.7 | `pangloss.export-hc-xml` 1 ([export-hc-xml.md](export-hc-xml.md)) | D, L | experimental |
| `facts` | snapshot to facts.sqlite | 0.7.0 | `pangloss.facts-result` 1; facts.sqlite 10, context 1, `pangloss.batch-stats-manifest` 3 | M | stable |
| `grammar-health` | health report JSON | 0.3.0 | `pangloss.grammar-health` 6; output `--out <path>` | M (CLI) | stable |
| `stats` | read the stats cache | 0.14.0 | `pangloss.stats` 1 rows (`--json`), `pangloss.stats-cache` 13 ([stats-cache.md](stats-cache.md)) | M, L | stable |
| `stats-cache` | cache maintenance (not in USAGE) | 0.21.0 | | none | stable |
| `phonology-examples` | request, save, check phonology examples | 0.8.5 | `pangloss.phonology-examples` 3 | M | stable |
| `generate` | HC XML ids; `--request`, `--requests` JSONL (0.35.3); `--out`, `target`/`cell` rows (batch only) | 0.29.0 | request schemaVersion 1 (`docs/generation.md`) | M (via serve), L; `--requests`: Motif caller planned (motif#278) | stable; `--out`, `target`/`cell`, `--trace-all` experimental |
| `why-not` | first failing constraint | 0.28.0 | `pangloss.whynot` 2, `pangloss.whynot-rows` 1 ([why-not.md](why-not.md)) | M | stable |
| `analyze-text` | segment text, Language Pack evidence (`--dictionary`, `--max-suggestion-chars`) | 0.17.0 | `pangloss.text-analysis` 3 (`docs/text-analysis-format.md`) | none | experimental |
| `cost-compare`, `readings-histogram` | compare batch TSVs | 0.13.0 | `pangloss.cost-compare` 1, `pangloss.readings-histogram` 1 | D | experimental |
| `morpheme-stats` | count word shapes (stem class, root, affix sequence) of text files (#1338, #1389) | 0.44.0 | `pangloss.morpheme-stats` 2 ([morpheme-stats.md](morpheme-stats.md)); main output `--out <path>` | none yet (spelling ranking, #1337) | experimental |
| `screen` | FST-only yes/no/undecided per wordform | 0.37.0 | `pangloss.screen` 2, `pangloss.screen-row` 2 ([screen.md](screen.md)); main output `--out <path>`; `--summary-out` | M | experimental |
| `rule-diagnostics` | write a 4-column TSV of declined rule shapes (`rule`, `severity`, `shape`, `message`) for the conformance suite (PROTOCOL.md section 15) | 0.52.0 | `pangloss.rule-diagnostics-tsv` 1; positional `<output.tsv>` | D | experimental |
| `--describe` | machine-readable surface (the `describe` subcommand was removed) | 0.3.0 | `pangloss.describe` 2 | M (capability gate) | stable |
| `--version`, `-V` | version | 0.1.0 | text | M | stable |
| `__compile-worker-child` | hidden, internal | | | D | experimental |

### Flag groups worth knowing

| Group | Flags | Added | Callers | Level |
|---|---|---|---|---|
| batch caps | `--work-cap`, `--word-timeout-ms`, `--threads`, `--work-columns`, `--word-mem-cap-mib`, `--capture-cap-mib` | 0.9.0 to 0.2x | M | stable |
| batch analyses | `--analyses`, `--morph-spans` (0.34.0), `--query-fields` (0.35.0), `--rules-fired` (0.38.0), `--analysis-facts` (0.50.0), `--lexicon` (0.54.0, #1545), `--morph-occurrences` (unreleased, #1676, #1671) | 0.10.0 | M for `--analyses`, `--rules-fired` (motif#830) and `--morph-occurrences`; `--analysis-facts`, `--lexicon`: linguistic-assistant morph LM (#1545); `--query-fields`: frozen | stable (`--query-fields` frozen); `--analysis-facts`, `--lexicon` experimental until the morph-LM schema is locked (#1545) |
| grammar digest | `--digest` (on `import`); `batch --analyses` writes one `GRAMMARDIGEST<tab><json>` stderr line ([grammar digest](#grammar-digest)) | 0.50.0 | M (planned, motif#2091) | experimental |
| batch stats | `--stats`, `--cache`, `--stats-manifest`, `--stats-profile`, `--stats-compact`, `--cache-pack` | 0.14.0+ | M (first three) | stable |
| batch retire | `--retire`, `--retire-out` (`pangloss.retire` 2), `--without` | 0.35.0, 0.35.3 | none; supported (stable, future capability) | stable |
| batch result cache | `--result-cache` (a folder marked `.pangloss-result-cache`; refused when not empty and unmarked, or when an `HC_*` diagnostic or `HC_RSL` is set), `--result-cache-max-mib` | 0.35.0 | none | stable |
| batch word limit | `--max-words N\|all` (status `NOTPARSED` in the TSV, `notParsed` in `--analyses`, [batch-tsv.md](batch-tsv.md#word-limit)) | 0.50.0 | none yet; Motif and the rig planned | experimental |
| batch screen first (native builds) | `--screen-first skip\|check` (status `SCREENED` in the TSV, [batch-tsv.md](batch-tsv.md#screen-first)), `--cache-dir` (#1553) | 0.50.0 | none yet | experimental |
| batch parser setting | `--always-enforce-final-templates` | | none | stable |
| parser setting (`batch`, `parse`, `serve`) | `--remove-redundant-deletion-unapplications[=true\|false]`, default on (Machine `RemoveRedundantDeletionUnapplications`, sillsdev/machine#655); `=false` is refused with `--stats` | 0.39.15 | L (lane grammars, Mbugwe first); `=false` for exact-Machine comparison | experimental |
| batch engine | `--engine hc` (the fst engine and the prefilter were removed, ADR 0026), `--partials`, `--start` | 0.18 to 0.24 | L, D | experimental |
| batch diagnostics | `--cost-column`, `--no-flush` | 0.13+ | D, L | experimental |
| rejection trace (`parse`, `batch`) | `--trace-rejections`, `--trace-options`, `--trace-max-paths`, `--trace-max-events`, `--trace-max-bytes`, `--trace-max-depth` | 0.3.0 | M (parse) | stable |
| parse | `--trace[=file]`, `--json`, `--trace-details`, `--rule-costs[=N]` (0.35.4), `--gloss`, `--guess`, `--without`, `--translate[=explain\|ir]` (unreleased, #1865, #1867, #1868; a preview of word translation) | | M for the trace trio; `--rule-costs`: frozen; `--without`: supported; rest none | stable (`--rule-costs` frozen, `--translate` experimental) |
| serve | `--project`, `--grammar [<language>=]<path>` (repeatable; #914), `--work-cap`, `--word-timeout-ms`, `--word-mem-cap-mib`, `--guess`, `--timing`; `--dictionary <language>=<prefix>` (repeatable; 0.39.25, #914), `--spelling-marks <language>=<path>` (repeatable; 0.40.0, #1114), `--text-policy <path>` (0.48.0, #1460), `--document-stats-max-bytes <N>`, `--document-stats-max-docs <N>` (0.45.0, #1339), `--resource-profile <low-memory|balanced|throughput>` (0.46.0, #962) | 0.3.1 | M; `--grammar`, `--dictionary`, `--spelling-marks`, `--text-policy`, `--document-stats-max-bytes`, `--document-stats-max-docs`, `--resource-profile`: V | stable; `--grammar`, `--dictionary`, `--spelling-marks`, `--text-policy`, `--document-stats-max-bytes`, `--document-stats-max-docs`, `--resource-profile` experimental |
| grammar-health | `--fw-project`, `--stored-analyses`, `--snapshot-out`, `--facts-out`, `--facts-context`, `--facts-light`, `--shadowed`, `--include-selectable` (0.35.1), `--log-guids` | | M for the first group; `--shadowed` planned (motif#438); `--include-selectable`: frozen | stable (`--include-selectable` frozen) |
| generate | `--request`, `--requests`, `--attested`, `--out`, `--append`, `--max-rows`, `--start-line`, `--trace-all`, `--lexicon` (0.54.0, #1545) | 0.29.0 to 0.35.3 | M; `--lexicon`: linguistic-assistant morph LM (#1545) | stable; `--out`, `--append`, `--max-rows`, `--start-line`, `--trace-all`, `--lexicon` experimental |
| analyze-text | `--profile`, `--pack`, `--dictionary`, `--max-suggestion-chars`, `--max-checked-occurrences`, `--max-alternatives`, `--all-readings` | 0.17.0 | none | experimental |
| screen (native builds) | `--summary-out`, `--morphemes`, `--query`, `--deadline-ms`, `--template-stage` (0.41.0, #1170), `--cache-dir` (0.47.0, #664) | 0.37.0 | M | experimental |
| pack | `--out`, `--text-policy`, `--tier0`, `--training-counts`, `--word-counts` (0.54.0), `--corpus-name`, `--corpus-rights`, `--no-screen`, `--template-stage`, `--compress`, `--license-class`, `--license-spdx`, `--sign-key`, `--key-id`, `--json`, `--diagnostics-out` | 0.48.0 | V (planned) | experimental |
| why-not | `--expect`, `--expect-guid`, `--expect-json`, `--allomorphs`, `--json` | 0.28.0 | M | stable |
| stats | `--group`, `--kind`, `--object`, `--stratum`, `--direction`, `--word`, `--top`, `--sort`, `--exclude-censored`, `--wide`, `--by-kind`, `--json`, `--cache`, `--out` | 0.14.0 | M (`--group`, `--json`, `--cache`, `--out`) | stable |
| morpheme-stats | `--out`, `--threads`, `--work-cap`, `--word-mem-cap-mib`, `--word-timeout-ms` | 0.44.0 | none yet (#1337) | experimental |
| readings-histogram | `--grammar`, `--limit` | 0.36.0 | Motif caller planned (#396) | experimental |
| diagnostics out (`batch`, `parse`, `generate`, `why-not`, `import`, `analyze-text`, `phonology-examples`, `readings-histogram`, FST commands) | `--diagnostics-out` | 0.37.0 | none (no caller yet) | experimental |
| export-hc-xml | `--out`, `--json` | 0.35.7 | D, L | experimental |
| import-fieldworks-words | `--language`, `--dic`, `--dir`, `--out`, `--force`, `--json` | 0.43.1 | V (planned) | experimental |
| export-spelling-marks | `--out`, `--language` | 0.40.0 | V | experimental |
| keyboard-cost-table | `--layout`, `--language`, `--kmx`, `--kmx-id`, `--kmx-version`, `--kmx-report`, `--out`, `--json` | 0.44.0 | V | experimental |
| facts | `--out`, `--context`, `--stats`, `--stats-manifest`, `--light`, `--json` | | M | stable |

### Grammar digest

`pangloss import <project.fwdata|fwbackup|snapshot.json> --digest` writes no snapshot and prints one stdout line (#1617):

```json
{"grammarDigest":"sha256:<hex>","grammarDigestSemantics":"snapshot-grammar-sha256-v1","complete":true}
```

- The digest covers the snapshot's `schema`, `schemaVersion`, `project`, `featureSystems`, `phonology`, `morphology` and `lexicon`. It leaves out exactly four things: `project.name` (copies under other file names share a digest), `project.writingSystems` (each listed writing system's text direction and default font, which only style display), `morphology.descriptions` (display text for parts of speech and features) and `conversionProvenance` (how the import went). A project and the snapshot `import` writes from it give the same value. It is not `grammarHash` or serve's `grammarId`, which cover the name.
- Compare two digests only when `grammarDigestSemantics` matches.
- The digest identifies the grammar, not the parser: it does not cover the PanGloss version or its grammar compiler, so key a stored result on the parser too.
- A bare `.fwdata` is read with the `WritingSystemStore/*.ldml` files beside it, which supply the exemplar characters: a copy without that folder can give another digest. A `.fwbackup` carries its own.
- `complete` is `true` when the import read the writing system files whole and `false` when it could not: the store is not a readable folder, a file in it cannot be read, or a listed writing system's `.ldml` is not a whole XML document. The import records this as `conversionProvenance.writingSystemsRead`, so the snapshot reports what its import did. `null` means unknown, because the snapshot has no record (an older PanGloss wrote it, or no project import did): treat it as not complete.
- A source with a fatal issue refuses with the output and exit code of `import`. `--digest` with `--out` is a usage error (exit 2). `--diagnostics-out` still writes its file.
- `batch --analyses` writes the same members on stderr as `GRAMMARDIGEST<tab><json>`, once, for the grammar it loaded; the sidecar rows do not change. There is no line for an HC XML grammar, `--without`, a diagnostic run, or a `--result-cache` run that parses nothing.

## serve ops (`pangloss.serve` 4; `interfaces.serveOps` in `--describe`)

| Op | Added | CLI twin | Callers | Level |
|---|---|---|---|---|
| `parse` (`traceDetails`, `ruleTrace`, `ruleCosts`, `analyses`, `morphSpans` 0.39.19, `morphOccurrences` unreleased (#1676, #1671), optional `casePolicy` / `form` 0.53.0 (#1584), optional `unsegmentableAt` when `SKIPPED`; answered by `pg-service`) | 0.3.1 | `parse` | M | stable |
| `generate` (answered by `pg-service`; serve and `generate --requests --lexicon` take a `pgl_` `root.entryGuid` of an active supplied root, `msaGuid`/`formGuid` refused, `morphemes[]` stays grammar-only, 0.54.0, #1545) | 0.29.0 | `generate --request(s)` (`--requests --lexicon` for `pgl_` roots) | M | stable; `--out`, `target`/`cell`, `--trace-all`, `pgl_` root experimental |
| `inventory` (answered by `pg-service`; `stemClasses` 0.39.26, #1080; `featureAbbreviations` 0.46.0, #1308; `grammarName` 0.50.0; `includeRootClasses` / `rootClasses` 0.50.0, #1545, caller linguistic-assistant morph LM) | 0.3.0 | none | M | stable; `includeRootClasses` / `rootClasses` experimental until the morph-LM schema is locked (#1545) |
| `match` (`boundaryMarkers` 0.35.3; answered by `pg-service`) | 0.29.0 | none | M | stable |
| `effects` (`outputMatchPattern` 0.35.0; answered by `pg-service`) | 0.29.0 | none | M | stable |
| `segment` (`isWordForming`, `joinsWords`, `words`; 0.39.22; answered by `pg-service`) | 0.39.22 | none | V | experimental |
| `screen` (`words`, `queries`, optional `unsegmentableAt` on `shape.invalid` rows; 0.39.24; answered by `pg-service`: every target runs precompiled `CascadeLayers` without `foma`, and native targets add `pg-foma` compilation and queries — every native `pangloss` and C ABI build; `pangloss screen` is an adapter over it; [ADR 0026](../adr/0026-cascade-runtime-compiler-seam.md)) | 0.39.24 | `screen` | V (subprocess today), M | experimental |
| `check` (statuses, `languages`, `casePolicy`, `source`, NFC/NFD/mixed words, FieldWorks `SpellingStatus` as `source: fieldworks`, `inputsStamp` (#1397); 0.39.24; answered by `pg-service`; one spelling source per language, a grammar or a `--dictionary` pack; `wrong-script` status with `fix`, and `foreignLetters` on `misspelled`, #1051; `other-script` status, #1348; `outOfInventoryLetters`, `encodingDefects`, and dictionary-only `other-script` from the tag's BCP 47 script subtag, #1458, or else from the dictionary's own words, #1527; optional `unsegmentableAt` on `incomplete` with `invalid_shape`, #1457; optional `text`, `spans`, `hyphens`, `detectLanguages`, `CheckRun.language` optional, `CheckItem.sentence`/`explicit`, `results[].start`/`end`/`sentence`, `sentences[]`, `documentLanguage`, #916) | 0.39.24 | none | V | experimental |
| `classify` (batch 12-bucket token classification over `words` 1-65,536 with optional `languages`, `casePolicy`, `includeSummary`, `similarity` `{ enabled, maxSimilarityWords, maxCandidates, maxResults }`, and `timeoutMs` 1-600,000; applies `wordLists`/`spellingMarks`, raw encoding defects before `[non_word_rules]` (ADR 0024), reversible `[normalization].equivalences`, primary grammar + script/inventory (grammar-sourced rejections only), `contact_languages` over secondary grammars/dictionaries, and bounded `similarity` capped at 64 NFC chars using edit-1 fallback without screen and lazy one-parent-at-a-time edit-2 (`candidates::Tier2`) with screen; per-request dedup, prefix cancel/timeout, and `inputsStamp`; 0.48.0, #1462; answered by `pg-service`) | 0.48.0 | none (serve-only) | V (planned) | experimental |
| `suggest` (`word`, `languages`, `maxSuggestions`, `maxEdits`, `timeoutMs`, `costTable`, `maxCost`, `suggestWeights`, `suggestWeightsPath` (a `pangloss-suggest-weights/v1` TOML file, `docs/formats/suggest-weights.md`, #1383), `documentId` (open `documentStats` document, `documentCoverage`, refusal `reason` `document_unknown`, #1339), `firstAnswerMs` with the `partial` frame and `ready.suggestStaging`, #909 seam; kind `script` and per-suggestion `changes`, #1051; every suggestion carries a required `cost`; every group carries `weights: {language, sha}`, #1384; `costTable` is `pangloss.costTable` 1, `docs/formats/cost-table.md`, #1058; answered by `pg-service`) | 0.39.25; `cost` required on every suggestion since 0.39.32 (#1058): additive on the wire, no serve schemaVersion bump, no shim (owner 2026-12-11) | none | V | experimental |
| `templates` (`pos` optional GUID/abbreviation/name; `includeDerivation` (0.54.0) adds `strata`, `affixRules`, `compoundRules`, and `msaClass` on template affixes; returns matching and inherited inflectional `templates`, ordered `slots` with `zone`/`optional`, and inflectional `affixes` per slot with `ruleId`, `entryGuid?`, `senseGuid?`, `msaGuid?`, `forms`, `gloss?`, `features`; refusal `reason` `pos_unknown`; 0.46.0, #1309, #1545; answered by `pg-service`) | 0.46.0 | none (serve-only) | V (Build a Word) | experimental |
| `predict` (`prefix?`, `root?` (`entryGuid`/`msaGuid` or `suppliedEntry`), `maxEdits` (`0` or `1`, 0.55.0), `costTable?`, `maxCandidates`/`maxStems`/`maxSynthesized`, `documentId?`, `suggestWeights?`, `includeSupplied`, `includeMetadata`, `includePrefixBranches`, `preferredFrames?` (0.55.0; renamed from `preferredShells`), `preferredClasses?`; read-only live prefix and single-root paradigm prediction backed by root tries (exact-first Damerau-Levenshtein-1), cached edge-affix prefix chains with precomputed 1–2 prefix-pair coalescence, `Training::Shape` `top_root_seqs`/`top_class_seqs`, `TRNG` `word_counts`, open-doc `SurfaceWordCounts` with `maxChecks: 0` and optional `docRootCount`, Turkish `İ`/`I` case folding, rich `affixes[]` `{id, slot, side}`, and `alternativeReadings`; 0.54.0, #1545; answered by `pg-service`, `wasm32`-clean) | 0.54.0 | none (serve-only) | V (Morph-LM) | experimental |
| `constrain` (read-only morphosyntactic and template legality oracle for constrained decoding; `root` `{entryGuid, msaGuid?}` or `{suppliedEntry: "pgl_..."}`, or `stemClass` `sig_...`; optional `morphemes`, `order` `"firing"\|"surface"` (surface prefix fix 0.55.0), `includeDerivation`, `includeCompounding`; answers `phonologyChecked: false`, `valid`, `canEnd`, `canTakeRoot?`, `currentPos?`, `stemClass?`, `nextSlots`, `nextMorphemes` with `side`/`slot` aligned with `templates` and `batch --analyses`, `complete`, `stopReason?`; refusal reasons `conflicting_selector`, `missing_selector`, `unknown_entry`, `unknown_msa`, `unknown_supplied_root`, `unknown_stem_class`, `unknown_morpheme`, `invalid_sequence`; 0.54.0, #1545; answered by `pg-service`) | 0.54.0 | none (serve-only) | Morph-LM (#1545) | experimental |
| `stems` (`words` 1-500, optional `limit` 1 or more (default every choice found), or `word`, `stem`, `class` for the preview; `timeoutMs`; optional `documentId` (refusal `reason` `document_unknown`, #1339); opt-in `detail`, `detailLimit` 1-50 (default 5), and `detailStems` (1-50) for bounded per-class differing forms (#1262); opt-in `groupByStem` and `wordCounts` for cross-word NFC stem grouping and class ranking into `candidates` (0.53.0, #1749); per-word `reason`, `classesNotTried`; stop reason `classes_capped`; one choice per stem with ranked `classes`, class fields incl. `properNoun`, reply-level `classInfo` (with optional `abbreviation`, `description`) and `morphemeInfo` (#1432); 0.39.28; answered by `pg-service`) | 0.39.28 | none | V (added stems, #1080) | experimental |
| `lexicon` (`document` or `path`, a LexiconDocument schema 2; replaces the session's added stems; emits `inputsStamp` (#1397); 0.39.27; answered by `pg-service`; error codes `lexicon_unreadable`, `lexicon_schema_unsupported`, `lexicon_invalid`, `lexicon_grammar_mismatch`, `revision_conflict`; optional `expectedRevision`, 0.50.0; `batch --lexicon` and `generate --requests --lexicon` read the same document) | 0.39.27 | `batch --lexicon`, `generate --requests --lexicon` | V (added stems, #1085) | experimental |
| `lexiconEntry` (read-only batch lookup by `entryIds`, `senseIds`, `msaIds` up to 1,000 total with optional `glossWs` filter; returns multi-WS `entries` with `headword`, `citationForm?`, `lexemeForm`, `morphType`, `homograph?`, `allomorphs[].markers`, `senses[]` POS labels, and `msas[].kind` (`stem`/`inflectional`/`derivational`/`affix`), plus optional `missingIds`; 0.52.0, #1751; answered by `pg-service`) | 0.52.0 | none (serve-only) | V | experimental |
| `lexiconSearch` (read-only forgiving search across grammar senses and active supplied stems: `query`, `kind`, `category`, `slot`, `glossWs`, `entryGuids`, `senseGuids`, `msaGuids`, `matchCase`, `wholeWord`, `limit`, `costTable`; returns `rows`, `totalMatched`, `didYouMean`, cross-filtered `counts`; 0.46.0, #1310, #1715; answered by `pg-service`) | 0.46.0 | none (serve-only) | V (Find a Morpheme, #1310) | experimental |
| `lexiconSuppliedRoots` (read-only complete, unranked ID lookup over active supplied roots by optional POS `class` with transitive descendant expansion and/or exact whole `gloss`, both NFC and Unicode case-insensitive; no row cap; live session state; `complete`/`stopReason` on cancel or bounds; 0.53.0, #1688; answered by `pg-service`) | 0.53.0 | none (serve-only) | V (vern#707, #1688) | experimental |
| `queryWords` (read-only caller-chunked `motif.query.v2` morph query over 1–10,000 wordforms using `MorphemeIndex` + `VerdictCache`, native `screen` (skipped on `wasm32` or when disabled), and untraced `parse` confirmation; supports `entry:`, `entry:ID:MSA`, `msa:`, `form:`, bare GUID, `root.class:`, bare class/gloss union, `or`, `casePolicy`, `scriptFilter`, and optional `includeAnalyses` (which adds `matched`, the indices of the readings that match, #1826); echoes `inputsStamp` and `queryStatus.members`; error codes `unsupported_query`, `query_refused`; unreleased, #1747; answered by `pg-service`) | unreleased | none (serve-only) | V, M | experimental |
| `wordLists` (`mode`: `"replace"` (default) \| `"patch"`; `document` as TOML text or `path` to a TOML file, a `pangloss-word-lists/v2` document; in `"replace"` mode replaces one language's accepted and ignored words; in `"patch"` mode applies atomic read-only `edits` (`add` with `onConflict: "move" \| "skip"`, `remove`), accepts `language` to create fresh docs when `document`/`path` is omitted or blank, works on non-session languages without mutating session state or `inputsStamp`, preserves comments/layout/CRLF/BOM, and returns `patchedDocument` and `documentChanged` after `WordListsDocument::from_text` verification (0.54.0, #1746); `check` and `suggest` answer them `accepted` or the new status `ignored` with `source: wordlist`, and `suggest` offers accepted words as suggestions with a per-suggestion `source`; emits `inputsStamp` (#1397); positioned TOML refusals carry 1-based `line` and Unicode-scalar `column` (#1586); 0.43.2, #1328; answered by `pg-service`) | 0.43.2 | none | V (planned) | experimental |
| `textPolicy` (`mode`: `"get"` \| `"set"` \| `"clear"` \| `"validate"` \| `"patch"`, `document` or `path`, a `pangloss-text-policy/v1` TOML document <= 256 KiB; manages Layer 3 workspace override over Layer 1 default and Layer 2 `PackManifest.text_policy`, returning `policy`, `provenance`, `sourceSha256`, `hasPgpackBaseline`, `hasWorkspaceOverride`, `changed`, and `inputsStamp`; `mode: "validate"` checks and merges without mutating state and returns `ok`, `errors` (`{message, line?, column?, key?}[]` collecting multiple errors when TOML parses), and `effectivePolicy` when `ok: true` (0.54.0, #1533); `mode: "patch"` applies atomic read-only `edits` (`setNonWordRule`, `setAllCapsMinLen`, `listAdd`/`listRemove`/`listReplace`/`listReset`, `equivalenceAdd`/`equivalenceUpdate`/`equivalenceRemove`/`equivalenceReset`), accepts `language` to create fresh docs when `document`/`path` is omitted or blank, works on non-session languages without mutating session state or `inputsStamp`, preserves comments/layout/CRLF/BOM across standard/dotted/inline/quoted-key/`[[...]]` forms, and returns `patchedDocument` (or `removed: true` when bare with no comments) and `documentChanged` after `TextPolicyDelta::from_text` round-trip verification (0.54.0, #1746); wires `[non_word_rules]` (`source: "policy"`, `ruleId`), `[normalization].equivalences`, locale-aware `case_policy`, and `[segmentation].joiners` into `check` and `segment`; positioned TOML refusals carry 1-based `line` and Unicode-scalar `column` (#1586); 0.48.0, #1460, #1461; answered by `pg-service`) | 0.48.0 | none (`serve --text-policy <path>` startup twin) | V (planned) | experimental |
| `morphemeStats` (`document` or `path`, a `pangloss.morpheme-stats` 2 document, or `clear`; holds training counts that `suggest` folds into `cost`; refusal `reason` `inventory_digest`, `row`, `document`, `too_large`, `unreadable`; 0.44.0, #1341; answered by `pg-service`) | 0.44.0 | none | V (planned) | experimental |
| `documentStats` (`documentId`, `edits`/`replace`/`close`/`include`/`maxChecks`; live per-document word-shape counts under tunable `DocumentStatsLimits`; refusal `reason` `document_drift`, `documents_full`, `document_unknown`, `too_large`, `bad_combination`, `no_inventory`; 0.45.0, #1339; answered by `pg-service`) | 0.45.0 | none (serve-only; `morpheme-stats` offline twin) | V (planned) | experimental |
| `keyboardCostTable` (`layout`, `language` or `kmx` with `keyboardId` and `keyboardVersion` (a compiled Keyman keyboard, base64, at most 512 KiB; deadkeys and sequences skipped), at most one, none is US QWERTY; answers a `pangloss.costTable/1` for `suggest`'s `costTable`, with `layout`, `layoutName`, `chosenBy`, `uncertain` and, for `kmx`, a `kmx` recovery report; error code `unknown_keyboard`; the layouts are listed in `--describe`; CLI twin `pangloss keyboard-cost-table`; not in the browser wasm; 0.44.0, #1052; answered by `pg-service` with the `keyboard` feature, on in `pangloss`) | 0.44.0 | `keyboard-cost-table` | V (keyboard-aware suggest) | experimental |
| `shutdown` | 0.3.1 | n/a | none; keep | stable |

The `ready` line also carries optional `spellingMarks` (0.40.0, #1114; one entry per spelling-marks document the service holds, `{language, sourceSha256, correct, incorrect, projectGuid?}`) and the `spellingMarks` capability, present only when marks are held, caller V (vern), experimental; no schemaVersion bump. It also carries optional `dictionaries` (0.39.25, #914; the Hunspell packs a session holds, with licences) and the `dictionaries` capability, present only when a pack is loaded; no schemaVersion bump. It also carries optional `writingSystems` (0.39.22, #898; vernacular and analysis writing systems with direction and default font; no schemaVersion bump), caller L (vern), stable. It also carries `hasScriptInventory` (boolean, 0.46.0, #1441; `true` when the grammar's script inventory holds at least one letter, `false` when empty; no schemaVersion bump), caller V (vern), experimental. It also carries optional `trainingCounts` (and `ready.grammars[].trainingCounts` when `N > 1`; 0.49.0, #1340; `{status, origin, source?, mismatch?}`), omitted when absent so sessions without counts stay wire-identical, caller V (vern), experimental; no schemaVersion bump.

Internal session layering (immutable `GrammarRuntime` vs mutable `WorkspaceOverlay`, shared `Arc<RuleCache>`, `ResourceProfile`-governed `SecondChanceCache`, and the `CandidateScorer`/`SignalStore` ranking seam) is documented in [ADR 0025](../adr/0025-modular-warm-runtime-and-pluggable-ranking.md).

## Formats and schemas alive

Every JSON document carries `schema` (`pangloss.<name>`) and an integer `schemaVersion`. Streams (serve, JSONL rows), the batch TSV and SQLite files declare theirs in `outputSchema` of `--describe`, with their `form`. Input documents (generate request, phonology-examples request, facts context) carry `schemaVersion`; the facts context also carries `schema: "pangloss.facts-context"`. The facts SQLite file keeps its own identity `pangloss-grammar-facts` (stored in the file as `artifact_meta.format`, `application_id` and `user_version`), the one deliberate non-`pangloss.<name>` id.

| Format | Schema id | Version | Form | Doc |
|---|---|---|---|---|
| batch TSV | `pangloss.batch-tsv` | 5 | tsv | [batch-tsv.md](batch-tsv.md) |
| serve protocol | `pangloss.serve` | 4 | jsonl | [serve-protocol.md](serve-protocol.md) |
| serve protocol JSON Schema | generated from `pg-service` (JSON Schema draft-07, because json-schema-to-typescript cannot resolve 2020-12 `$defs`); TypeScript types in `packages/service-types` | same as the serve protocol | json | [pangloss-service.schema.json](pangloss-service.schema.json) |
| trace-details | `pangloss.trace-details` | 7 | json | [trace-details.md](trace-details.md) |
| trace | `pangloss.trace` | 1 | json | [trace-format.md](trace-format.md) |
| rejection diagnostics | `pangloss.diagnostic` | 3 | jsonl | [rejection-trace-v1.md](rejection-trace-v1.md) |
| why-not | `pangloss.whynot`, rows `pangloss.whynot-rows` | 2, 1 | json, jsonl | [why-not.md](why-not.md) |
| generate rows | `pangloss.generate-rows` | 1 | jsonl | `docs/generation.md` |
| retire | `pangloss.retire` | 2 | jsonl | `docs/retire-format.md` |
| parse analysis rows | `pangloss.parse-analysis` | 1 | jsonl | [parse-analysis-format.md](../parse-analysis-format.md) |
| grammar-health | `pangloss.grammar-health` | 6 | json | `docs/grammar-diagnostics.md` |
| load diagnostics (`--diagnostics-out`) | `pangloss.diagnostics` | 1 | json | [diagnostics.md](diagnostics.md) |
| compile error | `pangloss.compile-error` | 2 | json | `docs/compile-errors.md` |
| stats rows | `pangloss.stats` | 1 | jsonl | [stats-cache.md](stats-cache.md) |
| stats cache | `pangloss.stats-cache` | 13 | sqlite | [stats-cache.md](stats-cache.md) |
| stats manifest | `pangloss.batch-stats-manifest` | 3 | json | [stats-cache.md](stats-cache.md) |
| facts | `pangloss-grammar-facts` | 10 | sqlite | `docs/grammar-facts-format.md` |
| facts result | `pangloss.facts-result` | 1 | json | `docs/grammar-facts-format.md` |
| export-hc-xml | `pangloss.export-hc-xml` | 1 | json | [export-hc-xml.md](export-hc-xml.md) |
| export-spelling-marks | `pangloss-spelling-marks` | 1 | json | [spelling-marks.md](spelling-marks.md) |
| keyboard-cost-table | `pangloss.costTable` | 1 | json | [cost-table.md](cost-table.md) |
| suggest weights (request `suggestWeights`) | `pangloss-suggest-weights` | 1 | toml | [suggest-weights.md](suggest-weights.md) |
| import-fieldworks-words | `pangloss-word-lists` | 2 | toml | [word-lists.md](word-lists.md) |
| text policy (`textPolicy`, `serve --text-policy`, `PackManifest.text_policy`) | `pangloss-text-policy` | 1 | toml | [text-policy.md](text-policy.md) |
| import-fieldworks-words result | `pangloss.import-fieldworks-words` | 1 | json | [word-lists.md](word-lists.md) |
| snapshot | `pangloss.snapshot` | 4 | json | `docs/snapshot-format.md` |
| text analysis | `pangloss.text-analysis` | 3 | json | `docs/text-analysis-format.md` |
| phonology examples | `pangloss.phonology-examples` | 3 | json | |
| cost-compare | `pangloss.cost-compare` | 1 | json | |
| readings-histogram | `pangloss.readings-histogram` | 1 | json | |
| morpheme stats | `pangloss.morpheme-stats` | 2 | json | [morpheme-stats.md](morpheme-stats.md) |
| rule-diagnostics TSV | `pangloss.rule-diagnostics-tsv` | 1 | tsv | conformance `PROTOCOL.md` section 15 |
| error document | `pangloss.error` | 1 | json | [error.md](error.md) |
| describe | `pangloss.describe` | 2 | json | this file |
| screen | `pangloss.screen`, rows `pangloss.screen-row` | 2, 2 | json, jsonl | [screen.md](screen.md) |
| pack | `pangloss.pack` | 1 | json | this file |

## Exit codes and error codes

Every command exits by the table in [error.md](error.md): 0 ran (honest non-answers included), 1 ran and failed or refused, 2 usage, 3 missing prerequisite, 75 out of memory (any command; one stderr `run.out-of-memory` record, no stdout document). `--describe` declares each command's `exitCodes`; a test fails when a command returns an undeclared code. Under a bare `--json` a failure prints one `pangloss.error` document on stdout (`interfaces.error` in `--describe` names the schema and shared codes; `commands[].errorCodes` lists a command's codes). Commands without `--json` write free text to stderr only.

| Command | Exits | `--json` error codes |
|---|---|---|
| `batch`, `generate`, `import`, `grammar-health`, `analyze-text`, `stats-cache`, `phonology-examples` | 0, 1, 2 | none (stderr text; `grammar-health` and `import` print `pangloss.compile-error` on stderr for a grammar that cannot compile) |
| `parse`, `serve`, `why-not` | 0, 1, 2 | `usage`, `grammar_load_failed`, `bad_request`, `internal`; `serve` startup `fatal` line uses `usage`, `grammar_load_failed` and `bad_request` (a `--dictionary` pack that does not load, or a second spelling source for a language) |
| `stats` | 0, 1, 2, 3 (3: the cache holds no per-object facts) | `usage`, `missing_prerequisite`, `internal` |
| `facts` | 0, 1, 2, 3 | `usage`, `missing_prerequisite`, plus its typed codes (`invalid_context`, `output_exists`, `model_mismatch`, ...; see `--describe`) |
| `export-spelling-marks` | 0, 1, 2 | `usage`, `bad_request`, `snapshot_unreadable`, `output_unwritable` |
| `import-fieldworks-words` | 0, 1, 2 | `usage`, `bad_request`, `dictionary_not_found`, `dictionary_unreadable`, `dictionary_malformed`, `output_unwritable` |
| `keyboard-cost-table` | 0, 1, 2 | `usage`, `bad_request`, `unknown_keyboard`, `output_unwritable`, `internal` |
| `export-hc-xml` | 0, 1, 2 | `usage`, `bad_request`, plus its typed refusal codes (`snapshot_unreadable`, `affix_process_unsupported`, ...; see `--describe`) |
| `cost-compare` | 0, 1, 2, 3 | `usage`, `missing_prerequisite`, `internal` |
| `morpheme-stats` | 0, 1, 2 | `usage`, `grammar_load_failed`, `bad_request`, `output_unwritable`, `internal` |
| `readings-histogram` | 0, 1, 2 | `usage`, `grammar_load_failed`, `bad_request`, `internal` |
| `screen` (native builds) | 0, 1, 2 | `usage`, `grammar_load_failed`, `bad_request`, `not_implemented`, `output_unwritable`, `internal`; the document is also written to `--summary-out` |
| `pack` | 0, 1, 2 | `usage`, `grammar_load_failed`, `bad_request`, `output_unwritable`, `internal` |

A `parse` stopped at a work cap, timeout or invalid word shape exits 0; its verdict is in the data (`--trace --json` document, serve response, batch status column) or, in plain text, the `parse incomplete` note on stderr.

The `--describe` `facts` block is `{format: "pangloss-grammar-facts", schemaVersion, applicationId, contextSchema: "pangloss.facts-context", contextSchemaVersion, statsManifestVersion}`: the facts SQLite identity, the input context document's schema id and version (`contextFormat` and `contextVersion` are gone), and the stats manifest `schemaVersion` it reads.

## Which diagnostic output to use

| Question | Use |
|---|---|
| Why does this word not parse as these morphs? | `why-not` |
| What did ordinary parsing reject? | `parse` or `batch` with `--trace-rejections` |
| Everything one word did, structured | `parse --trace-details` |
| Which rule spent the work budget? | `parse --rule-costs` (trace-details with `ruleCosts`) |
| Full unmerged derivation for reading | `parse --trace` |

## WASM / JS (`pg-wasm`)

`PanGlossGrammar` (constructor, `withoutWorkLimits`, `withWordMemCapMib`, `withDocumentStatsLimits`, the read-only `grammarId` and `configHash` getters (the `ready` values of `serve` and the C ABI), `call(requestJson)` (the service dispatcher: the ops and answers of `serve` and `hc_service_call`, one JSON response, errors as responses), `callWithCancel(requestJson, cancelView?, onPartial?)`, `withSources(sourcesJson)` (the C ABI's `sources_json`: spelling-marks documents, read by the same code), `ready()` (the `ready` record, `spellingMarks` included)) is the single-XML-grammar class. Class classification is the `classificationMatrix` and `classificationGuide` ops, and a user's words are added with the `lexicon` and `wordLists` ops (ADR 0030), all through `call`. `PgPack` (`grammarId`, `signatureState`, and others) validates a `.pgpack`'s manifest and runtime features; it opens no session.

`PanGlossSessionBuilder` and `PanGlossSession` are `pangloss serve` in a page (#917). The builder gathers `addPack(bytes, languageOverride?)` (a `.pgpack` file under `PackLimits::untrusted_wasm()`: 64 MiB in all, 48 MiB of screen layers, `DecodeLimits::for_wasm`), `addGrammarXml(xml, languageOverride?)`, `addDictionary(language, aff, dic, pgdictJson, wordList?)` (a Hunspell pack from the text of its files; the identity hash is the CLI's), `withSources(sourcesJson)`, `withTextPolicy(toml)`, `withoutWorkLimits()`, `withWordMemCapMib(mib)` and `withDocumentStatsLimits(maxBytes, maxDocs)`, and `build()` opens the session through the loaders `serve` uses, with the same start-up checks (ADR 0020 language uniqueness, conflicting embedded text policies, sources). `PanGlossSession` has `ready()`, `call(requestJson, onPartial?)`, `callWithCancel(requestJson, cancelView?, onPartial?)` and the `grammarId` and `configHash` getters; every service op the build carries goes through `pg_service::handle_framed`. A pack with a `SCRN` section screens `suggest` from its serialized `PGCL` layers (`screen-runtime`: no `foma`, no compiler; `wasm_excludes_compiler` pins it); a pack without one (no `SCRN`, e.g. a cascade build the packer refused, or `--no-screen`) answers `suggest` by parse-and-filter, and neither fails the open. The `screen` op itself stays native-only: it needs `pg-foma`'s query resolution, so the browser answers `unknown_op` for it. There is no `.fwdata` in the browser: it loads the `.pgpack` that `pangloss pack` made. `--compress` packs (gzip `RUNT` and `SCRN`) open only in a build with the `pack-gzip` feature (pure-Rust `miniz_oxide`); without it they are refused with `pack_container_invalid`. The builder's methods consume it, so a throwing `addPack`, `addGrammarXml` or `addDictionary` leaves no builder to retry with: start a new one. Builder errors are `{code, message, details}` throws with these codes: `pack_container_invalid` (the `.pgpack` container is malformed, over the untrusted limits or compressed without `pack-gzip`), `pack_incompatible_runtime_features` (the pack requires runtime features this build lacks; `details` lists both sets), `pack_payload_invalid` (the container is sound but a section's payload does not decode or does not apply, e.g. a bad `RUNT`, `TRNG` or `SCRN` payload), `invalid_dictionary` (the dictionary's `aff`, `dic`, manifest or word list was refused; `details.language`), `grammar_load_failed` (an XML grammar did not load, or a loaded grammar is not usable) and `bad_request` (no grammar, or the start-up checks of `serve` refused: ADR 0020 language clashes, conflicting text policies, sources), plus `session_limit_exceeded` (below). These are builder-only codes; `call` answers with the serve `ErrorCode`s. Input is bounded so that a host cannot make the module abort for lack of memory (an abort loses the page's whole wasm instance): a session holds at most 8 grammars (`MAX_SESSION_GRAMMARS`) and 8 dictionaries (`MAX_SESSION_DICTIONARIES`), one XML grammar is at most 32 MiB (`MAX_GRAMMAR_XML_BYTES`), one dictionary's documents at most 32 MiB (`MAX_DICTIONARY_BYTES`), the sources and text-policy documents 8 MiB each (`MAX_SESSION_DOCUMENT_BYTES`), and all inputs together 128 MiB (`MAX_SESSION_INPUT_BYTES`, pack files counted by their size before they are read); past any of them the builder throws `session_limit_exceeded` with `details.limit` and `details.got`. `build()` builds each pack's screen from its layers, so the first `suggest` does not build it inside a call that a cancel could not reach.

`callWithCancel(requestJson, cancelView?, onPartial?)`: `cancelView` is an `Int32Array`, over a `SharedArrayBuffer` when another worker sets it. The search reads `cancelView[0]` with `Atomics.load` at its own poll points, and once it is non-zero the call stops and answers `cancelled` (a `check` marks the words it had not reached `skipped`). It may be non-zero before the call. An empty view is a `bad_request` response, and a view that cannot be read counts as cancelled. With no view this is `call`. Analysis-only, on a `.pgpack` or an XML grammar (`openspec/changes/make-wasm-analysis-only`). Callers: none confirmed.

## C ABI (`pg-ffi`, `pangloss_ffi.dll`; `hc_abi_version()` = 9)

Header: `rust/crates/pg-ffi/include/pangloss.h`. Callers: none confirmed (FieldWorks and Vern are the intended hosts; a repository search of FieldWorks, Motif and Vern, 2026-12-07, found no caller of the removed functions). Level: experimental.

| Entry point | What |
|---|---|
| `hc_abi_version` | the ABI version probe |
| `hc_grammar_load`, `hc_grammar_free` | load an HC XML grammar into an owned session, free it; the grammar handle may be freed before a service opened on it, because the service shares the session |
| `hc_service_open`, `hc_service_call`, `hc_service_free` | the one way to parse (a `cancel` request sent from a second thread stops an in-flight call by id; `maxWork`, `wordTimeoutMs` and `maxMemMib` bound every op): open a service on a grammar and a `sources_json` object, `{"spellingMarks":[...]}` (ABI 6; it returns the `ready` record), send it request JSON, read response JSON; every request goes through `pg_service::handle`, so it is the `pangloss.service` contract of [serve-protocol.md](serve-protocol.md) |
| `hc_buf_free` | free any buffer the library returned |

ABI 9 removed every `hc_classification_*` call; send the `classificationMatrix` and `classificationGuide` ops. ABI 8 removed `hc_analyze_word_json` (send `parse` with `verdict`, and read `verdict`) and `hc_generate_words_json` (send `generate` with `analysis`). ABI 7 removed every `hc_lexicon_*_json` call; send the `lexicon` op, and read the classes from `inventory` (`stemClasses`). ABI 6 added the `sources_json` argument to `hc_service_open` (no second open call; a later source kind is a new member). ABI 5 removed `hc_parse_word`, `hc_parse_batch`, `hc_parse_word_opts`, `hc_parse_batch_opts` and `hc_generate_words`, and with them the binary result format and `HcStr`.

## Environment variables

About 25 `HC_*`, `PANGLOSS_*` and `PG_*` variables are read, plus `XDG_*`, `LOCALAPPDATA` and `HOME` for cache paths: for example
`HC_WORD_STATS`, `HC_FRONTIER_STATS`, `HC_ALT_YIELD`, `HC_RSL`, `HC_FST_PROFILE`, `HC_PREEXPAND_*`, `HC_*_BUDGET`,
`PANGLOSS_CORPUS_ROOT`, `PANGLOSS_CGROUP_DELEGATED_ROOT`.
All are developer knobs and none is a contract. The ones the `pangloss` binary reads are listed under `environment` in `--describe`, each with `level` and `changesResults`.
