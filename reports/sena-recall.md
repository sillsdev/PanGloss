READY (see PR) losses=0

# Sena recall of the cascade edit-0 probe vs plain HermitCrab (screen gate prototype, ADR 0017)

Base: `cascade-w11-compound` head d9f94e410 (#643). Test: `rust/crates/pg-foma-backend/tests/cascade_sena_recall.rs` (ignored; env
`PG_CASCADE_XML`, `PG_CASCADE_WORDS`, `PG_CASCADE_OUT`). Raw summary: `reports/sena-recall.json`.

## Method
- Grammar: `inputs/main5/sena.xml`, admitted (0 refusals), built in 68 ms.
- Wordforms (4200 distinct, seed 11): all 2500 of `data/sena-accepted.txt`, 1500 random others from `data/sena-words.txt`, and 200
  non-words drawn from `data/cands.tsv` (the speller's generated candidates, not in any word list; `gen_candidates.py` was not
  re-run). The word lists are local data and are not committed.
- HC: plain `Morpher` (work cap 20M, 120 s word timeout, no analysis cap). Any capped or timed-out wordform would be excluded and
  counted: 0 were.
- Cascade: product with no edits, then `read_out` Single (the CascadeAnalyzer path without the HC confirm). Outcome yes (a group
  exists), no (no accepting path, or the word does not segment), undecided(budget.*).
- Sets: the read-out at this base has only the `Single` mode, one union group of root and rule ids, not per-analysis morpheme
  sets. So the sets check confirms that group with HC (`confirm_pin_groups`) and requires every HC morpheme set (order-free
  sets of #471 identity keys) to be among the confirmed ones. This verifies that the union group is a superset of what HC needs; it
  is not a check of explicit candidate sets, which need the split read-out. For the same reason "sets beyond HC" is 0 by
  construction here.
- LOSS: HC non-empty and cascade `no`; or `yes` whose group loses an HC set. Over-accepts counted only.

## Counts
| | |
|---|---|
| judged wordforms | 4200 (HC excluded: 0) |
| HC parses / rejects | 2504 / 1696 |
| cascade yes / no / undecided | 3424 / 776 / 0 (no reasons: none arose) |
| set checks (yes with HC parse) | 2504 |
| **losses** | **0** |
| over-accepts: yes where HC rejects | 920 (54% of HC rejects) |
| over-accepts: yes with sets beyond HC | 0 (by construction, see above) |

## Losses
None, so there is no reproduction.

## Timings (release, loaded WSL host, nice 10)
- build: 68 ms
- cascade probe: 77,747 us per wordform (mean over 4200)
- plain HC: 2,874 us per wordform
- HC confirm of the yes group, per yes with an HC parse: 3,016 us (not in the probe figure)

Risk worth the lead's attention: on Sena the edit-0 probe is about 27 times slower than plain HC, so as a standalone filter it
does not pay on this grammar; the 54% over-accept rate also means it rejects only 46% of HC's rejects. Recall is the question this
run answers, and it is clean. The 4200 words are not independent of the speller work (2700 of the 4200 are HC-accepted or from
the segmentable list), so rare constructs may not be exercised.
