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

All fields are required. Consumers reject unknown members, duplicate JSON properties, unknown schemas, invalid GUIDs, missing cases, and mismatched indices or words.

The row schema is [pangloss-parse-analysis.schema.json](pangloss-parse-analysis.schema.json). Duplicate properties and cross-row case alignment require validation beyond JSON Schema.

| Field | Meaning |
| --- | --- |
| `index`, `word` | Zero-based batch case and exact input text. An index identifies a request occurrence, not a FieldWorks wordform. |
| `elapsedMs` | Nonnegative elapsed parsing time for the case, identical to its TSV timing. |
| `capped` | The per-word work cap interrupted the search. |
| `timedOut` | The per-word time budget interrupted the search. |
| `invalidShape` | Input could not be segmented. Both limit flags are false and both result arrays are empty. |
| `unsegmentableAt` | Optional `{charIndex, offset}` in `word` as sent, present only when `invalidShape` is `true` and the failing position is known; absent otherwise. |
| `analyses` | Successfully projected readings, retaining multiplicity. Morph order is significant. |
| `unavailable` | One diagnostic string per reading that could not be projected authoritatively. Such a reading is not silently counted as no analysis. |

Both limit flags may be true. Findings already obtained remain in the arrays, and later cases continue independently. A consumer must display **INCOMPLETE — parsing did not finish** for each interrupted case, even if every approved expectation is already matched.

## Morph identity

Each analysis contains an ordered `morphs` array. `form` is the selected source MoForm GUID; `msa` is the source MoMorphSynAnalysis GUID; `inflType` is the optional source LexEntryInflType GUID. GUIDs are nonempty lowercase hyphenated text. Neither dense compiler ordinals nor owner identities substitute for the selected form.

This shape follows FieldWorks `ParseAnalysis` / `ParseMorph` and the morphology comparison used by `ParseAnalysis.MatchesIWfiAnalysis`: ordered Form/MSA/InflType references, with conditional `guessedString` comparison against a bundle's literal writing-system forms. Sense and word-level category are excluded. An absent inflection type means absence, never a wildcard.

Projection follows `HCParser.GetMorphs`: omit synthetic null-affixes, retain circumfix halves, suppress repeated ordinary annotations for one morpheme, and place infixes before the preceding output morph. Source metadata is preserved during `.fwdata` compilation. XML-authored IDs do not establish FieldWorks provenance, even when GUID-shaped, so direct XML inputs remain explicitly unavailable in this profile.

Runtime fabricated roots without authored Form/MSA identities are unavailable. Guessed text cannot create or replace those identities. The wire supports conditional guessed text when authoritative source references exist; it does not promise that every parser result can currently be projected.

A root the user added is not fabricated, and is projected. It has no source MoForm or MSA, so its morph is `{"form":null,"msa":null,"inflType":null,"guessedString":null,"provenance":"supplied","entry":"pgl_..."}`: `provenance` is `"supplied"` and `entry` is the added entry's `pgl_` id (the id `generate` takes as `root.entryGuid`). Both members are absent on every grammar morph, so a row of a grammar with no lexicon is byte for byte what it was. The roots come from `batch --lexicon <LexiconDocument.json>` or, in `serve`, from the session's `lexicon` op; without either, no morph carries them. With `--query-fields`, `entry` is the same `pgl_` id (the one member, not two) and the morph's `signature` is `pgl_...:-`. A reading whose supplied root cannot be told from the analysis (a compound of several supplied roots the analysis does not order) stays under `unavailable`.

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

## Result cache (opt-in)

`--result-cache <dir|auto>` replays rows instead of parsing a word again. It needs `--analyses`; `auto` is `$XDG_CACHE_HOME`, else `~/.cache`, else `%LOCALAPPDATA%`, then `pangloss/batch-results`. The whole cache directory is bounded by `--result-cache-max-mib N` (default 256 MiB): after each run the least recently used grammar directories are removed until it fits, and a run whose new rows would push its own grammar past the bound stores nothing. The key is the grammar's bytes, the crate version, the SHA-256 of the running executable and every option token except the three paths, `--threads`, `--no-flush` and the cache flags, so a rebuilt or locally modified binary starts a new key. A grammar that changes while a run is in flight stores nothing. A failed cache write warns and the outputs are still written. `.tmp` segments left by a killed run are removed after an hour.

- **Key.** SHA-256 over the grammar file's bytes, the PanGloss version and the running executable's SHA-256 (the executable hash), and every command-line option except the three paths, `--threads`, `--no-flush` and the cache flags. A new key is a miss; one changed option, one changed byte of the grammar or a new build misses every word. The grammar path and its mtime play no part.
- **Rows.** The stored TSV row (with its `elapsed_ms` as first measured) and the sidecar row, replayed with the new index. A word that appears twice is parsed once. A `timedOut` row is returned but never stored.
- **Differences from an uncached run.** No `STARTED` lines, no `LOADTIME`, no grammar load when every word hits, and `elapsedMs` is the first run's. A line `RESULTCACHE hit_rows=.. parsed_rows=..` goes to stderr.
- **Bound.** Each grammar-and-options key is a directory of segment files; after a run the least recently used key directories are removed until the cache fits, never the one just used. A run whose new rows would push its own key over the bound is not stored.
- **Refused with.** `--stats`, `--cache`, `--partials`, `--start`, `--prefilter`, `--engine`, `--cost-column`, `--phase-marks` and `--trace-*`.

## Comparison and provenance

Approved-analysis correctness is positive subset matching: every approved morphology must be found; extra parser readings do not constitute failure. Exact parser conformance instead compares the complete multiset. Neither comparison may infer complete search from the number of findings.

The TSV's legacy signature is a separate, lossy projection. Machine's conformance harness still uses that TSV; this sidecar does not imply that Machine has adopted the richer wire profile. Structured identity checks are necessary to distinguish same-owner allomorphs and inflection types that the TSV cannot distinguish.

The row does not invent source/model fingerprints. Motif retains source bytes, input words, TSV, sidecar, stderr, executable identity, and effective limits as one invocation, hashes the artifacts, and freezes approved expectations from that retained source. Consumers must retain equivalent provenance for reproducible comparisons.
