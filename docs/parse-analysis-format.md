# Ordered parse morphology

Consumers can compare each reading with a FieldWorks approved analysis using the selected source objects. Search completion is reported separately, so a partial finding never claims that parsing finished.

## Request

`pangloss batch grammar.fwdata words.txt --out out.tsv --analyses analyses.jsonl` writes the ordinary conformance TSV and an additional UTF-8 JSONL artifact from the same parser outcomes. The sidecar does not trigger another parse. Without `--analyses`, batch output is unchanged.

The sidecar cannot share a path with the grammar, word list, TSV, or statistics cache. A sidecar request with a nonzero `--start` is refused because resumption would mix evidence from different invocations. Failed or cancelled invocations may leave partial files; consumers must require successful process termination and exactly one row per requested case before accepting them.

## Row contract

Every nonblank input case receives one row, in input order, including repeated surface strings:

```json
{"schema":"pangloss.parse-analysis","schemaVersion":1,"index":0,"word":"example","elapsedMs":12,"capped":false,"timedOut":false,"invalidShape":false,"analyses":[{"morphs":[{"form":"11111111-1111-1111-1111-111111111111","msa":"22222222-2222-2222-2222-222222222222","inflType":null,"guessedString":null}]}],"unavailable":[]}
```

All fields in this example are required (serve `parse` adds two optional morph members, described under "Supplied roots"; a batch row never has them). Consumers reject unknown members, duplicate JSON properties, unknown schemas, invalid GUIDs, missing cases, and mismatched indices or words.

The row schema is [pangloss-parse-analysis.schema.json](pangloss-parse-analysis.schema.json). It describes batch rows only, which never hold a supplied root, so it keeps `form` and `msa` required GUIDs; serve answers are described by [pangloss-service.schema.json](formats/pangloss-service.schema.json). Duplicate properties and cross-row case alignment require validation beyond JSON Schema.

| Field | Meaning |
| --- | --- |
| `index`, `word` | Zero-based batch case and exact input text. An index identifies a request occurrence, not a FieldWorks wordform. |
| `elapsedMs` | Nonnegative elapsed parsing time for the case, identical to its TSV timing. |
| `capped` | The per-word work cap interrupted the search. |
| `depthCapped` | Optional, only ever `true`, and then `capped` is `true` too: a bounded affixed non-head search of a compound reached its fixed depth (depth-3 probe beyond `MAX_AFFIXES = 2`). Raising `--work-cap` does not help. Absent otherwise, including on `screened` rows (see below). |
| `timedOut` | The per-word time budget interrupted the search. |
| `invalidShape` | Input could not be segmented. Both limit flags are false and both result arrays are empty. |
| `unsegmentableAt` | Optional `{charIndex, offset}` in `word` as sent, present only when `invalidShape` is `true` and the failing position is known; absent otherwise. |
| `analyses` | Successfully projected readings, retaining multiplicity. Morph order is significant. |
| `unavailable` | One diagnostic string per reading that could not be projected authoritatively. Such a reading is not silently counted as no analysis. |
| `screened` | Optional, only ever `true`: `batch --screen-first skip` did not parse this word, because the plain screen rejected it. Its `analyses` and `unavailable` are empty, its flags false and `elapsedMs` 0. `SCREENED` covers PanGloss's finite depth-2 (`MAX_AFFIXES = 2`) affixed non-head model ([divergence 143](divergences/143-compound-non-head-before-compounding.md), [ADR 0017](adr/0017-screen-never-loses-an-hc-reading.md)), so a word whose unscreened run probes a third non-head affix (`CAP` / `depthCapped: true`) can be `screened` with `capped: false` and `depthCapped` absent without losing any reading. Absent from every parsed row and from every run without that flag ([batch-tsv.md](formats/batch-tsv.md#screen-first)). |
| `notParsed` | Optional, only ever `true`: the word is past the `batch --max-words` limit (default `1000`, or `all` with full-list flags), so it was not parsed and nothing is known about it. Its `analyses` and `unavailable` are empty, its flags false, `elapsedMs` 0 and the `--query-fields` members absent. A consumer must not count it as parsed or failed ([batch-tsv.md](formats/batch-tsv.md#word-limit)). |

Both limit flags may be true. Findings already obtained remain in the arrays, and later cases continue independently. A consumer must display **INCOMPLETE — parsing did not finish** for each interrupted case, even if every approved expectation is already matched.

## Morph identity

Each analysis contains an ordered `morphs` array. `form` is the selected source MoForm GUID; `msa` is the source MoMorphSynAnalysis GUID; `inflType` is the optional source LexEntryInflType GUID. GUIDs are nonempty lowercase hyphenated text. Neither dense compiler ordinals nor owner identities substitute for the selected form.

This shape follows FieldWorks `ParseAnalysis` / `ParseMorph` and the morphology comparison used by `ParseAnalysis.MatchesIWfiAnalysis`: ordered Form/MSA/InflType references, with conditional `guessedString` comparison against a bundle's literal writing-system forms. Sense and word-level category are excluded. An absent inflection type means absence, never a wildcard.

Projection follows `HCParser.GetMorphs`: omit synthetic null-affixes, retain circumfix halves, suppress repeated ordinary annotations for one morpheme, and place infixes before the preceding output morph. Source metadata is preserved during `.fwdata` compilation. XML-authored IDs do not establish FieldWorks provenance, even when GUID-shaped, so direct XML inputs remain explicitly unavailable in this profile.

A runtime root with no authored Form/MSA identity and no supplied entry (a guessed root whose pattern has none) is unavailable. Guessed text cannot create or replace those identities. The wire supports conditional guessed text when authoritative source references exist; it does not promise that every parser result can currently be projected.

## Splits of a listed word

A compound reading that only splits a listed entry into its parts also carries `splitOfListedEntry`, that entry's id; every other reading lacks the member. The mark means "splits a listed entry", not "harmless": a spurious split that meets the rule is marked too. The rule is in [serve-protocol.md](formats/serve-protocol.md#compound-readings-that-split-a-listed-word). It does not change `schemaVersion`, and a reader that refuses unknown members must accept this one.

## Supplied roots

After the serve op `lexicon`, `parse` with `analyses: true` projects a word built on a supplied stem. The root is one morph with no authored identity:

```json
{"form":null,"msa":null,"inflType":null,"guessedString":null,"suppliedEntry":"pgl_..."}
```

| Field | Meaning |
| --- | --- |
| `suppliedEntry` | The entry's id, the one `lexiconSearch` returns. Present only on a supplied root; `form` and `msa` are then `null`, and only then. |
| `overridesEntry` | The source LexEntry guid of the official entry a supplied override replaces. Present only on an override, and only when the grammar was compiled from a FieldWorks project; an XML id is not a source identity and is left out. |

Affixes keep their own `form` and `msa`, and morph order, circumfix halves, infix placement and repeats follow the rules above. A compound gives each of its different supplied roots its own morph; the same supplied root used twice gives one root morph, as a grammar root does. When a reading holds several supplied roots whose records cannot be paired one to one, it is listed under `unavailable` with `analysis does not say which morph is which supplied root`. `pangloss batch --lexicon <LexiconDocument.json>` reads the same document as serve `lexicon`, so its rows carry these same members; without `--lexicon`, rows never hold them.

**Older strict clients.** A reader that rejects unknown members, or requires GUID `form` and `msa`, rejects a reading of a supplied root. It meets one only if it sends `lexicon` and asks for `analyses`; before, that word answered an empty `analyses` with a diagnostic under `unavailable`.

## Morph occurrences (opt-in)

`pangloss batch ... --analyses analyses.jsonl --morph-occurrences` adds `morphOccurrences` to every reading in `analyses`, beside `morphs`. Without the flag the field is absent and rows keep their exact bytes; the flag is refused without `--analyses` and with `--partials` or a diagnostic run, and combines with `--stats`, `--morph-spans`, `--rules-fired`, `--query-fields` and `--analysis-facts`. `schemaVersion` stays 1 (the member is additive and opt-in); a consumer that rejects unknown members must accept `morphOccurrences` before it passes the flag.

Default `morphs` stays deduplicated for FieldWorks `HCParser.GetMorphs` / HermitCrab `AllomorphsInMorphOrder` parity. `morphOccurrences` preserves every distinct affix application and compound member in surface order (for example a double causative emits two entries with distinct `application` ids; a compound with a repeated affix or repeated stem emits both members in surface order), while still collapsing records that share one application (non-subsumed, same allomorph, matching `application`) and pairing the two halves of a circumfix.

Each item carries `form`, `msa`, `inflType`, `guessedString`, optional `entry` (source LexEntry GUID when present, or the `pgl_...` id for a supplied root), optional `suppliedEntry` / `overridesEntry`, optional `application` (0..254; omitted when `NO_APPLICATION = 255` or absent in legacy inputs) and optional `subsumed` (`true` only for `SubsumedChild` records taking their host's range). When `--morph-spans` is also passed, `morphSpans.morphemes[].item` continues to index the deduplicated `morphs` array, not `morphOccurrences`.

## Reading order and score (opt-in, experimental)

`pangloss batch ... --analyses analyses.jsonl --rank-readings` lists each word's readings by their word-shape probability, best first, and adds `shapeScore` to every reading the counts can score. `--training-counts <morpheme-stats.json>` names the counts (a `pangloss.morpheme-stats` 2 document from `pangloss morpheme-stats`, made from this grammar) and implies `--rank-readings`. Without `--training-counts`, the grammar must be a `.pgpack` that carries a `TRNG` section (`pangloss pack --training-counts`); `batch` and `parse` read a `.pgpack` grammar when asked to rank. `--rank-readings` with neither source is refused (`bad_request`), as is a counts file made from another grammar: a run never falls back to unranked output.

- **Same readings.** Ranking changes only the order and adds `shapeScore`; the set of readings is the one an unranked run writes. `shapeScore` is `Shape::reading_probability` of the reading's roots and affixes under the counts, a number in [0, 1] (a very long affix chain can underflow to `0`). Equal scores keep their unranked relative order, so the order is deterministic.
- **Unscored readings.** A guessed reading, or one that names a morpheme the counts do not have, has no `shapeScore` and is listed after every scored reading in its unranked order.
- **Default bytes.** Without either flag the rows, the batch TSV and `parse` output keep their exact bytes. The TSV never changes with ranking: its signature is order-independent.
- **Refused with.** `--rank-readings` and `--training-counts` need `--analyses` on `batch`, and are refused with `--translate`, `--lexicon`, `--partials`, `--without` and a diagnostic run (`parse` also refuses `--trace`, `--rule-costs` and a rejection trace). A counts file that is also `--out` or `--analyses` is refused.
- **Result cache.** `--rank-readings` is an option token in the key. `--training-counts` enters the key as the SHA-256 of the file's bytes, not its path, so ranked and unranked runs, and runs with different counts, never share rows. A `.pgpack` grammar's `TRNG` is part of the grammar bytes the key covers.
- **`parse`.** `pangloss parse <grammar> <word> --rank-readings` prints one `reading:<TAB><shapeScore or -><TAB><gloss>` line per reading after the `word<TAB>signature` line, best first, and orders `--gloss` lines the same way.

`schemaVersion` stays 1 (the member is additive and opt-in); a consumer that rejects unknown members must accept `shapeScore` before it passes the flag.

## Morph spans (opt-in)

`pangloss batch ... --analyses analyses.jsonl --morph-spans` adds `morphSpans` to every reading in `analyses`, beside `morphs`. Without the flag the field is absent and rows are unchanged; the flag is refused without `--analyses` and with `--stats`, `--partials`, `--engine fst`, `--prefilter` or a diagnostic run. A consumer that rejects unknown members must accept `morphSpans` before it passes the flag.

```json
{"morphs":[...],"morphSpans":{"surface":"mentanukam","segmentCount":10,"morphemes":[{"item":0,"spans":[{"segments":[0,3],"offsets":[0,3],"text":"men"}],"reason":null,"rule":null}],"unattributed":[]}}
```

The spans come from the synthesized word that verified the reading, through the same function as `serve generate` (`morphSpans` in `docs/formats/serve-protocol.md`, "Morpheme spans"), so shape, units and reasons are the same.

| Field | Meaning |
| --- | --- |
| `surface` | The surface in NFD and lower case, which can differ from `word`; `offsets` index it. Read `text` and do not slice `word`. |
| `segmentCount` | Segments of the surface, as `match` counts them. |
| `morphemes` | One entry per element of the reading's `morphs`, in order; `item` is that index. |
| `morphemes[].spans` | Runs `{segments, offsets, text, wordRange}`: half-open segment indexes, half-open UTF-8 byte offsets into `surface`, `surface[offsets]`, and `wordRange`, the half-open UTF-16 range of the request's `word` as sent (`null` when `surface` is not its NFD lowercase). An infix or circumfix gives several runs; an empty list means no segment is left. `null` when no sound span exists. |
| `morphemes[].reason`, `rule` | Set exactly when `spans` is `null`: `span_lost_by_rule` (with `rule`), `span_unknown_truncation`, `span_ambiguous_copy`, `nested_morph`, `compound_unsupported`, `repeated_morpheme`, `morph_not_recorded`, `segments_not_aligned`. |
| `unattributed` | Runs `{segments, offsets, text, wordRange, reason, rule}` no morph claims (`inserted_by_rule` for epenthesis, `no_morph_owner`, `unrequested_morpheme`, or the reason of a null morph whose segments are in doubt). With the morph runs they tile `[0, segmentCount)`. |
| `text` | `null` when `offsets` is `null`. |

`morphSpans` is `null` for a reading with no span answer. A wrong span is worse than none, so a null is always preferred to a guess:

- The two halves of a circumfix (one morpheme, two projected morphs with the same morpheme id) each get their own run, e.g. `kabutangan` is `ka|butang|an`.
- `repeated_morpheme` applies only where the records cannot be told apart: a morpheme the reading applied more than twice, or a morph whose records belong to another morpheme. A morpheme applied twice with one form is folded into one morph in `morphs`, and its span is the union of its runs.
- A null affix FieldWorks omits from `morphs` has no item; any segment it owns is `unrequested_morpheme`.
- A word with a truncation, an ambiguous reduplication copy or a compound has every morph null with the reason above.
- Readings under `unavailable` have no spans.

## Rules fired (opt-in)

`pangloss batch ... --analyses analyses.jsonl --rules-fired` adds `rulesFired` to every reading in `analyses`, beside `morphs`: the rules the reading's derivation applied, in the order HermitCrab's synthesis applied them, and the template slot each affix filled. Without the flag the field is absent and rows keep their exact bytes; the flag is refused without `--analyses` and with `--partials`, `--engine fst`, `--prefilter` or a diagnostic run, and it combines with `--stats` (the stats cache content is unchanged, as Motif runs both in one pass). `schemaVersion` stays 1 (the member is additive and opt-in); a consumer that rejects unknown members must accept `rulesFired` before it passes the flag. It combines with `--morph-spans` and `--query-fields`. Asking for it changes no reading, no reading order and no work counter.

```json
{"morphs":[...],"rulesFired":[{"kind":"affixProcess","key":"<msa guid>","quality":"authored","template":"<template guid>","slot":"<slot guid>","slotIndex":0},{"kind":"phonological","key":"<rule guid>","quality":"authored","template":null,"slot":null,"slotIndex":null}]}
```

| Field | Meaning |
| --- | --- |
| `kind` | `affixProcess`, `realizational`, `compound` or `phonological` (a rewrite or a metathesis rule). |
| `key` | The rule's identity, the same key `--trace-details` and `stats` give that rule: the rule's morpheme key (the MSA guid for an affix) or compound rule id, and the phonological rule's id. |
| `quality` | `authored` when `key` is a source id, `structural` when the compiled grammar had none and the key is built from the rule's position (valid only within that compiled grammar), or when two rules shared a key and were told apart by position. |
| `template`, `slot` | The affix template and slot the rule filled: the source `MoInflAffixTemplate` and `MoInflAffixSlot` guids. `null` for a rule applied outside a template, and for a template or slot the grammar has no source id for (an XML grammar). |
| `slotIndex` | Zero-based position of that slot in the template's compiled slot list (suffix slots innermost first, then prefix slots outermost last), `null` outside a template. |

Order is firing order, not morph order: within a stratum the morphological rules, then the phonological rules that changed the shape, then the next stratum. A phonological rule appears when it changed the word, once per application; a rule that was tried and left the word alone does not appear. A rule appears once per time it applied, so an affix applied twice is listed twice. The array is empty for a reading with no rule application. Rules inside a compound's non-head are not re-derived by HermitCrab's synthesis and are not listed; the compound rule itself is. A reading in `unavailable` has no entry.

## Query fields (opt-in)

`pangloss batch ... --analyses analyses.jsonl --query-fields` adds members for corpus queries. Without the flag they are absent and rows keep their exact bytes; the flag is refused without `--analyses` and with `--engine fst`. A consumer that rejects unknown members must accept them before it passes the flag. They combine with `--morph-spans`.

```json
{"schema":"pangloss.parse-analysis","schemaVersion":1,"index":0,"word":"kad","elapsedMs":3,"capped":false,"timedOut":false,"invalidShape":false,"analyses":[{"morphs":[{"form":"...","msa":"...","inflType":null,"guessedString":null,"entry":"<entry guid>","signature":"<entry guid>:<msa guid>"}],"signature":"<entry guid>:<msa guid>"}],"unavailable":[],"readingCount":1,"failure":null}
```

| Field | Meaning |
| --- | --- |
| `readingCount` | Row. `analyses` plus `unavailable`: every reading the parser returned, projected or not. |
| `failure` | Row. `null` when `readingCount` is above 0; otherwise `{status, workSteps, workCap}` for a word with no reading. |
| `failure.status` | `noParse` (the search finished inside its budget and found nothing; the TSV says `ok` with signature `-`), `workCap` (stopped at `--work-cap`), `captureCap` (stopped at `--capture-cap-mib`), `memoryCap` (stopped at `--word-mem-cap-mib`), `timeout` (`--word-timeout-ms`), `invalidShape` (the word did not segment). Checked in the order `invalidShape`, `timeout`, `memoryCap`, `captureCap`, `workCap`, `noParse`. A capped or timed-out word that still has a reading has `failure: null`; read `capped` and `timedOut`. |
| `failure.workSteps`, `workCap` | Work steps spent, and the cap in force (`null` when unbounded). `workSteps` is `null` for `timeout`, which depends on the clock. |
| `morphs[].entry` | The source LexEntry guid of the morph's lexical entry, `null` for a morph with no lexical entry. For a variant, `entry` is the variant's own entry, while `msa` belongs to the main entry, which is also a dependency of the reading: a consumer that retires or edits the main entry must treat variant readings as depending on it. |
| `morphs[].signature` | `entry:msa`, or `entry:msa:inflType` for a variant-specific morph; `-` stands for a missing entry. |
| `signature` | Reading. The morph signatures joined by `+`, in morph order. |

**Stable.** A signature is built only from source guids, never from compiler ordinals, spelling, `form` or search order. It is therefore identical across re-runs, thread counts, work caps and any grammar edit that does not delete or re-create that entry or MSA object. The `form` guid is deliberately left out, so two allomorphs of one entry give one signature, and an entry whose form is edited keeps its signature. A reading's signature depends on morph order, which is significant. Two readings with the same signature are duplicates for counting. A guessed morph carries the entry and MSA of the lexical pattern that guessed it.

## Analysis facts (opt-in, experimental)

**Experimental.** `--analysis-facts`, the `facts` member, and `inventory`'s `includeRootClasses` and `rootClasses` may change until the schema for the morpheme-syntax model is locked (#1545). The rest of this document keeps its status.

`pangloss batch ... --analyses analyses.jsonl --analysis-facts` adds a `facts` member to every reading in `analyses`, beside `morphs`. Without the flag the member is absent and rows keep their exact bytes; the flag is refused without `--analyses` and with `--partials` or a diagnostic run. `schemaVersion` stays 1 (the member is additive and opt-in); a consumer that rejects unknown members must accept `facts` before it passes the flag. It combines with `--query-fields`, `--morph-spans` and `--rules-fired`, and changes no reading, no reading order and no other member. It is separate from `--query-fields`, which is frozen.

```json
{"morphs":[...],"facts":{"pos":{"id":"<pos id>","label":"Noun"},"features":[{"feature":"<feature id>","featureLabel":"Number","value":"<value id>","valueLabel":"plural"}],"morphs":[{"role":"root","class":"sig_<64 hex>"},{"role":"affix"}]}}
```

| Field | Meaning |
| --- | --- |
| `pos` | The word's part of speech after every derivation, as `{id, label}` with the authored ids; it differs from the root's when a derivational affix changed it. `null` when the analysis names none. |
| `features` | The word's morphosyntactic features (the analysis's `syn_fs`) as flat pairs `{feature, featureLabel, value, valueLabel}`, the part of speech left out, sorted by feature id then value id. A multi-valued feature gives one pair per value. The grammar's head container is not part of a path (a foot feature keeps `__foot__/`). A nested (complex) feature's `feature` and `featureLabel` are the path of ids and of labels joined by `/`. |
| `morphs` | One entry per element of the reading's `morphs`, in order. |
| `morphs[].role` | `root` for a morph taken from the stem lexicon (including a clitic or particle loaded as a stem), `affix` for a morph a rule applied. An affix has a FieldWorks lexical entry too (`--query-fields` reports it as `morphs[].entry`), so `role` does not say whether a morph has an `entry`. |
| `morphs[].class` | A root only. The `sig_...` id of the root's identity class: its entry's part of speech, syntactic features and MPR features, computed as `inventory` computes a class. Every id is listed by serve op `inventory` in `stemClasses` (a class an added stem can be stored in) or, when no added stem can use it (the classes of bound roots, partial entries and the like), in `rootClasses`, which the request opts into with `includeRootClasses`. `null` when the root has no class; `classAbsent` then says why. |
| `morphs[].classAbsent` | `guessed` (a root fabricated from a lexical pattern) or `noPartOfSpeech` (the entry names no single part of speech). |

### Class ids

- **What goes in.** `sig_` plus the SHA-256 of the root entry's part-of-speech id, its syntactic features (feature and value ids, nesting kept) and its MPR feature ids (inflection class, exception features, inflection type), each list sorted by id. No label, spelling, gloss or compiler ordinal goes in, and the encoding carries no version number.
- **What changes it.** Changing the entry's part of speech, the features or exception features of its MSA, or its inflection class; when the MSA names no inflection class, changing the default class its part of speech (or an ancestor of it) gives; and, for a variant, changing its inflection types or their inflection features. Renaming any of these, or editing spellings, glosses or allomorphs, does not.
- **Variants.** A variant of an entry with an inflection type has its own class: the main entry's MSA plus the type's features and the type itself. A variant with no inflection type has the main entry's class. `facts` does not say that a root is a variant.
- **Comparing.** Compare ids only within one grammar. A sidecar row carries nothing that identifies its grammar (`serve` answers carry `grammarId`; batch rows do not), so record which grammar file a sidecar was parsed from and ask `inventory` of a session on that same file.
- **Unknown id.** An id that `inventory` (with `includeRootClasses`) does not list means the sidecar and the inventory come from different grammar revisions or PanGloss releases: reload the inventory, or parse again. It never means the root has no class; that is `class: null`.
- **Open for the schema lock.** A guessed root has `class: null` even when its lexical pattern names a part of speech.

## Word translation (opt-in, experimental)

`pangloss batch ... --analyses analyses.jsonl --translate[=explain|ir]` adds a `translation` member to each parsed row in `analyses.jsonl`, matching `TranslationAnswer` from `serve parse` ([pangloss-service.schema.json](formats/pangloss-service.schema.json)). Without `--translate`, the member is absent and rows keep their exact bytes. It is refused without `--analyses` and with a diagnostic run (`--trace-rejections`). Screened rows (`--screen-first skip`) and past-limit rows (`--max-words`) omit `translation`.

- `--translate` emits basic readings; `--translate=explain` adds per-piece provenance and tie diagnostics; `--translate=ir` emits native-only `SemOp` IR (`irSchemaVersion`, `translationRevision`, `irReadings`).
- `--name` (requires `--translate`) returns the surface form unchanged with `source: "name"` for unparsed rows whose parse finished (`status: "ok"`), never masking `partial` or `unavailable` answers.
- `--include-wfi-glosses` (requires `--translate`) includes opted-in human-approved FieldWorks `WfiGloss` entries ahead of entry, composed, and literal readings (also respected with `--without`).
- When `--lexicon` is also passed, the document's `glossLanguage` is forwarded so English glosses on supplied roots participate in translation identically to `serve`.
- When `--translate` is enabled, occurrence projection is checked even without `--morph-occurrences` so readings that fail occurrence projection move to `unavailable` and `translation.readings[].analyses` / `leftOut[].analysis` stay aligned with `row.analyses`.

## Result cache (opt-in)

`--result-cache <dir|auto>` replays rows instead of parsing a word again. It needs `--analyses`; `auto` is `$XDG_CACHE_HOME`, else `~/.cache`, else `%LOCALAPPDATA%`, then `pangloss/batch-results`. The whole cache directory is bounded by `--result-cache-max-mib N` (default 256 MiB): after each run the least recently used grammar directories are removed until it fits, and a run whose new rows would push its own grammar past the bound stores nothing. The key is the grammar's bytes, the crate version, the SHA-256 of the running executable and every option token except the three paths, `--threads`, `--no-flush` and the cache flags, so a rebuilt or locally modified binary starts a new key. A grammar that changes while a run is in flight stores nothing. A failed cache write warns and the outputs are still written. `.tmp` segments left by a killed run are removed after an hour.

- **Key.** SHA-256 over the grammar file's bytes, the PanGloss version and the running executable's SHA-256 (the executable hash), and every command-line option except the three paths, `--threads`, `--no-flush` and the cache flags. A new key is a miss; one changed option, one changed byte of the grammar or a new build misses every word. The grammar path and its mtime play no part.
- **Rows.** The stored TSV row (with its `elapsed_ms` as first measured) and the sidecar row, replayed with the new index. A word that appears twice is parsed once. A `timedOut` row is returned but never stored.
- **Differences from an uncached run.** No `STARTED` lines, no `LOADTIME`, no grammar load when every word hits, and `elapsedMs` is the first run's. A line `RESULTCACHE hit_rows=.. parsed_rows=..` goes to stderr.
- **Bound.** Each grammar-and-options key is a directory of segment files; after a run the least recently used key directories are removed until the cache fits, never the one just used. A run whose new rows would push its own key over the bound is not stored.
- **Refused with.** `--stats`, `--cache`, `--partials`, `--start`, `--prefilter`, `--engine`, `--cost-column` and `--trace-*`.

## Comparison and provenance

Approved-analysis correctness is positive subset matching: every approved morphology must be found; extra parser readings do not constitute failure. Exact parser conformance instead compares the complete multiset. Neither comparison may infer complete search from the number of findings.

The TSV's legacy signature is a separate, lossy projection. Machine's conformance harness still uses that TSV; this sidecar does not imply that Machine has adopted the richer wire profile. Structured identity checks are necessary to distinguish same-owner allomorphs and inflection types that the TSV cannot distinguish.

The row does not invent source/model fingerprints. Motif retains source bytes, input words, TSV, sidecar, stderr, executable identity, and effective limits as one invocation, hashes the artifacts, and freezes approved expectations from that retained source. Consumers must retain equivalent provenance for reproducible comparisons.
