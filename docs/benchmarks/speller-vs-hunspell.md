# PanGloss speller vs. Hunspell

Summary of the v0.58.0 6-grammar comparison between PanGloss and Hunspell (`spellbook` 0.4.2), recorded in [issue #1947](https://github.com/sillsdev/PanGloss/issues/1947). For how the speller works (verdicts, sources, keyboards, wrong-script detection, and added stems), see [Speller 1.0 design](../design/speller-1.0.md).

## Scoreboard highlights (v0.58.0 vs. `spellbook` 0.4.2)

| Metric | PanGloss (v0.58.0) | Hunspell (`spellbook` 0.4.2) | Notes |
|---|---:|---:|---|
| Coverage — Tamil | **96.9%** type / **98.9%** token | 61.9% type / 68.8% token | +35.0 points type coverage; measured on the grammar's own working corpus |
| Coverage — Swahili | **99.0%** type / **99.7%** token | 89.8% type / 96.1% token | +9.2 points type coverage; measured on the grammar's own working corpus |
| Suggestions — `rare_inflected_d1` Top-1 | **27% to 77%** | — | Swahili 73%, Icelandic 77%, Tamil 27%, Cebuano 38%. Test words were chosen as forms absent from Hunspell's word list, so Hunspell is not scored here. |

Because grammar-based checking parses every candidate against the language's morphology, it rejects ungrammatical combinations by construction. The grammars' "never-forms" gate each grammar during development rather than serving as an independent false-accept benchmark, so false-accept rate is omitted from the table above.

The full 6-grammar matrix and per-metric breakdown are tracked in [issue #1947](https://github.com/sillsdev/PanGloss/issues/1947).

## Honest caveats

- **Corpus scope for coverage:** Coverage numbers above are measured on each grammar's own working corpus.
- **Latency across `tier0`/`d1`/`d2`:** On v0.58.0, Hunspell was faster across `tier0`/`d1`/`d2` (26–118 ms vs. 589–2,009 ms, with PanGloss at `0.0%` `complete%`). Closing that latency gap is active work tracked in [issue #1947](https://github.com/sillsdev/PanGloss/issues/1947).
- **Distance-2 (`d2`) recall:** On v0.58.0, Hunspell was higher on `d2` recall (18–35% vs. 0–3% on `swh`/`tam`/`tur`/`ceb`, and 17% on `isl`).
- **Missing Hunspell row for Cebuano:** `ceb` had no Hunspell row in `#1947`.
- **North Sámi `tooCostly`:** On North Sámi, the screen left 2,500 of 4,080 impossible ("never") forms incomplete due to cost limits (`tooCostly`; see [`docs/formats/serve-protocol.md`](../formats/serve-protocol.md) for how `screen: "tooCostly"` caps edits at 1).

## Subsequent fixes on `main` (post-v0.58.0)

Selected Wave 1 and Wave 2 fixes (`#1942`–`#1945`) from [#1947](https://github.com/sillsdev/PanGloss/issues/1947) have landed on `main` after v0.59.0 (not yet re-measured in the v0.58.0 table above):

- **Edit-2 lookup and candidate budget** ([`#1943`](https://github.com/sillsdev/PanGloss/issues/1943), [`#1945`](https://github.com/sillsdev/PanGloss/issues/1945)): direct `BallFilter` edit-2 lookup and candidate budget (commit `23b4fd8db`, PR [`#1957`](https://github.com/sillsdev/PanGloss/pull/1957)).
- **Script and keyboard ranking** ([`#1942`](https://github.com/sillsdev/PanGloss/issues/1942), [`#1944`](https://github.com/sillsdev/PanGloss/issues/1944)): Indic virama edit unit and Icelandic CLDR + Latin QWERTY fallback (commit `68db596d8`, PR [`#1970`](https://github.com/sillsdev/PanGloss/pull/1970)).

## See also

- [Parser speed benchmarks](README.md)
- [Speller 1.0 design](../design/speller-1.0.md)
- [Issue #1947 — 6-grammar scoreboard and roadmap](https://github.com/sillsdev/PanGloss/issues/1947)
