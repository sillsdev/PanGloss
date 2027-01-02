# `pangloss-suggest-weights/v1`

Every number that orders a `suggest` answer lives in one TOML file. A suggestion's `cost` is its score; lower ranks first, and a client sorts by `cost` alone. The built-in default is `rust/crates/pg-service/weights/default.toml`, compiled into the binary and commented key by key; it keeps the pre-weights edit, variant, tier, wordlist, and keyboard order while activating the shared Layer-1 `A4_4wt` counts-only ratio (ADR 0032, `#1757`). No weights are learned at run time: a file is tuned offline and ships with PanGloss (#1384).

## Choosing a file

- A request with neither field below uses the effective weights for each grammar slot: an embedded `.pgpack` `SWGT` section when present, else the shipped file whose `language` equals the group's tag (ASCII case-insensitively), else the tag with its last subtag dropped, and so on, else the built-in default. Only the default ships so far.
- `suggestWeights` is a whole file inline, as TOML text. `suggestWeightsPath` is a file of at most 16 MiB read when the request runs. A host's file ranks every language of the request. Send at most one of the two.
- Strict precedence for every knob is `request.lm*` > `request.suggestWeights` / `suggestWeightsPath` > pack `SWGT` > shipped `default.toml`. An explicit request field (such as `lmUnitsPerNat: 0.0` or `lmAffixWeight: 0.0`) overrides a nonzero value from the weights file or pack `SWGT`.
- Each group in a `suggest` answer reports `weights: {language, sha}`, naming the file actually used (`language` tag and lowercase hex SHA-256 of its raw TOML bytes).
- The weights' identity (a SHA-256 of the values, so comments and layout do not matter) is part of the suggest cache key.

## The score

```
score = edit offset (by edit count) + variant cost + keyboard scale * (sum of the edits' costs) + script cost (when made from a swapped word)
      + count penalty (grammar words, when a morphemeStats document is held)
      + (max_surface_word_bonus - surface_word_bonus) (grammar words, non-script; 0 when all three surface-word weights are 0.0)
```

Where `surface_word_bonus = attested_word_weight * ln(1 + ln(1 + c_train)) + doc_word_weight * ln(1 + c_doc) + doc_recency_weight * gated_recency` and `max_surface_word_bonus` is its `.ceil()` upper bound over the attached tables' maximum counts (`gated_recency = 1.0` when `doc_recency_weight > 0` and open documents are attached; `0` when weights are `0.0` or counts are absent/empty). Every candidate scored into the same group shares this shift (`max_surface_word_bonus - surface_word_bonus` for grammar non-script candidates; `max_surface_word_bonus - min(doc_word_bonus + doc_recency_bonus, vouched_edit_cost)` for vouched non-script edits, ignoring `attested_word_weight`; `max_surface_word_bonus` for script and 0-edit vouched candidates), so scores stay non-negative without collapsing common edit-1 words to `0` under `saturating_sub`, vouched 1-edit words never jump ahead of 0-edit case/diacritic fixes, `cost` remains comparable within a single `suggest` response, and `stage_floors` stays tight and sound for early stop.

Case, diacritic and script suggestions have 0 edits. The sum of the edits' costs is the request's `costTable` price, or the `[edit]` prices without one. `maxCost` bounds that sum before the scale, offsets and penalty. Edit offsets and scores are in cost units of one edit.

A vouched word (a person's accepted list or a FieldWorks `correct` mark) scores its offset plus its edit count times `vouched_cost_scale`. At the default `1.0` it pays full edit cost and loses exact cost ties to verified grammar candidates and word splits (an explicit `0.0` override puts vouched edit-1 ahead of nonzero-cost grammar edit-1, while `sort_suggest` still prefers grammar on exact `0.0` ties).

Equal scores keep verified grammar words and word splits ahead of vouched-only user-list entries; remaining ties keep the search's order (script, case, diacritic, then candidates by `costTable` price and word). The stems class order and a dictionary group's pack order are not weights.

### Overlapping tiers

At the default `edit2_offset` of 101 (more than the dearest single edit, 100) no two-edit suggestion outranks a one-edit one, and a search ends as soon as it has `maxSuggestions`. A file that lowers an offset or sets a variant cost above the one-edit offset lets a cheap suggestion of a later stage outrank an earlier one; the search then runs to the end of its candidates (its deadline or `maxCandidates`) and `maxSuggestions` cuts the sorted result.

## Keys

Every key is required except `frequency.document_weight`, `frequency.attested_word_weight`, `frequency.doc_word_weight`, `frequency.doc_recency_weight`, and the optional `[morphlm]` table (all optional; omitted `[morphlm]` keys default to `0.0`, except `morphlm.temperature` which defaults to `1.0`); an unknown key, another missing key or table, a wrong type or a value out of range is a `bad_request` that names it. `format` must be `pangloss-suggest-weights/v1`. Numbers are from 0 up; a cost is at most 100, an offset at most 10000, a scale at most 100, `frequency.document_weight`, `morphlm.bayes_lift_alpha`, and `morphlm.entropy_gate_strength` are in `0.0..=1.0`, `morphlm.lm_units_per_nat` is in `0.0..=1000.0`, `morphlm.affix_weight` is any finite number `>= 0.0`, and `morphlm.temperature` is any finite positive number with a finite reciprocal.

| Key | Default | Meaning |
|---|---|---|
| `language` | `default` | BCP 47 tag the file is for |
| `edit.sub`, `edit.ins`, `edit.del`, `edit.trans` | 1.0 each | prices of an edit for a request with no `costTable`; any other value than 1.0 makes the search price edits one by one |
| `variant.case`, `variant.diacritic` | 0.0 | cost of a case or diacritic variant |
| `variant.script` | 0.0 | added once to every suggestion made from a script-swapped word |
| `tier.edit1_offset`, `tier.edit2_offset` | 0.0, 101.0 | added by edit count |
| `wordlist.vouched_cost_scale` | 1.0 | multiplies a vouched word's edit cost (default `1.0`; `0.0` puts vouched edit-1 ahead of nonzero-cost grammar edit-1, while exact `0.0` ties still prefer grammar) |
| `frequency.units_per_nat` | 0.033 | cost of a nat of a word's surprise under the loaded counts, 0 to 10; 0 makes counts change nothing |
| `frequency.document_weight` | 0.0 | optional blend weight (`0.0..=1.0`, `0.0` when omitted) for an open `documentStats` document's word-shape counts vs static training; `0.0` ignores open-document word-shape blending |
| `frequency.attested_word_weight` | 0.662 | optional Layer-1 bonus (`0.0..=100.0`, `0.0` when omitted from a custom file) per `ln(1 + ln(1 + c_train))` from static corpus surface-word counts carried in `TRNG` v2 |
| `frequency.doc_word_weight` | 0.032 | optional Layer-1 bonus (`0.0..=100.0`, `0.0` when omitted from a custom file) per `ln(1 + c_doc)` from open-document surface-word counts |
| `frequency.doc_recency_weight` | 0.0 | optional Layer-1 bonus (`0.0..=100.0`, `0.0` when omitted from a custom file) per IDF-gated document recency score in `[0.0, 1.0]` (requires `documentId` and non-empty `TRNG` v2 `wordCounts`; fails closed at `0.0` otherwise) |
| `keyboard.scale` | 1.0 | multiplies every `costTable` price when scoring |
| `morphlm.lm_units_per_nat` | 0.0 | optional `PGMLM1` penalty weight in edit units per nat (`0.0..=1000.0`) |
| `morphlm.affix_weight` | 0.0 | optional `PGMLM1` affix-head NLL multiplier (finite `>= 0.0`) |
| `morphlm.bayes_lift_alpha` | 0.0 | optional `PGMLM1` Bayes context-lift coefficient (`0.0..=1.0`) |
| `morphlm.entropy_gate_strength` | 0.0 | optional `PGMLM1` predictive entropy gate strength (`0.0..=1.0`) |
| `morphlm.temperature` | 1.0 | optional `PGMLM1` logit temperature (finite `> 0.0` with finite reciprocal) |

`weights/default.toml` ships the shared Layer-1 `A4_4wt` counts-only ratio (`#1757`, ADR 0032, `document_weight = 0.0`):

```toml
[frequency]
units_per_nat = 0.033
document_weight = 0.0
attested_word_weight = 0.662
doc_word_weight = 0.032
doc_recency_weight = 0.0
```

When a pack omits `TRNG` v2 `wordCounts` or a request omits `documentId`, the corresponding surface-word count term is `0` with no hidden legacy fallback (and `doc_recency_weight` fails closed at `0.0` whenever either is absent so frequent words are never boosted as OOV); custom `suggestWeights` files that omit `attested_word_weight`, `doc_word_weight`, or `doc_recency_weight` parse them as `0.0`.

The keyboard `costTable` stays its own document ([cost-table.md](cost-table.md)): it is per layout and generated. This file holds only `keyboard.scale`; the priors that generate a table live in `pg-keyboard`.

## What changed on the wire

`cost` is now the score. A two-edit suggestion's `cost` includes `tier.edit2_offset`, and a vouched word's `cost` is its offset plus the scaled edit cost, so a default answer's order is unchanged and these `cost` values differ from before. The tier-floor raise of a `costTable` answer is gone: offsets keep `cost` monotone in the order sent.

vern reads no `cost` and Motif does not call `suggest` (checked on both `main`s, 2026-12-16). A client that read `cost > 1` as poor, or compared `cost` with `maxCost`, would see two-edit suggestions at 101 or more.

## When the search stops at `maxSuggestions`

The search stops once it holds `maxSuggestions` suggestions only when no word it has not seen can outrank them under these weights: every stage's lowest possible score (its offset, variant cost and cheapest edit) is above the highest score of the stage before (its offset, variant cost, `variant.script`, and a dearest edit scaled by `keyboard.scale`). Otherwise the search runs through every candidate and keeps the best `maxSuggestions`, which costs time. A costTable that prices an edit at 0 (a cost may be 0 to 100) lowers the cheapest edit to 0, and the search then also runs the later stages, as it does for any weights that fail the test above.

While counts are loaded and `frequency.units_per_nat` is above 0, a word's score also holds its surprise, which has no upper bound, so the test is dynamic: the search stops when the lowest score any unseen candidate can have (its stage's offset, variant cost and cheapest edit, with a surprise of 0; two cheapest edits for Stage 2) is at least the score of the `maxSuggestions`-th best word it holds, counts included. At the default offsets that means the whole one-edit stage is read, and the search stops before the two-edit stage. Once inside Stage 2, dynamic-signal search also stops once it holds `maxSuggestions` results and has accepted at least `min(maxSuggestions * 4, 64)` edit-2 candidates rather than exhausting the full edit-2 ball. Counts are not tie-breakers: a common word can outrank a dearer edit, by `units_per_nat` for each nat of difference.

The surprise of a word is `-ln` of the summed probability of all its readings under the word-shape counts ([morpheme-stats.md](morpheme-stats.md)). A word none of whose readings the counts can score (a supplied or guessed root) adds 0. When a `suggest` request names an open `documentId` and `frequency.document_weight` (`w`) is above 0 and the document has parsed tokens, each candidate's word probability blends as `(1 - w) * p_train + w * p_doc` (or `p_doc` alone when no static `morphemeStats` training is loaded); at the default `0.0`, open documents are not blended and add zero ranking cost.

The `frequency` keys `max_penalty`, `unseen_floor`, `unseen_group_share` and `stays_inside_cost_step` were removed with the morpheme-frequency scoring; a file that still names one is a `bad_request` naming it.
