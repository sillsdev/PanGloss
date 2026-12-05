# Rejection diagnostics v1

`pangloss parse` and `pangloss batch` can write bounded diagnostics from their ordinary
HermitCrab search. Add `--trace-rejections <path.jsonl>` to publish an artifact and a short
stderr summary. The ordinary result keeps its existing format. The summary lists row statuses,
capture saturation, and frequent reasons among retained events. It occupies at most 2048 bytes
including the newline.

Run `pangloss --describe` and inspect `interfaces.diagnostic` before using the interface.
Cold HC parse and batch publish `lineage` artifacts with prefiltering off.
Legacy trace, FST, stats, cache, and stats-manifest composition are unsupported.
A traced batch with `--cost-column` writes work steps and marks the final cost field
`-`. Lineage capture changes allocation and state retention within the parser, so
the fixed-weight cost of the ordinary search is unavailable in that run.

## Run the examples

Run from the repository root with a built `pangloss` on PATH. The XML fixture is synthetic.

```sh
grammar=rust/crates/pg-parse/tests/data/trace-family.xml
scratch=$(mktemp -d)
pangloss parse "$grammar" kib --trace-rejections "$scratch/accepted.jsonl"
pangloss parse "$grammar" zzz --trace-rejections "$scratch/no-root.jsonl"
printf '%s\n' kib zzz kib > "$scratch/words"
pangloss batch "$grammar" "$scratch/words" --out "$scratch/ordinary.tsv" \
  --threads 1 --work-columns --trace-rejections "$scratch/saturated.jsonl" \
  --trace-max-paths 1 --trace-max-events 1 --trace-max-bytes 1024
pangloss parse "$grammar" kibes --trace-rejections "$scratch/shallow.jsonl" --trace-max-depth 1
pangloss parse "$grammar" kib --trace-rejections "$scratch/refused.jsonl" --trace-max-depth 0
```

The first file includes a completed one-match lookup and a returned analysis. The second
includes a terminal no-seed lookup rejection. The saturated file still includes a completion
for all three input rows and a footer. The shallow trace retains terminal witnesses with
at most one parent edge. The last command returns a nonzero exit with a
`PANGLOSS_DIAGNOSTIC_ERROR` line containing JSON and leaves the destination untouched.

## Requests and revision checks

Optional `--trace-options <request.json>` metadata carries an expected grammar hash and hash
semantics, expected writing system, pass ID, and request IDs keyed by zero-based source row.
Batch ordinals follow the ordinary nonempty trimmed input lines. `--start` selects a suffix
with its original ordinals. Duplicate spellings retain separate ordinals. Spelling policy is
exact and a caller making distinct passes can supply a pass ID for each invocation.

```json
{
  "schema": "pangloss.diagnostic",
  "schemaVersion": 3,
  "spellingPolicy": "exact",
  "passId": "original",
  "targets": [{"row": 0, "requestId": "example"}]
}
```

Writing-system checks require a single imported vernacular writing system and an exact tag
match. An unresolved expectation results in a typed refusal.

Add a `selector` to a row in `targets` to ask about an exact reading. On snapshots and
FieldWorks projects, the selector's zero-based `rootIndex` identifies a lexical root among
the ordered `morphs`. An authored occurrence carries `entryGuid` and `msaGuid`. It may
also constrain `senseGuid`, the ordered `formGuids`, and `inflTypeGuid`. A
`structural_zero` occurrence carries its attested `inflTypeGuid`. Repeated occurrences
keep separate positions. Split runs of one applied morph share a position. A sense
that shares a compiled MSA with other senses, including through `MergeMSAs`, can
leave membership unknown even when its entry and representative MSA match. The
CLI advertises the selector types it supports for authored sources. An XML
grammar still emits diagnostic records and returns `unsupported_selector` for
an authored selector.

A syntactic feature selector compares the exact set of explicitly present value GUIDs
at an authored path up to eight features deep. Supplying unverifiable or unsupported
identities, explicit part placements, or other feature domains yields a row-local
`unsupported_selector`. The same row still returns its ordinary parse results.

## Limits and records

| Capture limit | Default | Accepted values |
| --- | ---: | ---: |
| `--trace-max-paths` | 16 per row | 1–64 |
| `--trace-max-depth` | 32 edges per witness | 1–256 |
| `--trace-max-events` | 128 per row | 1–4096 |
| `--trace-max-bytes` | 16 MiB per invocation | 1024–67108864 |

Byte reserves divide equally among requested rows with leftover bytes assigned to the
earliest ordinals. Unused row capacity stays in that row. This gives a batch the same
artifact across thread counts. Deadline-driven search may visit different prefixes.
Capture counts encoded UTF-8 evidence bytes including delimiters and required mappings.
Increase `--trace-max-bytes` when large batches need more evidence per row.
An in-memory lineage arena grows as the evaluator visits states, up to one node
per 64 bytes of the row's evidence allocation. Target-aligned witnesses have
capture priority. Lower-priority witnesses can fill unused priority slots at
row completion.
A quarter of each row's path and event limits (none below a limit of four) is reserved for the
first rejection of each reason on either side (`lookup_no_seed`, `allomorph_blocked`, `environment`,
`surface_mismatch`, a completion stop, and so on), whatever the request. The observations that precede
a rejection in the search, and a flood of one repeated reason, cannot fill a row before each
reason has been kept once; reserved slots no first rejection claims go back to the other witnesses
when the row completes. `compound_nonhead_not_root` is an observation, not a rejection, and a row keeps
at most four of them.
The maximum published size is the evidence budget plus 4096 bytes for run controls and
3072 bytes per requested row for completion controls.

- A `header` records grammar identity and hash semantics, search options, capture limits,
  input digest, and the processed scope.
- The row can contain an `input`, typed `mapping` records, lineage `path` and `event`
  records, and ordinary accepted `output` projections. All joins are local to the row.
- Exactly one `word_end` gives search status, reasons for observed resource stops,
  ordinary output census, capture omissions, and target status.
- The `footer` gives transport status and invocation totals. A complete transport can
  report stopped searches. The destination is published atomically after the footer.

A rejected witness joins to its first evaluated terminal event and the same-row mapping
for each referenced object. Captured parent edges share ancestry across witnesses. A
cut can leave a terminal witness with an omitted parent. A merge observation joins the
discarded route to the evaluator's retained state and includes its ancestry
within the depth and byte limits. A merge that could involve the target sets
`lineage_lost` when equivalence of selector evidence is unproved. An exact match
stays known even if its output payload or witness is omitted.

An observation may describe a failed alternative, skipped optional slot, or rewrite
fallthrough while another path continues. MPR operands carry the evaluated polarity
and group. Lookup MPR operands also identify the root upper or lower bound that the
feasibility check evaluated. Environment evidence carries an end-exclusive span in the
evaluator's interior coordinates. A surface event includes the requested spelling and
built pattern the owner compared.

An `allomorph_blocked` rejection (synthesis, validity) records that an earlier-indexed
allomorph of the same morpheme was eligible at the used allomorph's span, so HermitCrab's
allomorph precedence refused the used one. The subject is the used (blocked) allomorph and
the object with role `blocker` is the earlier allomorph that won; both carry the same grammar
ids and, on a FieldWorks snapshot, form guids as every other allomorph reference. The tuple
is advertised in `--describe` under `interfaces.diagnostic.eventTuples`; a parser that does
not list it records no stop for such a path. The same reason is also recorded with stage `morphology`
when synthesis breaks at an earlier allomorph whose input pattern matched, before the allomorph the analysis
recorded was tried and so before any word exists to validate (#444): the subject is the recorded (blocked)
allomorph and the `blocker` is the earlier one that matched. The registry's reserved
`disjunctive_allomorph` tuple is the same C# failure without a named blocker and is never emitted.

Verified FieldWorks objects carry GUIDs. Compiled keys are scoped by the parser build
and grammar identity. Mappings preserve subject bindings and related identities, such
as an allomorph's owning entry or a slot's template. Authored occurrence references
resolve to objects of the corresponding kinds. Accepted paths join to the ordinary
output ordinal, including when its payload was omitted.

Target membership uses the ordinary census before capture limits. A completed census
can prove absence, while incomplete search or unresolved identity can leave membership
unknown. Causal status additionally depends on coverage and a retained attributable
terminal event. `matchCount` counts matching ordinary outputs independently of the
preview, and every `matchedOutputIds` entry joins a retained output. Path target evidence
can bind the root and uniquely identifiable applied occurrences before a
complete match exists. Invalid shape is a complete empty census with no search stop.

A required-slot failure on the analysis side can precede lexical lookup. If no
root or other proof links that history to the selector, the row can report
`membership: absent` with `status: unknown` and `owner_unobserved`. This can occur
even for an unrelated target on grammars with affix templates. Capture limits
cannot resolve it. Proof of compatibility or incompatibility for those histories
remains an open decision for Motif.

A `required_slot_uncoverable` rejection (analysis, template; the same `template_slot`
operands as `required_slot_unfilled`) replaces the `required_slot_unfilled` event of a
template when a target is requested and the target provably cannot pass through that
template: its authored non-root morphs all resolve to affix morphemes and a required
slot of the template holds no rule of any of them, so every output through the template
carries a morpheme the target lacks. The operand slot is that required slot, not the slot
the walk failed at. The event resolves the history as unrelated to the target, so it adds
no `owner_unobserved`. When every template holding a rule of the target's affixes
(and none of them standalone) is uncoverable the event also counts as an attributable
terminal, and a target with otherwise exhausted coverage reports `status: rejected`.
Rows whose target has a structural-zero or unresolved morph, no affix morph, a slot
holding a compounding rule, or any other history stay as they were. A parser that does
not list the tuple in `--describe` never emits it.

## Path outcomes, stop events and routes

Every `path` record that is not an `intermediate` ancestor ends in exactly one outcome, and
every outcome but `accepted` names the event that explains it. Absence of a reason is not a
state of the format. A recording site that is missing shows up as `cut_unattributed` (below), not
as a path with no reason, and the tests sweep the work cap to keep that code unreachable. A path
the capture limits drop (`--trace-max-paths`, `--trace-max-events`) is not in the artifact at all;
`capture.truncatedBy` says so, and a ceiling's cut recorded after the limit is reached can be
among the omitted events.

| `outcome` | Meaning | `firstRejectEventId` |
| --- | --- | --- |
| `accepted` | The path is an ordinary output. | null; `outputId` names the output |
| `rejected` | The grammar rejected the path (event kind `reject`). | the rejecting event |
| `merged` | An equal path already stood, so this one was folded into it (`equivalent_history`). | the merge event; `mergedIntoPathId` names the survivor |
| `observed` | An alternative failed or was skipped and the word's search continued (event kind `observe`). | the observing event |
| `cut` | A resource ceiling abandoned the path; the grammar did not reject it (event kind `cut`). | the cut event |

`firstRejectEventId` keeps its name and means "the event that stopped or observed this path"
for every outcome above. `unresolved` no longer exists: it was the outcome of an observation,
which is now `observed` and points at its event. A parent of retained paths has outcome
`intermediate` and no event of its own.

A path's `route` names the part of speech the path was trying, as `{"names": [...], "values":
[objectRef...]}`, or null while the word is unconstrained. It comes from the template the
event entered or declined (a noun template declined by a verb-shaped word names `Noun`), from
the entry a lookup rejected, or from the word's own part of speech. "No derivation applies"
reads off the `template_ineligible` and `required_slot_unfilled` events that carry the route.

A search a ceiling stopped records, for each cause, at least one `cut` event: at the
abandoned path when an owner met the ceiling with a word in hand, and otherwise at the row.
The retained cut events are witnesses, not a count of every abandoned path; their number is
bounded by the capture limits like any other event, and `search.stops` states why the search
stopped.

### Reason codes

The `reason` of an event is one of these codes (the registry in
[event-tuples-v1.json](rejection-trace-v1/event-tuples-v1.json) pairs each with its direction, kind,
stage and operand kind). `--describe` lists the tuples the binary emits.

| Code | Fires when |
| --- | --- |
| `invalid_shape` | the spelling has a character the surface table cannot segment |
| `prefilter_rejected` | a prefilter refused the word before search (reserved; cold parse runs with prefiltering off) |
| `lookup_completed` | a lexical lookup finished and materialized roots |
| `root_not_viable` | no analysed word in the stratum can still reach a root |
| `lookup_no_seed` | lexical lookup found no candidate root for the analysed word |
| `lookup_features` | a candidate root's syntactic features do not unify with the word's |
| `required_mpr_features` | a required MPR feature is absent from the tested object |
| `excluded_mpr_features` | an excluded MPR feature is present on the tested object |
| `required_stem_name` | a rule requires a stem name the candidate root does not carry |
| `excluded_stem_name` | a rule excludes a stem name the candidate root carries |
| `required_slot_unfilled` | no rule fills a required template slot |
| `required_slot_uncoverable` | a requested target provably cannot pass a template, because a required slot holds none of its affixes |
| `optional_slot_skipped` | an optional template slot was passed over |
| `template_ineligible` | a template was not entered: its part of speech or features do not unify with the word, its root is partial, or final-template ordering forbids it |
| `realizational_syntactic_clash` | a realizational rule's features clash with the word's |
| `applied` | a rule or template was applied |
| `applicable_templates_not_applied` | templates applied to the word but none produced output |
| `nonfinal_template_last` | the last applied template was not final |
| `remaining_rules_in_stratum` | rules of the stratum were left unapplied |
| `remaining_analyzed_rules` | analysed rules were not all confirmed in synthesis |
| `obligatory_syntactic_features` | an obligatory syntactic feature is missing from the word (reserved) |
| `nonpartial_rule_prohibited_after_final_template` | a complete-word rule followed a final template |
| `nonpartial_rule_required_after_nonfinal_template` | a complete-word rule was required after a non-final template |
| `max_application_count` | a rule reached its maximum application count |
| `allomorph_not_applicable` | the allomorph's own condition excludes the word |
| `required_syntactic_features` | the word lacks syntactic features a rule or allomorph requires |
| `head_required_syntactic_features` | the head lacks the features a compounding rule requires. A synthesis `reject`; `subject` is the rule, no `constraint_owner` (the gate is the rule's), `features` operand with `required` and `actual` |
| `nonhead_required_syntactic_features` | the non-head lacks the features a compounding rule requires. A synthesis `reject`, shaped as `head_required_syntactic_features` |
| `head_productivity_features` | the head fails a compounding rule's productivity restriction. A synthesis `reject` on the rule, `features` operand with the required and the head's actual MPR features |
| `nonhead_productivity_features` | a root that matched a subrule's first member fails the rule's non-head productivity restriction. An analysis `observe`; `subject` is the rule and `constraint_owner` the subrule; `features` operand with the required and the first refused root's actual MPR features. One per subrule per analysis word |
| `pattern_no_match` | a rule's input pattern matched nothing in the word's shape |
| `pattern_no_output` | a rule matched but produced no output shape (the end of an application with no output) |
| `head_pattern` | a compounding subrule's head pattern did not match the head. In synthesis an `observe` per failing subrule (`subject` the rule, `constraint_owner` the subrule, `shape` operand with `built` the head's shape); once every subrule has failed, the rule gets one `reject` carrying the last pattern failure's reason, subrule and shape. MPR-gate failures of subrules stay `required_mpr_features`/`excluded_mpr_features` observes and never name the rule's reject. A row keeps at most four of these observes with the `compound_nonhead_not_root` ones; the reject is not capped that way |
| `nonhead_pattern` | a compounding subrule's non-head pattern did not match the non-head; recorded as `head_pattern` is |
| `compound_nonhead_not_root` | analysis split first members off the word for a compounding subrule and no root allomorph of the stratum matches them, so HermitCrab drops those splits (`AnalysisCompoundingRule.cs:66`). The event is an `observe`; its `subject` is the compounding rule and its `constraint_owner` is the subrule. `operands` is the `shape` operand with `requested` null and `built` the first dropped non-head's shape as a pattern (`kind: pattern`), for example a derived stem such as `kibes` for root `kib` plus a suffix; the optional `occurrences` is how many splits the subrule dropped for this word and `examples` lists up to three distinct dropped shapes, `built` first. A split whose first member is a root that fails a compounding feature or productivity gate is not this code. One event per subrule per analysis word, and a row keeps at most four of them so they cannot crowd out other stops; the rest are counted in the omitted totals. A reader that does not know a reason code treats the event as an opaque stop of that name, keeps its operands unread and still counts it, because new reason codes are additive within a schema version. |
| `lexical_family_replacement` | a lexical family member replaced the allomorph |
| `required_pos` | a phonological subrule's part of speech did not fit the word |
| `bound_root` | a bound root stands alone |
| `disjunctive_allomorph` | disjunctive allomorph precedence refused the allomorph without naming a blocker (reserved) |
| `allomorph_blocked` | an earlier allomorph of the same morpheme was eligible, so the used one is refused |
| `environment` | no declared environment accepts the morph's span |
| `environment_unmet` | every environment the allomorph declares is a required one and none matched. The event's owner is the allomorph. `operands.unmet` has one entry per environment, in declared order: `{environment: <objectRef>, side}`, where `side` is `left`, `right` or `both`, the side or sides of that environment the morph's neighbours failed. Excluded environments, or a mix of required and excluded, stay `environment` |
| `allomorph_cooccurrence` | an allomorph co-occurrence rule refuses the word |
| `morpheme_cooccurrence` | a morpheme co-occurrence rule refuses the word |
| `surface_mismatch` | the synthesized surface form differs from the requested spelling |
| `equivalent_history` | the path equals one already retained, so it was folded into it (the dedup or subsumption by an equal path) |
| `no_generation_seed` | generation found no seed for the requested root |
| `validity_rejected` | a validity gate with no dedicated code refused the word (a feature, stem-name, co-occurrence or obligatory-feature check); the subject names the gate's allomorph, or the stratum for a gate of the word itself |
| `path_cap` | the count or size of retained words or captures reached its ceiling, so the path was abandoned |
| `budget` | the work-step allowance or the deadline was spent, so the path was abandoned |
| `cut_unattributed` | a ceiling stopped the row and no site recorded which path it cut; this marks a missing recording site, so file a bug naming the word and the caps |

An exhausted search frontier is `lookup_no_seed` or `root_not_viable`; a stratum or template with
nothing applicable is `template_ineligible` or `applicable_templates_not_applied`; the end of a
rule application with no output is `pattern_no_output` or `pattern_no_match`. Each of these was
already a code; what changed is that their paths now carry them as the stop event.

Request metadata follows the [diagnostic request schema](rejection-trace-v1/request-v1.schema.json).
Every record follows the [record schema](rejection-trace-v1/record-v1.schema.json) and the
[closed tuple registry](rejection-trace-v1/event-tuples-v1.json). The binary advertises just
the tuples and capabilities it implements. Generation's
[incumbent exact-chain request](rejection-trace-v1/generate-request-v1.schema.json) has a
separate schema.
