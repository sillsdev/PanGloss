# Undoing a deletion rule: "any number of copies"

This page is for a linguist who writes deletion rules in a FieldWorks grammar and wants to know which roots the HermitCrab parser will propose for a surface word. It stands alone: you do not need the code to read it.

## The rule

**For a deletion rule that removes a single segment, the parser proposes every root and affix that the grammar, run forward, turns into the word.** When it works backwards through the rule it puts the deleted segment back at each place where the rule could have applied, as zero, one, two or any number of copies, and then lets the lexicon decide how many copies belong there: a place that says "any number of `i`" only matches roots that really have that many `i`s at that place. Every candidate is then re-generated, and it is kept only if it gives the word back. An affix whose segment was deleted takes the whole group at its place: a root and an affix never share the deleted copies at one place (see below). There is no setting and no limit to tune. This is the same rule as the C# engine's (sillsdev/machine#670), so both engines give the same readings.

## Why the old behaviour was not enough

HermitCrab undoes a deletion rule one copy per place per pass. A rule such as "delete `i` after `n` before a vowel" can delete two or three `i`s in one place of a word, so the parser needs two or three copies back in that one place. It only got the extra copy when some unrelated rule happened to leave a spare place there. Remove the unrelated rule and the reading disappeared. Add one and a reading appeared. The `DelReapps` (DeletionReapplications) parameter raised the bound by hand, one extra copy per pass.

## Examples

Each of these is a small invented grammar. In every case the grammar generates the word from the root, so a linguist expects the reading.

| Case | Rule | Root | Word | What the old behaviour did |
|---|---|---|---|---|
| kana | delete `i` between `n` and a vowel, re-checking after each deletion | `kaniia` | `kana` | found only because another rule left a spare place after `n` |
| t | delete `t` before another `t`, and `t` between `i` and a consonant, all at once | `ttti` | `t` | found only because later rules left spare places |
| i, ip | delete `t` after `i`, and `t` anywhere else; then delete `p` anywhere | `iptt` | `i` (and `ip` when the `p` rule is absent) | found `i` by accident; found nothing for `ip` although the `t` deletion is identical |
| kbb, kbbb | delete `b` after any consonant, all at once | `kbb`, `kbbb` | `k`, `kb`, `kbb`, `kbbb` | found the last two roots only because a dead rule left spare places |
| tuki | delete `i` after a high vowel | `TUKI`, `TUIIKI`, `TUIIIKI`, `TUIIIIKI` | `tuki` | found one, three or four of the four depending on `DelReapps` |
| bu | delete `i` after `u` | `BU` (and its allomorph `buii`) | `bu` | no parse |

## Why `DelReapps` no longer matters for these rules

`DelReapps` raised the number of copies the parser could put back, one more per pass. Putting back any number in one pass makes that bound unnecessary for every deletion rule whose target is a single segment: the answer is the same at `DelReapps` 0, 1 and 2. The parameter is still read and still means what it did for the two kinds of rule below.

## A root and an affix do not share a star

If every `t` deletes, root `KAT` with the suffix `-t` and root `KAT` alone both surface as `ka`. The parser proposes `KAT` for `ka`, not `KAT+T`: when a morphological rule (an affix, a realizational rule or a compound) is undone, the deleted copies at one place belong to the affix or to the stem, not both. This keeps the search small (letting both share a star made the C# engine 100 times slower on Aweti) and removes wrong readings such as a prefix and a root sharing one deleted `p` in a metathesis grammar. Phonological rules and the lexicon still take any number of copies, including at the end of the word (`ip` reads `iptt`). Machine#670 has the same rule.

## What remains

- **Deletions of two or more segments** (for example "delete `ae`"). Undoing these still puts back one copy per place per pass, so `DelReapps` still decides how many copies come back. They need the same "any number" over a group of segments, which is not built yet.
- **Narrowing rules** (for example "`ie` becomes `i`"): the lost segment is still put back as zero or one per pass, and `DelReapps` still applies.
- **An affix that is itself two or more deleted copies** (suffix `-tt` when every `t` deletes: `katt` surfaces as `ka`). The affix takes at most one copy of a star, so the parser reads `ka` as `KA` alone. `hc.dll` gives the same. This also needs "any number" over a group. Open with machine#670.
- **A restored copy that creates a new deletion site** (`i` deleted before a consonant and `i`, all at once: `aitiki` and `atiki` both surface as `atki`). The parser finds `ATIKI` and `ATKI` but not `AITIKI`, because a restored `i` is not a context for another deletion. `hc.dll` gives the same. Open with machine#670.

## Cost and safety

The parser skips a place when the same candidate is built from the neighbouring place (Machine's `RemoveRedundantDeletionUnapplications`). With "any number", that skip never loses a reading, so it is exact and it keeps the search small. On every real grammar measured no word changed its answer; the readings above appear in small test grammars.

Work (the parser's own step count, summed over the words that finished in both builds) against `main`, one thread, release build:

| lane | words | work vs main | readings lost | readings gained |
|---|---|---|---|---|
| Mbugwe | 1,637 of 1,644 | +3.4% | 0 | 0 |
| Northern Sami | 20,798 | -4.0% | 0 | 0 |
| Swahili | 4,421 of 6,346 | +0.7% | 0 | 0 |
| Tamil | 6,959 | 0.0% | 0 | 0 |
| Aweti | 194 of 206 | +1.0% | 0 | 0 |
| Indonesian | 70 | 0.0% | 0 | 0 |
| Amharic | 669 of 673 | 0.0% | 0 | 0 |
| Cebuano (500-word sample) | 499 | 0.0% | 0 | 0 |

The words left out hit the same skips in both builds (not valid input, or the per-word limit). Mbugwe has the same 5 words at the memory cap on `main` and here; none is new. CPU time on a loaded machine: Mbugwe 469 s against 487 s, Northern Sami 214 s against 221 s.

`--remove-redundant-deletion-unapplications=false` (on `batch`, `parse` and `serve`) turns the whole behaviour off and restores what the `hc.dll` oracle does: one copy per place per pass, no skipping. Use it to compare with that build. See [divergences/141-deletion-star.md](divergences/141-deletion-star.md) for the record of where PanGloss now differs from `hc.dll`, and [formats/hc-mechanics.md](formats/hc-mechanics.md#deletion-rules-one-unapplication-per-position-and-the-taai-quirk) for the mechanism.
