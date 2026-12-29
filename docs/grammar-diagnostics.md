# Grammar diagnostics

`pangloss grammar-health <grammar> [--out <out.json>] [--fw-project <project>] [--log-guids]
[--stored-analyses bounded|all|off] [--shadowed [--include-selectable]] [--snapshot-out <snapshot.json>]
[--facts-out <facts.sqlite> --facts-context <context.json> [--facts-light]]` reports problems in a grammar that its author should fix in
FieldWorks. This document explains how each
diagnostic's level is chosen and what the report looks like. For every code, with its level and
fix, see the generated [grammar-diagnostics-reference.md](grammar-diagnostics-reference.md).

The diagnostics come from grammar checks, import findings, and optional FST inspection:

- **Checks** (`hc-*` codes) inspect the compiled grammar. They are ported from HermitCrab's
  `GrammarHealthChecker` (sillsdev/machine PR 475). The one change is that C#'s single
  `hc-partial-morpheme` is split into one code per reason.
- **Import codes** (`fwdata.*`, `grammar.*`, `conversion.*`, and so on) are raised while a FieldWorks
  project is converted into a grammar.

For a FieldWorks project, grammar health also compares the project's stored analyses with
PanGloss's own analyses; see [Stored-analysis comparison](#stored-analysis-comparison).

Reporting never changes a parse. These levels describe the existing importer and compiler outcomes;
consult each code's explanation for whether a restriction, alternative, or whole item was omitted.

## Levels

| Level | Meaning | Exit status |
|---|---|---|
| `error` | Known bad. The grammar is looser, ambiguous, or missing a morpheme. | Any error makes the command exit non-zero. |
| `warning` | A source condition or parser limitation needs review; the effect depends on the code. | Exit 0. |
| `info` | An expected omission or compaction; no change is needed if the item is intentionally unused. | Exit 0. |

## Why a diagnostic is an error

A diagnostic is an error when it falls into one of three classes. Each is worse than a warning
because the grammar no longer means what its author wrote, and nothing downstream can tell.

### 1. A restriction is dropped

The item still loads, but part of what limits where it applies is missing, so it applies in more
places than intended. The parser then explores more paths and returns extra or wrong analyses. This
is why partial morphemes are errors. A stem with no category, an inflectional affix with no template
slot, or an unclassified affix has incomplete restrictions. The missing-slot affix can survive as a partial rule; it is not universally absent. A partial morpheme can make parsing
far slower for every word, not just the words that use it.

The same harm comes from:

- an invalid environment that is ignored as a restriction. A missing environment can instead stop import, and an environment-build failure can skip an alternative. Consult the per-code explanation for the actual outcome.
- an exception feature, inflection class, stem name or entry inflection type on an analysis or
  allomorph that does not resolve. That restriction is omitted.
- a phoneme feature value that does not resolve or is not supported. The phoneme loses that feature,
  so natural classes and rules match it wrongly.
- a natural-class feature constraint that does not resolve or is not supported. The class matches
  more segments than defined.
- a compound rule's side category or exception feature that does not resolve.
- a phonological rule's feature constraint or rule feature that does not resolve.
- a character inferred as a segment with empty features while feature rules exist.

### 2. Two items become indistinguishable

- **Representation collisions** (`grammar.phoneme.nfd-collision`, `grammar.boundary.nfd-collision`):
  two phonemes or boundary markers normalize to the same written form, so one is skipped or the two
  are confused.
- **Duplicate feature bundles** (`hc-duplicate-feature-bundle`): two segments have identical feature
  values. Lookup by features cannot tell them apart, and a rule that rewrites features can output
  either one, which gives wrong or duplicated analyses. The check only fires when the grammar has a
  phonological feature system; with none, every bundle is empty and nothing is reported.

### 3. A whole morpheme is lost

`fwdata.no-usable-allomorphs`, `grammar.msa.no-allomorphs`, `grammar.msa.no-rule-form-allomorphs` and
`grammar.circumfix.missing-half` mean an entry, analysis or circumfix has nothing left to load. Every
word that needs it fails to parse. This class loses parses rather than slowing parsing down, but it is
equally known bad.

## Why other diagnostics are not errors

- **One alternative is lost, others survive.** For example, one allomorph is unsegmentable but its
  siblings load. That is a warning: the morpheme still parses. It becomes an error once no allomorph
  survives (class 3).
- **Unsupported or approximated.** A missing morpheme-boundary marker can fall back to a null boundary. Each code explains its particular outcome.
- **Unused or compacted.** An affix that is never reachable, an ad hoc rule that is never used, or a
  natural class nothing refers to: info.
- **Blocks compilation already.** Invalid source, duplicate or missing GUIDs, and an unresolved ad hoc
  prohibition on an active rule stop compilation under the default policy. They retain warning level; promoting them is unnecessary.

Some codes stay warnings until they are split or verified:

- `grammar.stem-name.empty-regions` and `grammar.stem-name.build-failed` loosen an analysis only when
  an analysis refers to that stem name. The level is fixed per code, so promoting them would also flag
  unused stem names.
- `fwdata.missing-required-field` and `fwdata.unrecognized-enum-value` behave differently at different
  sites. An unknown adjacency value defaults to "anywhere" (a dropped restriction), but an unknown
  rule direction defaults to left-to-right (an approximation). Each needs splitting into two codes
  before either half can be an error.
- `hc-undeclared-segment` stays a warning until the parser's behaviour on an undeclared segment is
  verified.

## The “blocks FST” label

`blocks_fst` advises independently of `level`. A finding receives this label only when the
converted Grammar still contains a construct without proven FST support. Both engines consume
that same Grammar: a dropped item, unresolved source reference, collision or import approximation
does not itself require an extra FST capability. A dropped circumfix half is therefore unlabelled.
Errors and warnings alone do not define FST admission.

Five existing codes carry the label: the four partial-morpheme codes and `hc-undeclared-segment`.
Their levels are unchanged. The retained construct and why it blocks FST publication are recorded
in `fst_reason`, also shown on each diagnostic page. The FST-only findings currently emitted are
`fst.pattern-root-shape`, `fst.circumfix-no-route`, `fst.reduplication-no-route`,
`fst.process-not-emittable` and `fst.shape-not-in-surface-table`. The last yields to an existing
undeclared-segment finding for the same item. An unbounded affix spelling set is
`fst.process-not-emittable`, because its output has no complete emission route; it is not a
missing surface-table spelling. Remedies live on these pages, alongside the rest
of grammar-health advice; compiler reports provide an aggregate count.

Alpha environments are deliberately unlabelled: proposals may overgenerate and HermitCrab
confirmation enforces the bindings. The temporary compiler refusal stays until #177 fixes
construction containment. Quantifiers, simultaneous and right-to-left rewrites, and
metathesis do not acquire blanket labels when the current backend has a proposal route. A
construction work, byte or depth budget is a compiler/containment finding, not a grammar-author
finding. A finished grammar may legitimately need those constructs.

The five labels are reported; `fst_checked` is always false because the FST inspection (`--fst`) was removed (ADR 0026).
No labelled finding is not an admission answer.
A labelled grammar can still be measured under containment; the labels prevent publication,
not a contained construction attempt. The compiler's PGF0018 aggregate consumes grammar-health's
labels after completion, replacing the separate PGF0016 partial-morpheme detector.

## Stored-analysis comparison

The checks that do not parse always run to completion and are always written. The stored-analysis
comparison does parse: it analyzes each FieldWorks wordform that has a stored analysis and reports
`grammar.stored-analysis.no-longer-parses` for a stored analysis PanGloss no longer produces, and
`grammar.stored-analysis.extra-reading` for a parsed Reading no stored analysis matches.
Parsing a project's wordforms can take minutes, so `--stored-analyses` selects how much of it runs:

| Value | Effect |
|---|---|
| `bounded` (default) | Compare wordforms in sorted order until 32,000,000 parse work units are spent (about nine CPU-seconds), then stop. |
| `all` | Compare every wordform. Each wordform is still bounded by the per-word analysis cap. |
| `off` | Skip the comparison; only the checks that do not parse run. |

The comparison never aborts the report and never drops a wordform silently:

- A wordform whose analysis reaches the per-word cap (10,000,000 work steps) gets one `grammar.stored-analysis.incomplete` warning per stored analysis, naming the
  wordform and the cap. The other wordforms are still compared.
- When the `bounded` budget is spent, one `grammar.stored-analysis.budget-reached` info finding
  names the first wordform not compared and how many wordforms and stored analyses remain.

Both limits count deterministic parse work, never time. The default report is therefore the same
on every machine and at every thread count. Neither finding is an error, so neither changes the exit
status. Both codes are retained in schema version 5.

### Extra Readings and the per-word outcome

Beside the missing-Reading finding, the comparison reports the other direction. A Reading PanGloss
parses that none of the wordform's approved analyses matches becomes one
`grammar.stored-analysis.extra-reading` info finding, naming the wordform and the Reading's morphs.
Matching uses the same key as the missing check (allomorph, representative MSA and inflection
type, in order). Readings that share a key count once, because FieldWorks merges equal bundles, so
a key is extra only when no approved analysis has it: two parses with one key against one approved
analysis with that key give no extra, and against none give one.
Guessed roots are never extras, and a Reading with no complete key is not compared. An extra is a
fact, not an error: the approved set may be incomplete, the grammar may overgenerate, or a recorded
Rust-versus-C# parser divergence may let PanGloss parse a word hc.dll does not (for example the
metathesis entries 132 and 133 in `docs/divergences`). It is reported anyway; nothing here
matches a finding to the divergence ledger. A wordform whose comparison is `incomplete` reports no
extras.

The JSON report also carries `stored_analysis_words`, one row per compared wordform in wordform
order, present only when at least one wordform was compared:

```json
{ "wordform": "kat", "wordform_guid": "e0000000-0000-0000-0000-000000000000",
  "outcome": "extra", "approved": 1, "matched": 1, "missing": 0, "extra": 1 }
```

| `outcome` | Meaning |
|---|---|
| `same` | Every approved analysis parses and PanGloss parses nothing else. |
| `missing` | At least one approved analysis no longer parses; no extra Reading. |
| `extra` | Every approved analysis parses, and PanGloss parses at least one more. |
| `missing_and_extra` | Both. |
| `incomplete` | The wordform hit the work cap or time limit; the counts are 0. |

These are #399's outcomes `same`, `missing` and `extra`. Its fourth, the same morphemes with
different cuts, is not reported yet: it needs sound surface spans on the stored side. The key and
the existing findings are unchanged. The addition is a new finding code and a new top-level key, so
schema version 5 stays.

## Shadowed alternates

`--shadowed` adds the shadowed-alternates report under `shadowed_alternates`.
It is off by default, needs no parse, and changes no other finding.

- Each proven `shadowed` alternate (an earlier alternate of the same entry or affix is eligible wherever
  this one is, so no word can select it) becomes one `grammar.allomorph.shadowed` warning naming the
  alternate, the alternate that covers it and its `removableGuids`.
- The whole report, including `maybe_shadowed` rows, the blocking alternates and `deadContinuations`,
  is written to the JSON under the top-level key `shadowed_alternates`, with the serve op's fields.
  `--include-selectable` also lists the `selectable` rows, as the op's `includeSelectable` does.
- Act only on `removableGuids`. Never remove another GUID from `sourceAllomorphGuids`. `proven`
  verdicts are not yet replayed against C# HermitCrab.

```
pangloss grammar-health project.fwdata --out report.json --shadowed
```

## The deletion filter

`pangloss grammar-health` and `pangloss batch --diagnostics-out` report `grammar.rule.deletion-tail-filter` (info)
for a grammar with a phonological rule that deletes. It names the rules whose deletion PanGloss undoes only where the deleted segment can
have stood, or the one rule that keeps the whole grammar out. Where several rules do, or the grammar has phonological features,
nothing is reported. The filter keeps every reading that undoing the deletion everywhere finds
([the argument](research/optimization/deletion-tail-filter.md)). It can find readings that the grammar generates and that undoing the
deletion everywhere misses ([divergence](divergences/gh-1556-deletion-filter-finds-more.md)).

It acts on a grammar only if all of these hold, read from the grammar at load:

- the grammar has no phonological features, no metathesis rule, and one character table for all strata;
- every rewrite rule is of one of three kinds: it changes one segment, into any number of segments, by any number of subrules; it
  joins several segments into one, and two places where its target stands cannot share a segment; or it inserts one segment at every
  place at once;
- every affix, prefix, suffix or circumfix, leaves the base as one unchanged piece, and every compound sets its two members side by
  side unchanged. Infixes, copied bases and changed bases fail this, because the filter does not follow them;
- no root is a pattern;
- no rule turns another segment into a filtered one, or into a segment that a rule deletes with nothing required around it, and no
  rule reads its environment across a repeated part that can hold segments the rule changes;
- no rule changes places that can undo what each other needs:
  - a simultaneous rule that keeps the number of segments, or deletes one, fails this where two of its places each stand in the
    other's environment and both environments can be left unmatched, by each other or by a third place;
  - any other rule that changes the number of segments fails it where changing one place leaves another's environment unmatched.
    If it goes left to right or right to left, only a later place can do that to an earlier one;
  - a rule that inserts segments fails it where two places of one subrule each stand inside the other's environment, or where a
    place of a later subrule stands inside the environment of an earlier subrule.

  This check ignores parts of speech and inflection classes, and ignores the order of subrules except for insertions, so it can
  name a rule that never does this. It also names any such rule it cannot check.

A single deletion is undone everywhere, while others are limited, if it takes several segments, is undone jointly with others, or
takes a segment that a root or prefix holds or that a rule inserts or makes from something they hold.

Where the filter acts, PanGloss also keeps one restored-segment node in each gap between sounds, holding the set of
sounds any deletion rule can put there, in place of one node for each rule. It then skips HermitCrab's pruning of
redundant restorations, which the one node makes unnecessary. A grammar the filter does not act on is parsed as if
neither change existed.

A grammar with a rule failing the last three conditions has the filter off altogether.

A supplied root that holds such a segment turns the filter off for that session; the diagnostic describes the grammar without supplied roots.

## Loose deletion rules

Every `pangloss grammar-health` run reports `grammar.rule.loose-deletion` (a warning) for a phonological
rule that deletes a segment and does not say which one. The rule must have a one-node input that is a
natural class with at least two segments (a segment list or a feature class), an empty right-hand side,
and a left or right neighbour that is a natural class admitting every segment of the input class (the
same class or a wider one). It does not fire when an alpha variable is shared by the input and that
neighbour, when the input is a single segment or a one-member class, or when the neighbour is narrower
or disjoint. Such a rule deletes any member after (or before) any member, not only an identical one, and
analysis restores a member at every such position. One finding per rule and side. The new code adds no
field, so schema version 6 stays.

## Report format

### JSON (`pangloss.grammar-health`, schemaVersion 6)

Written to `--out <path>`, or to stdout when `--out` is absent. Version 5 added FST labels and their retained-construct reasons to diagnostic and summary rows, plus explicit FST-inspection status. It retains version 4's owned advice and navigation. Consumers must explicitly support the schema version; PanGloss's reader rejects other versions and inconsistent counts or navigation. The current producer writes `locale: en`. Readers preserve the producing tag's text and nonblank locale rather than comparing wording with their own catalog.

Illustrative excerpt (background text is abbreviated):

```json
{
  "schema": "pangloss.grammar-health",
  "schemaVersion": 6,
  "fst_checked": false,
  "fst_check_error": null,
  "locale": "en",
  "fieldworks_project": { "name": "fixture", "source": "fwdata_path" },
  "summary": [
    { "code": "grammar.msa.no-allomorphs", "group_name": "No usable entry allomorphs",
      "level": "error", "count": 1, "blocks_fst": false, "fst_reason": null }
  ],
  "diagnostics": [
    {
      "level": "error",
      "code": "grammar.msa.no-allomorphs",
      "blocks_fst": false,
      "fst_reason": null,
      "group_name": "No usable entry allomorphs",
      "title": "No usable entry allomorphs",
      "origin": "import",
      "scope": "object",
      "explanation": "The lexical entry has no allomorph available to this analysis.",
      "help_path": "docs/diagnostics/grammar.msa.no-allomorphs.md",
      "help_body": "Check the entry and its stem or affix forms in Lexicon > Lexicon Edit.",
      "fieldworks_places": [{ "tool": "lexiconEdit", "field": "Lexeme Form" },
                            { "tool": "lexiconEdit", "field": "Allomorphs" }],
      "description": "Lexical entry 'kat' has no usable allomorphs.",
      "guidance": "In Lexicon > Lexicon Edit, inspect Lexeme Form, Allomorphs and Morph Type. Resolve the specific allomorph loading findings before adding a new form.",
      "subjects": [
        {
          "kind": "LexEntry",
          "status": "object",
          "field": "Allomorphs",
          "source_class": "LexEntry",
          "title": "kat",
          "subtitle": null,
          "guid": "00000000-0000-0000-0000-000000000030",
          "internal_id": null,
          "fieldworks": {
            "status": "available",
            "guid": "00000000-0000-0000-0000-000000000030",
            "tool": "lexiconEdit",
            "url": "silfw://localhost/link?database%3Dfixture%26tool%3DlexiconEdit%26guid%3D00000000-0000-0000-0000-000000000030%26tag%3D"
          }
        }
      ]
    }
  ]
}
```

| Field | Meaning |
|---|---|
| `fieldworks_project.name` | Project used to build FieldWorks links: `--fw-project`, or the stem of a `.fwdata` path. `source` is `argument` or `fwdata_path`, or null when neither applies. |
| `summary` | One row per code, with its count. |
| `blocks_fst` | Boolean label independent of level. Motif may render it as a “blocks FST” chip; use this field rather than a consumer-owned code list. |
| `fst_reason` | Why the unsupported construct is still present in the converted Grammar; null for unlabelled findings. Also present on summary rows. |
| `fst_checked` | Report-level boolean: optional FST inspection finished. False without `--fst` and on incomplete inspection. |
| `fst_check_error` | Report-level reason an attempted FST inspection could not complete; null when not requested or complete. |
| `level` | `error`, `warning` or `info`. |
| `code` | Stable identifier. Filter, suppress and test on this, never on `description`. |
| `group_name` | Short, stable human label for the code. |
| `origin` | `check` for grammar and FST checks, `import` for conversion codes. |
| `description` | Human-readable message naming the item. Wording may change. |
| `locale` | Language of the producer-owned text; the current catalog is `en`, and readers preserve other locales. |
| `title` | Per-code title, also supplied as `group_name` for existing consumers. |
| `explanation` | PanGloss-owned account of the code's actual behavior; null only for an unregistered code. |
| `guidance` | PanGloss-owned next step naming a verified FieldWorks tool/field, or explicitly explaining why no verified correction exists. Null for an unregistered code. |
| `help_path` | Stable repository-relative per-code Markdown page; null for an unregistered code. Pin it to the PanGloss release tag used for this report. |
| `help_body` | Optional CommonMark background text, without HTML or front matter. Motif can render it directly. |
| `fieldworks_places` | Verified tool IDs and user-visible field labels. A blank field means only the tool is verified. An empty list means no fixed edit destination is established; it does not mean the finding was repaired. |
| `scope` | `object` when a live source is named, otherwise `unresolved_reference` or `project_settings`, derived from subjects. |
| `subjects[].kind` | Normalized FieldWorks class of the item. Schema 4 has a closed set of kinds; a new normalized kind requires a schema bump. Unrecognized XML classes use `Unknown` and retain `source_class`. |
| `subjects[].status` | `object`, `unresolved_reference`, or `project_settings`. An unresolved reference retains its GUID but has no live link. A project setting has no object GUID. |
| `subjects[].field` | Source field that contains the problematic reference or setting, when known. |
| `subjects[].source_class` | Original XML class when available, preserving subclasses and unrecognized classes. |
| `subjects[].title` / `subtitle` | The name a linguist sees. This is the only identity a report should display. |
| `subjects[].guid` | The item's own FieldWorks GUID, when known. |
| `subjects[].internal_id` | Compiled-grammar id, for tooling only. |
| `subjects[].fieldworks` | Either `{"status":"available","guid","tool","url"}`, a link that opens the item in FieldWorks, or `{"status":"unavailable", ...}` with a reason. |

### Log (stderr)

One line per diagnostic:

```text
error [No usable entry allomorphs] lexical entry: kat [silfw://localhost/link?...] - Lexical entry 'kat' has no usable allomorphs.
```

The fields are level, group name, subject kind, subject title with its FieldWorks link (or the
reason it is unavailable), then the description. `--log-guids` adds `[guid ...]` after each title.
The run ends with a count line, then a failure line when there are errors:

```text
grammar-health complete: 13 diagnostic(s) (3 error(s), 10 warning(s), 0 info)
pangloss grammar-health: 3 error(s); fix them before parsing
```

The report is always written in full before the command fails.

## Writing the snapshot and facts from the same run

A host that wants the health report, the grammar snapshot and the facts database for one project
would otherwise run `grammar-health`, `import` and `facts`, importing and compiling the project each
time. These flags make the one import also write the other two files (`.fwdata` and `.fwbackup`
input only; any other input is refused before work starts):

```text
pangloss grammar-health <project.fwdata> --out <report.json> --snapshot-out <snapshot.json> \
  --facts-out <facts.sqlite> --facts-context <context.json> [--facts-light]
```

- `--snapshot-out` writes the bytes `pangloss import <project> --out <snapshot.json>` writes.
- `--facts-out` with `--facts-context` (required together; `--facts-light` as `facts --light`)
  writes the file `pangloss facts <that snapshot> --out <facts.sqlite> --context <context.json>`
  writes, built from the snapshot bytes just written, so its `source_sha256` is that file's hash and
  a stats manifest from `pangloss batch` on `<snapshot.json>` matches it. The facts file records
  the grammar compile this run already did instead of compiling the project again, so the run
  imports once and compiles once. That reuse happens only when the snapshot JSON parses back to a
  Snapshot equal to the in-memory one (checked every run) and the compile succeeded; otherwise
  `facts` compiles for itself, with the same result. `--facts-out` needs no
  `--snapshot-out`. Stats facts (`facts --stats`) need a batch run on the snapshot first, so
  run `pangloss facts <snapshot.json> --stats ...` afterwards; this flag set does not write them.
- Same refusal as `import`: when the project has fatal conversion issues, neither file is written,
  the report still is, and the command fails. A compile refusal after a clean import still writes
  both, as `import` and `facts` would (facts records `compileStatus: "refused"`).
- The two files are written after the import and before the checks run, so they exist even when
  the report has errors and the command exits non-zero. All output paths, the context and the input
  must be different files; `--facts-out` never replaces an existing file, as with `facts`.
- The report's JSON and the `--stored-analyses` behaviour are unchanged; no schema
  version changes (health report 5, facts 9, snapshot as before).

## Changing a level

- Import codes: the code's entry in `rust/crates/pg-grammar/src/grammar_health/import_catalog.rs`, whose exhaustive match holds its level and advice. Every error must carry guidance. A new code is its variant and wire string in `ImportWarningCode` (`pg-snapshot`) plus one entry here; `render_diagnostics_reference` and the per-code pages are generated from the entry and checked by `diagnostics_reference_is_current`.
- Check codes: `check_diagnostic_metadata` in `rust/crates/pg-grammar/src/grammar_health/code.rs`. This
  is the only place a check code's level is set.

Then run the managed `pg-grammar` checks and unit tests (`rust/tools/pg.ps1 -Mode check -Package pg-grammar`, then `-Mode test -Package pg-grammar`). The
`diagnostics_reference_is_current` test rewrites
[grammar-diagnostics-reference.md](grammar-diagnostics-reference.md) and fails once, so the change
shows up in the diff. The `every_registered_code_has_a_current_version_pinnable_page` test does the same for all per-code pages. Review and commit all regenerated files with the change. Update this document when a new
class of error is introduced.

The separate `pangloss fst-health` compiler report retains cost and containment findings. It does not own another grammar-author remedy list. FST-health schema 10 retires PGF0016 and adds the PGF0018 label aggregate; the facts SQLite schema is unchanged. Consumers that check schema equality, including Motif, must explicitly accept grammar-health 5 and FST-health 10.

## Version-pinned help

Every registered code has a generated page at `docs/diagnostics/<code>.md`, headed by the code itself. Motif can build this URL from the parser's pinned tag and the finding's `help_path`:

```text
https://github.com/sillsdev/PanGloss/blob/<tag>/docs/diagnostics/<code>.md
```

The file path is the stable target for dotted codes, whose GitHub heading anchor drops punctuation. For example, `grammar.allomorph.not-a-rule-form.md` also renders the heading anchor `#grammarallomorphnot-a-rule-form`; consumers should use the file path. The reference index links every page. Both the index and pages are generated from the same Rust catalog as runtime advice, with tests that regenerate stale files and fail for review. No catalog JSON export, CLI subcommand or release asset is required.

Missing references are not live objects. For example, a snapshot warning can name the owning allomorph (`status: object`, `field: PhoneEnv`) and the absent environment (`status: unresolved_reference`, its referenced GUID, and `fieldworks.reason: unresolved_reference`). The owner remains navigable when its verified tool and project name are available. Project settings use a `Project` subject with `status: project_settings`, no GUID, and an explicit unavailable reason. Neither case implies an exact set of affected words.

English content is owned by PanGloss and keyed by stable code. Motif displays `description`, `explanation`, `guidance`, and optional `help_body`; it does not write substitute remedies. A future locale requires an explicit catalog and locale value, rather than inferring translated advice from messages. The current producer supplies null advice and an empty place list for unknown codes. Readers preserve advice supplied by a newer producer even when the code is unknown locally. Missing subjects, inconsistent status or navigation, conflicting stable metadata for one code, and incorrect summary counts are rejected. Runtime constructors normalize navigation from subject identity and the selected project; wire readers validate it without silently repairing it.
