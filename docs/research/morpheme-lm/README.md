# Morpheme-level language models — research index

**Question:** can PanGloss be the analysis and synthesis layers around a tiny language model whose
tokens are morphemes, stems and features (not letters or BPE), and what is the most that buys with
almost no data: one grammar plus one New Testament, or less?

Applications in view: spelling correction in context (fill in the blank), word prediction (next
word), and translation from parallel Bibles.

**Status:** research only. The prototype and experiments live in linguistic-assistant
`research/morphlm/` (branch `research/morphlm`). Nothing here is a decision. The spell-check area's decisions
(`../spellcheck/PLAN.md`, D1-D19) stand until this area makes the case to change one; D5 (neural is
a bounded late ablation) and D16 (the sample grammars are not representative) apply here directly.

**Current plan: v2 (2026-12-21)** at linguistic-assistant `research/morphlm/survey/PLAN.md`, with
the full-text literature redo (R1-R4) beside it. `PLAN.md` and reports 03-05 here are v1, kept as
the record. Where v2 or R1-R4 correct them, the linguistic-assistant copies win. v2 asks nothing new
of PanGloss: the gaps stay as `PANGLOSS-WORK.md` and epic #1545 list them.

| File | What it is |
|---|---|
| `00-seed-notes.md` | The owner's preliminary idea and questions (unverified seed) |
| `01-internal-prior-art.md` | What PanGloss already has and already decided that bears on this |
| `02-local-data-inventory.md` | Grammars, Bibles and parallel texts on disk (WSL), with sizes |
| `03-lit-morpheme-lms.md` | Morpheme/feature-factored LMs; the seed's citations checked |
| `04-lit-bible-mt.md` | Translation and transfer from parallel Bibles; majority-language side |
| `05-lit-ultra-low-data.md` | What works for prediction and spelling with 1k-200k words |
| `PLAN.md` | **v1, superseded.** Phased research plan (P0-P5), learning-curve design, majority-language and translation answers, D17-style ledger, corrections to reports 01-05 |

Reports 01-05 were gathered 2026-12-21 by research agents from abstracts, search results and repo
reads. Numbers marked unverified need a full-text read before anything depends on them.
