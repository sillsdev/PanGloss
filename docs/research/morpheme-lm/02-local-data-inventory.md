# 02 — Local data inventory (2026-12-21)

Read-only survey of what is on disk on the WSL side. Private data (etu, and the private sample
grammars) was not inspected or copied; only counts were noted.

**Answer:** the richest local setups are **Tamil (tam)** and **Swahili (swh)**: each has a live or
sweep grammar, several Bibles, and web/news text. Swahili has the most Bible text. Sámi (sme) has a
grammar but no corpus count yet. Cebuano (ceb) has Bibles but no confirmed full grammar.
Indonesian, Sena, Amharic, Aweti and Mbugwe appear only as sweep word lists. **English WEB is the
only majority-language Bible on disk, and no English or other majority-language grammar exists.**

| Lang | Grammar (path, state) | Text (size) | Parallel Bible | Latest coverage |
|---|---|---|---|---|
| tam | `grammars-rig/in-process-grammars/tam/live` (live fwdata; `ALIGN-REPORT.md:34`) | Bible build 29,919 units, 416,070 tokens, 86,202 types; Wikipedia build 179,005 units, 30.09M tokens (`.../tam/live/corpus/manifest.json`) | English WEB, eBible format (`benchmarks/parallel-bible/ebible-format/engwebp.txt`) | Bible 46.20% types / 75.64% tokens; news 29.48% / 60.97% (`grammars-rig/status/tam.md`, 2026-12-19). Aligned Bible: 31,099 text verses, 10,798 empty |
| swh | `in-process-grammars/swh/refs/la-swh`; sweep `swh.fwdata` 6.65 MB | Bible build 59,567 units, 1,153,715 tokens, 72,067 types; `bible_build_onen` 29,784 units, 568,751 tokens; VOA and Zenodo news | English WEB | SWH-7 gold 9,308/10,311 recognized, 0/758 negatives (`status/swh.md`, 2026-11-18, possibly stale) |
| sme | `research/grammars/sme/project/sme/sme.fwdata`: 22 classes, 13 POS, 10,285 entries | not counted | `sme-*` dirs in `benchmarks/parallel-bible` (not counted) | dev types 55.89%, reject 99.83% (SME-10, 2026-11-18) |
| ceb | `in-process-grammars/ceb/live/project` empty; `ceb.fwdata` in `lcm-crdt-spike/data/ceb`, `_scoreboard-data/g/ceb` | not counted | `_shared/bible-data/ebible-ceb/` (cebocb, cebulb) | not found |
| ind | private fwdata; sweep 70 words | — | — | — |
| sena | private fwdata; sweep 6,146 words; Sena 3 text 31,682 tokens, 0.46% disambiguated (`spellcheck/18-research-harness.md`) | 31,682 tokens | — | — |
| amh | fwdata; sweep 673 words | — | — | — |
| aweti | fwdata; sweep 206 words | 555 tokens | — | 87.9% disambiguated |
| mbugwe | fwdata; sweep 1,645 words | — | — | — |
| etu | private; `in-process-grammars/etu` | not inspected | — | — |

## Majority-language resources

- English WEB (`engwebp_usfm.zip`, eBible), public domain, 41,899 vref lines
  (`benchmarks/parallel-bible/ebible-format/vref.txt`, `LICENCES.md`).
- Tamil tam2017 and tamtcv: CC BY-SA 4.0 (tamtcv carries a Biblica trademark note).
- Swahili swh-swhonen, swhulb, swhonmm: CC BY-SA 4.0.
- No English, Indonesian or Swahili-as-majority grammar exists. No pg-snapshot JSON grammars found.

## Notes for the low-data question

- Held-out Bible split (Bible-H) is small: tam 1,184 units / 15,891 tokens; swh has its own split.
- Tamil aligned Bible reach is 35.5% over both Bibles (`ALIGNED-TEXT-REPORT.md:36`): a realistic floor for a
  grammar with no further building.
- swh and sme figures come from 2026-11 status files and need a fresh coverage run.

## Open

Which swh and tam fwdata are full grammars vs samples; sme and ceb corpus sizes; etu counts;
whether the `parallel-bible` sme-* and tam-* folders contain usable aligned data.

## Key paths (all under /home/johnm/work)

- `grammars-rig/status/{tam,swh,sme}.md`
- `grammars-rig/in-process-grammars/{tam/live,swh/refs/la-swh}/corpus/manifest.json`
- `benchmarks/parallel-bible/{LICENCES.md,ALIGN-REPORT.md,ebible-format/}`
- `PanGloss/rust/tools/{corpus-manifest.json,sweep-manifest.json}`

## Corrections (from the PLAN.md review, 2026-12-21)

- NT sizes are smaller than "150k-400k words": the Tamil NT is 102,742 words (tam2017) or 121,558
  (tamtcv); the English WEB NT is 174,649.
