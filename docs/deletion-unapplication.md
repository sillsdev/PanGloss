# Undoing a deletion rule: "any number of copies"

This page is for a linguist who writes deletion rules in a FieldWorks grammar and wants to know which roots the HermitCrab parser will propose for a surface word. It stands alone: you do not need the code to read it.

## The rule

**For a deletion rule that removes a single segment, the parser proposes every root and affix that the grammar, run forward, turns into the word.** When it works backwards through the rule it puts the deleted segment back at each place where the rule could have applied, as zero, one, two or any number of copies, and then lets the lexicon decide how many copies belong there: a place that says "any number of `i`" only matches roots that really have that many `i`s at that place. Every candidate is then re-generated, and it is kept only if it gives the word back. An affix whose segment was deleted takes its own copies at the place, and the root takes the rest (see below). There is no setting and no limit to tune. This is the same rule as the C# engine's (sillsdev/machine#670), so both engines give the same readings.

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

## An affix takes its own deleted copies

If every `t` deletes, root `KA` with the suffix `-tt` and root `KA` alone both surface as `ka`, and the parser proposes both. Every affix, infix, realizational rule or compound member that could have supplied a deleted segment gets its own share of the copies at the place, and the root keeps the rest: the parser puts back as many copies as the grammar's morphology and stems can use there, never more. A grammar with no rule that can produce the deleted segment puts back one star per place, as before. A modified part (a rule that turns `dd` into `tt`, when `t` deletes) takes one copy per segment. A deleted segment that is itself the context of another deletion (`i` deleted before a consonant and `i`, all at once: `aitiki` and `atiki` both surface as `atki`) is found, because the parser repeats the rule until a pass adds nothing.

Phonological rules and the lexicon take any number of copies, including at the end of the word (`ip` reads `iptt`). A prefix and a root do not share one copy: each takes its own, so a prefix `pp+` whose `p` deletes reads next to the root (`PRE+R0` in the metathesis grammars) because the grammar generates it.

## What remains

- **Deletions of two or more segments** (for example "delete `ae`", or a haplology "delete `ta` after `ta`") that can delete a run of copies in one application are undone as one star over the group, when the target names plain segments or classes and binds no variables. Any other multi-segment deletion still puts back one copy per place per pass, so `DelReapps` decides how many come back.
- **Narrowing rules** (for example "`ie` becomes `i`"): the lost segment is still put back as zero or one per pass, and `DelReapps` still applies.

## Cost and safety

The parser skips a place when the same candidate is built from the neighbouring place (Machine's `RemoveRedundantDeletionUnapplications`). With "any number", that skip never loses a reading, so it is exact and it keeps the search small. On every real grammar measured no word changed its answer; the readings above appear in small test grammars.

Work (the parser's own step count, summed over the words that finished in both builds) against `main`, one thread, same readings and statuses on every word (0 lost, 0 gained). Measured on the first words of each lane's word list.

| lane | words | work vs main |
|---|---|---|
| Indonesian | 70 | +27.7% |
| Mbugwe | 1,500 | +21.9% |
| Cebuano | 1,500 | +4.2% |
| Northern Sami | 1,500 | +3.1% |
| Amharic | 673 | +1.9% |
| Tamil, Sena, etu | 1,500, 1,500, 2,219 | 0.0% |
| Aweti | 206 | -1.0% |
| Swahili | 1,500 | -1.2% |

A deletion that cannot delete two adjacent copies in one application (it is bled by the rule before it, or its environment forbids it) puts back one plain optional copy per place, not a star; the star's spellings are limited to the segments that could have entered the rule's stratum (divergence 141, "Decision"). The mechanism and the measurements are in [research/optimization/deletion-star-bounds.md](research/optimization/deletion-star-bounds.md).

`--remove-redundant-deletion-unapplications=false` (on `batch`, `parse` and `serve`) turns the whole behaviour off and restores what the `hc.dll` oracle does: one copy per place per pass, no skipping. Use it to compare with that build. See [divergences/141-deletion-star.md](divergences/141-deletion-star.md) for the record of where PanGloss now differs from `hc.dll`, and [formats/hc-mechanics.md](formats/hc-mechanics.md#deletion-rules-one-unapplication-per-position-and-the-taai-quirk) for the mechanism.
