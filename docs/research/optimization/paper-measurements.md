# Measurements behind the paper

Sections 1 to 9 hold counts and commands for numbers in `optimization-paper.md`, most of which no pull request has. Section 10 holds results that the paper only summarizes, each linked to its pull request or issue. The numbers of the example grammar come from `paper-example/`.

**Parser.** PanGloss 0.57.0, the published Linux x64 file, SHA-256 `cae25d51dc99895cad17cbe84d79ebfb837fc706b90fb771e99dd490bd6fd8a1`. One thread, 2026-12-28.

**Words.** For each grammar, 40 words drawn at random from its project's word list in lower case (North Sámi: an older list): the list shuffled with Python's `random.Random(1228).shuffle`, then the first 40. The words are not given here, because some lists are not public.

**Grammars.** Working versions of that day. Later versions will give other counts.

| Grammar | Affix rules | SHA-256 of the grammar |
|---|---|---|
| Turkish | 160 | `bd09a426b48a855788ff7ca6876ac3ee5abe13183124a67abad402d5b3ae062b` |
| Icelandic | 214 | `0d6a231030bd02e040db445691c1fd9d9998b9631b8d499dd13781cfbd1f335e` |
| Swahili | 285 | `3be46684bdf375ba093ba7996ba06555150dae2e0c246b24982f47bff11e31c3` |
| Cebuano | 203 | `400e47027d13a15558798871c6b9dc142595a7c344daf45d6343509a21222477` |
| North Sámi | 321 | `763e63dfef4a7cf297fb76e5e85b98fb5b3a108ebc2b1ef7a63b30d9ad29e636` |
| Tamil | 375 | `4a45d139a2b03c038c77d35747fa2ed16d215c6bed03ca4b48cd5970419bc552` |

"Affix rules" counts the rules that were tried at least once on these words.

## 1. Tries that give nothing (Section 2.3)

    pangloss batch GRAMMAR words.txt --threads=1 --stats --cache X.cache --out stats.tsv
    pangloss stats GRAMMAR --cache X.cache --group object --wide --json

| | Turkish | Icelandic | Swahili | Cebuano | North Sámi | Tamil |
|---|---|---|---|---|---|---|
| tries of affix rules | 31,893 | 287,835 | 153,901 | 45,143 | 2,162,952 | 104,773 |
| share not applied | 96.1% | 96.9% | 97.3% | 98.7% | 96.0% | 97.8% |

## 2. Work in rootless branches and in synthesis (Section 2.3)

    pangloss batch GRAMMAR words.txt --threads=1 --work-columns --work-cap 60000000 --out plain.tsv
    HC_BRANCH_CENSUS=1 pangloss batch GRAMMAR words.txt --threads=1 --work-columns --work-cap 200000000 --out census.tsv

The census adds up the steps of each branch of the search and says whether a root was found in it. It is defined in `rust/crates/pg-rules/src/branch_census.rs`. In production code, `branch_census::enabled()` disables seven production optimizations (`HeadGate` — and transitively `RequiredRootGate` after #1907 — `early_root_check`, `eligible_prefix_ends`, `root_ends` / `affixed_non_head_kinds`, `AffixedMemo`, `SplitMemo`, and `CachedPrefixRoots`). Even on the four grammars below, the census runs are therefore not measurements of production PanGloss 0.57.0: Tamil rose by 1.80M non-production steps (+9.0%), while Turkish, Swahili, and Cebuano recorded fewer total steps than ordinary runs because disabling `early_root_check` removed its own lookup steps. On Icelandic and North Sámi it raised steps 14 and 11 times, so their shares are not used. Clean post-#1891 census numbers will replace this table after E1 repairs `branch_census`.

| Steps | Turkish | Swahili | Cebuano | Tamil | Icelandic | North Sámi |
|---|---|---|---|---|---|---|
| ordinary run | 556,089 | 981,534 | 463,515 | 20,078,571 | 1,928,406 | 29,182,272 |
| census run | 555,334 | 978,271 | 462,720 | 21,881,731 | 26,883,633 | 322,884,065 |
| analysis, assigned to a branch | 131,122 | 391,885 | 107,940 | 6,496,282 | | |
| analysis, not assigned | 196,410 | 278,324 | 128,664 | 15,073,585 | | |
| root lookups | 29,828 | 154,158 | 39,596 | 64,828 | | |
| synthesis | 197,974 | 153,904 | 186,520 | 247,036 | | |
| branches without a root: analysis | 30,013 | 259,336 | 43,060 | 3,644,371 | | |
| branches without a root: root lookups | 14,414 | 132,321 | 15,957 | 53,487 | | |
| **without a root, share of all steps** | 8% | 40% | 13% | 17% | | |
| not assigned, share of all steps | 35% | 28% | 28% | 69% | | |
| synthesis, share of all steps | 36% | 16% | 40% | 1% | | |

The unassigned steps may or may not belong to rootless branches. The true share therefore lies between the bold line and the sum of the bold line and the next one: 8% to 43% on Turkish, 40% to 68% on Swahili, 13% to 41% on Cebuano, and 17% to 86% on Tamil.

## 3. Instructions by part of the parser (Sections 3.1 and 3.4)

    valgrind --tool=callgrind --callgrind-out-file=N.cg pangloss batch GRAMMAR words-N.txt --threads=1 --work-columns --work-cap 60000000 --out N.tsv
    callgrind_annotate --threshold=100 --auto=no N.cg
    callgrind_annotate --threshold=100 --auto=no --inclusive=yes N.cg

Each grammar was run on its first word and on its first *n* words. The difference is the cost of parsing the other *n* − 1 words, without loading.

| | Turkish | Icelandic | Swahili | Cebuano | North Sámi | Tamil |
|---|---|---|---|---|---|---|
| *n* | 40 | 40 | 40 | 40 | 6 | 10 |
| instructions, 1 word | 2,277,900,098 | 2,129,847,238 | 3,573,448,070 | 15,320,474,421 | 5,570,933,444 | 7,335,302,818 |
| instructions, *n* words | 2,824,210,767 | 3,229,460,632 | 4,084,688,057 | 15,684,861,213 | 6,825,570,682 | 8,072,584,298 |
| deciding which rules to try, own code | 4.5% | 22.2% | 30.8% | 12.7% | 14.9% | 1.5% |
| required-slot test, with what it calls | 2.5% | 1.3% | 3.0% | 0.1% | 0.3% | 58.4% |
| preparing segments, with what it calls | 13.3% | 6.4% | 2.8% | 6.2% | 7.0% | 3.3% |
| full match, with what it calls | 13.3% | 12.2% | 15.0% | 9.3% | 39.5% | 4.8% |

"Deciding which rules to try" is the sum of the functions `apply_one_mrule`, `apply_one_mrule_uncounted`, `count_of` and `slots_rev` of the trail, `is_unifiable_with_priority_union`, `ana_affix_cached`, `analyze_cached_traced`, `ana_syn_fs`, `consume_attempt`, and the lookups in the tables of dead pairs and of edges. The lines overlap and must not be added.

In the run on all ten Tamil words the required-slot test made 2,965,651 comparisons for 852 forms, about 3,480 per form. With 47 phonemes and 21 segments in an average form, about 970 of them can differ. So the test seems to repeat the same comparisons for each template. An earlier count on 80 other random Tamil words had given 17% of the instructions for this test. A correction ([#1687](https://github.com/sillsdev/PanGloss/pull/1687)) made it dearer in the meantime.

## 4. The edge question before and after the category question (Appendix C, Table C1)

The change is issue #1842 and pull request #1891, merged on 2026-12-29 as squash commit `65560430c` (measured from pre-merge PR branch commit `e73c3904b`, the second version below). Both versions were compared with the parser without the change (its parser code is that of commit `78e6aa8ad`), on the same grammar file and word list for both sides. Instructions are callgrind counts inside the function that parses, without loading, one thread (`rust/tools/instruction-count.ps1`).

**Step-accounting caveat.** In `rust/crates/pg-rules/src/stratum/analyzer.rs`, `#1891` runs `dispatch_affix` before `self.tick()` and charges one work unit per dispatch set (`charge_refusal`) for all edge-refused rules rather than one tick per refused rule. Pre- and post-`#1891` step counts below are therefore not measured on the same accounting unit.

**First version: edge first.** Seven tests of the repository failed with it, so it is evidence about cost and nothing else. Readings were the same.

| | Words | Steps | Instructions before, in millions | after | Change |
|---|---|---|---|---|---|
| Turkish | 500 | −7.79% | 4,154 | 3,438 | −17.23% |
| Icelandic | 500 | −3.01% | 7,832 | 8,262 | +5.49% |
| Swahili | 500 | −0.55% | 5,827 | 6,058 | +3.96% |
| Tamil | 500 | −0.28% | 49,458 | 50,700 | +2.51% |

**Second version: category first** (PR branch commit `e73c3904b`, squash-merged as `65560430c`). Readings were the same, compared as multisets. On 37,586 random grammars, in 27,030 of which the change refused something, no reading was lost or added.

| | Words | Steps | Instructions before, in millions | after | Change |
|---|---|---|---|---|---|
| Turkish, an older grammar | 500 | −7.05% | 4,468 | 3,707 | −17.02% |
| Turkish, current grammar | 194 | −7.93% | 1,354 | 1,105 | −18.41% |
| Icelandic | 500 | −4.13% | 8,926 | 8,673 | −2.83% |
| Swahili | 500 | −0.54% | 5,827 | 5,744 | −1.41% |
| Tamil | 500 | −0.28% | 49,647 | 49,313 | −0.67% |
| Cebuano | 500 | −3.96% | 4,575 | 4,225 | −7.64% |
| North Sámi, heavy words | 20 | −1.17% | 14,581 | 14,609 | +0.19% |

The instruction counts were taken on pre-merge branch commit `e73c3904b`, before some small corrections from review, and were not repeated on the squash-merged commit `65560430c`.

**Why Icelandic became slower in the first version.** A callgrind profile of the whole process on the 500 Icelandic words, without the change and with its first version:

| | Without the change | Edge first |
|---|---|---|
| instructions, loading included | 9,847,978,505 | 10,277,460,172 |
| tries of an affix rule | 1,332,182 | 1,144,558 |
| edge questions asked | 236,253 | 1,474,368 |
| preparations of the segments of a form | 179,192 | 202,937 |

The edge therefore refused 187,624 of 1,332,182 tries, or 14%. The authors of the change report that the category refuses about 90%, and that the edge questions account for about 390 of the 430 million extra instructions. The paper's "a sixth" is 0.14/0.90. A second preparation of the segments was only a small part of the loss.

## 5. The table of all states (Section 3.3)

The source is the note `docs/research/memo-is-a-net-cost.md` in the repository. Elapsed time, one run each.

| | Words | Time | Words that reached the cap | Peak memory | Per word at the cap |
|---|---|---|---|---|---|
| Aweti, without the table | 44, cap 200,000 steps | 9,683 ms | 24 | 43.4 MB | 363 ms |
| Aweti, with the table | the same | 21,262 ms | 16 | 362.7 MB | 1,136 ms |
| Sena, without | 300, no cap | 1,647 ms | 0 | 92.0 MB | |
| Sena, with | the same | 1,604 ms | 0 | 92.0 MB | |

## 6. Three measures on the same releases (Section 5 and Appendix A, Table A1)

Change in the work of parsing from one released version to a later one, same words and same readings on both sides. "Processor" is the counter of retired instructions of an Intel i7-12700 under Windows, five rounds for each side. "Simulator" is callgrind on Linux, one round for each side. Steps are the parser's own count. Loading is not included.

| Releases | Grammar | Processor | Simulator | Steps |
|---|---|---|---|---|
| 0.41 to 0.42 | North Sámi | −5.02% | −5.04% | −0.01% |
|  | Swahili | −1.64% | −1.67% | −0.04% |
|  | Tamil | −16.14% | −15.98% | −0.77% |
| 0.47 to 0.48 | North Sámi | −8.80% | −9.63% | −13.08% |
|  | Swahili | −0.45% | −0.54% | −0.80% |
|  | Tamil | −8.51% | −8.96% | −9.45% |
| 0.51 to 0.52 | Cebuano | −42.53% | −42.17% | −34.58% |
|  | Icelandic | −7.34% | −7.25% | −5.85% |
|  | North Sámi | −41.99% | −41.92% | −41.83% |
|  | Swahili | −2.94% | −2.69% | −2.39% |
|  | Tamil | −10.54% | −10.42% | −4.76% |
|  | Turkish | −22.65% | −22.85% | −17.82% |
| 0.54 to 0.57 | Cebuano | +0.07% | −0.39% | −0.46% |
|  | Icelandic | +0.69% | +0.65% | 0.00% |
|  | North Sámi | +0.72% | +0.87% | 0.00% |
|  | Swahili | −9.91% | −10.04% | −6.54% |
|  | Tamil | 0.00% | −0.06% | 0.00% |
|  | Turkish | +0.02% | 0.00% | 0.00% |

| Distance from the processor, in percentage points | Simulator | Steps |
|---|---|---|
| mean | 0.20 | 2.98 |
| largest | 0.84 | 15.37 |
| comparisons within 3 points | 18 of 18 | 11 of 18 |
| right sign, where the processor moved by 1% or more | 12 of 12 | 12 of 12 |

Words: Tamil 325, Swahili 277, North Sámi 47, Turkish 629, Icelandic 113, Cebuano 517. The widest 95% interval of a processor figure is 1.6 points to either side (North Sámi, 0.51 to 0.52). The counter was checked on a loop of 4,000 million known instructions, where it read 4,001.9 million.

Processor instructions for one step in version 0.57.0:

| Turkish | Icelandic | Swahili | Cebuano | North Sámi | Tamil |
|---|---|---|---|---|---|
| 652 | 616 | 583 | 877 | 543 | 284 |

The distances were computed before rounding; from the rounded table the largest one for the simulator comes out as 0.83.

Limits: one processor, whole releases and not single changes, no loading and no memory. For each pair it was not checked whether a step stood for the same work in both releases. For 0.41 to 0.42 the change that explains the gain, #1290, was shown to leave the steps of every word unchanged.

## 7. PanGloss and the C# HermitCrab (Section 6 and Appendix B, Tables 4 and B1)

The source is [`tools/bench/results/2026-12-28`](https://github.com/sillsdev/PanGloss/tree/main/tools/bench/results/2026-12-28), folders `public-*`, and the section "Performance" of the main README. In each `results.csv` the row `comparator` is C# and the row `parse-only` is PanGloss.

| | Icelandic | Tamil | Swahili | Cebuano | Turkish |
|---|---|---|---|---|---|
| words started by C# | 269 | 14,334 | 6,705 | 7,044 | 11,089 |
| finished, C# / PanGloss | 261 / 269 | 14,250 / 14,250 | 6,683 / 6,683 | 7,039 / 7,039 | 11,066 / 11,066 |
| parsing time, C#, ms | 598,393 | 501,366 | 190,990 | 84,352 | 50,319 |
| pauses for memory, C#, ms | 414,514 | 260,298 | 118,898 | 61,932 | 30,178 |
| parsing time, PanGloss, ms | 77.182 | 2,200.787 | 1,028.712 | 892.713 | 732.901 |
| readings, C# / PanGloss | 413 / 419 | 6,349 / 6,349 | 8,181 / 8,181 | 12,984 / 13,110 | 14,791 / 14,740 |
| words with another number of readings | 0 of the 261 finished | 0 | 0 | 46 | 36 |
| of these, more in PanGloss / fewer in PanGloss | | | | 41 / 5 | 0 / 36 |
| of these, no reading in one of the two | | | | 1 | 8 |

The pauses are counted from the start of the program, so they include a little of the loading. Factors are rounded down to two figures. The three last lines were counted from the output that the benchmark keeps for each word, which is not in the repository. The comparison of the readings below was made with one grammar file for both parsers, and it gives the same numbers for those 82 words, so the difference lies in the parsers and not in the conversion of the grammar.

**The readings themselves** were compared on 2026-12-29 for Turkish and Cebuano, on all words of both lists. A reading was taken as the sequence of its roots and affixes, and the readings of a word as a multiset. PanGloss was version 0.57.0. The C# parser was a development build (Machine commit f444ec0d), which gives the same totals of readings as the released 3.9.8.

| | Turkish | Cebuano |
|---|---|---|
| words tried | 11,089 | 7,044 |
| skipped by both parsers | 23 | 5 |
| the same readings | 11,030 | 6,993 |
| other readings | 36 | 46 |

| Cause | Turkish | Cebuano | How it was shown |
|---|---|---|---|
| A. C# leaves the variable of a harmony rule unfilled when the changed sound has no value for that feature, and an unfilled variable matches anything | 34 | 0 | an invented grammar; in an experimental C# build that fills the variable, the extra readings of the 34 words are gone |
| A and C together | 2 | 0 | by examination of the words |
| C. a class of sounds listed by its members: C# uses the features that the members share, PanGloss the listed sounds only | 0 | 6 | an invented grammar |
| D. C# tests the environment of an affix or root at each piece when it is split ([machine#630](https://github.com/sillsdev/machine/issues/630)) | 0 | 40 | an invented grammar; a C# build with a correction gives the readings of PanGloss on all 40 |

Of the 8 Turkish words that PanGloss does not read, 7 have cause A and 1 has A and C. The experimental build for A is not a correction to use, because it loses readings on other words.

Limits. The comparison leaves out the written form that each parser reports for a reading, which often differs in Turkish because the C# parser reports an unfilled vowel as several possible letters. Tamil, Swahili and Icelandic were compared by the number of readings only. Nobody who knows Turkish has judged the extra C# readings one by one. The conformance suite's rulings of 2026-12-29: A is a defect in C# (machine#746); on C the C# parser is right and PanGloss changes (PanGloss#1895).

## 8. The example with the released C# parser (Section 2.1)

`paper-example/csharp-output.txt` was made on 2026-12-29 with the published package `SIL.Machine.Morphology.HermitCrab.Tool` 3.9.8 from nuget.org. The output is identical, apart from the parse times, to that of the development build used for the first draft.

## 9. The required-slot test, on and off (Section 5, Table 3)

One program, with the test switched off by the environment variable `HC_RSL=off`. A plus means that the parser works more without the test. There were two trials on the processor's counter. The second one, of 2026-11-12, replaces the instruction counts of the first, but the steps were published only for the first ([#240](https://github.com/sillsdev/PanGloss/issues/240)). Both had a limit on the work per word. The second trial and the simulator run are described in the repository's [note on the weights of the work count](https://github.com/sillsdev/PanGloss/blob/main/docs/research/parse-cost-weights-history.md), under "Mechanism trial".

| Trial | Unit | Sena | Swahili | Mbugwe | Aweti | Amharic | Indonesian |
|---|---|---|---|---|---|---|---|
| second, five rounds | processor instructions | +2.46% | +3.68%, not resolved | +6.02% | +17.29% | +3.24% | +0.01% |
| first, two rounds | steps | −0.63% | −5.22% | +1.98% | +2.34% | | |
| simulator, 323 Swahili words | instructions | | +2.6% | | | | |
| simulator, the same run | steps | | −6.4% | | | | |

The 95% interval for Sena is 2.25% to 2.68%, so the steps have the wrong sign there. On Swahili the grammar takes about five times as long to load as the 77 words take to parse, so the processor's figure only suggests that the test saves something. The simulator, which counts instructions and steps in one run, shows the wrong sign there too. On Indonesian the test changes nothing. The first trial had read the change on Amharic as noise, because its threshold was too wide. These step counts cannot be compared with those of #77, which came from other word lists.

## 10. Results of Section 3 in full

The figures behind "What it brought, and where it stops", in the order of Sections 3.1 to 3.5.

**Look ahead.** On 1,953 North Sámi words, asking whether a root can end at a compound split *before* the rest of the word is matched, and not after, saved 53.4% of all steps ([#673](https://github.com/sillsdev/PanGloss/pull/673)). On nine long compounds of the same language the instructions fell by 67.8% in the simulator and by 64.5% on the processor. On the other grammars the steps fell by at most 3.7%. The instructions fell by 2.8% on 70 Indonesian words and changed by at most 0.4% on 40 words of each of six other grammars. A second test asks whether a root plus permitted affixes can fill a compound member. For 582 words of a small fusional grammar with affixes allowed inside compounds, the parser needs 658.8 million steps without the test and 8.04 million with it ([#1678](https://github.com/sillsdev/PanGloss/pull/1678)). That factor of 82 is not the work of one test, because the switch turns on four parts together, one of them a table of the kind described in Section 3.3. The affixes inside compounds were allowed only for this measurement and gave no word of the list a new reading. With them forbidden the list takes 6.72 million steps. A test for required template slots, the counterpart of the tense question in Section 3.1, saved 5.2% of the steps on Sena, 6.4% on Amharic, 8.9% on the Mbugwe words that finished and 21.3% on Aweti, and changed nothing on Indonesian ([#77](https://github.com/sillsdev/PanGloss/pull/77)). On the example grammar we can switch that last test off in PanGloss itself: the 40 words then take 42,826 steps instead of 42,422, with the same readings. The verb *sapanamita*, which has its tense suffix, takes slightly fewer steps without the test (655 against 664).

The test also runs on live states, where it is pure cost. In the C# parser, asking whether any root occurs anywhere inside the form raised the counted work on Sena by 7.7% ([machine#572](https://github.com/sillsdev/machine/pull/572)). In work on the C# parser, a bar of 30% led us to reject a lexicon test because only 23.5% of the counted work, taken over all grammars of that time together, was dead ([machine#601](https://github.com/sillsdev/machine/issues/601)).

In the C# parser a lexicon test for compounds was rejected because the most it could save was about 2% of the word copies and 9% of the matcher's work, counted on the heaviest Sena word ([machine#585](https://github.com/sillsdev/machine/issues/585)). A test of the same kind, placed ahead of the match, later saved 53.4% of the steps on North Sámi, which has far more compounds.

**One stand-in.** Dropping redundant restored segments saved 34.8% of steps on Mbugwe ([#875](https://github.com/sillsdev/PanGloss/pull/875)). As merged, that change was not exact: the old analysis had found some readings by accident, through an unrelated rule, and the new one no longer did. A later change finds them again. Another change ([#237](https://github.com/sillsdev/PanGloss/pull/237)) contains two rules of this kind, one of which chooses once in a run of equal optional segments. It saved between 87.7% and 99.5% of the steps on three constructed words and did not change them on a fourth. On 3,180 real Cebuano words the steps fell by 1.1%, and instructions were not counted. Its gain lies in $c$, because one pattern could be laid over such a run in a great many ways inside a single try.

Merging the orders in which independent rules are undone could have saved at most a factor of 1.14 of the work of undoing affixes on the grammar we measured, and by our estimate about 1.05 of the total on heavy words. It would also have lost readings, since each order is a reading of its own here. We did not build it. A stand-in also makes every reader of the form more difficult to write. PanGloss has a second mark beside *(t)*, which stands for any number of *t*, because a deletion may have applied again and again in one place. One routine that took this mark to mean "one *t* or none" lost a reading until it was corrected ([#1687](https://github.com/sillsdev/PanGloss/pull/1687)).

It is also worth reading a stand-in wrongly on purpose. When the model treats an optional segment as always present in the lexicon, 101 of 1,662 random strings get wrong readings. Only 223 of the strings have a reading at all, so this is a large share of the ones that can show an error. The shortest example is the plain root *kisa*. The other two guards that were removed on purpose, the key and the last segment, were tested on the same 1,662 strings.

**Once each.** Caching `(rule, shape)` transitions in `ShapeGraph` (a bounded per-word table that discards features and trails, leaving syntactic unification, rule counts, and recursion outside the cached entry; [#481](https://github.com/sillsdev/PanGloss/issues/481)) reduced work steps in the v0.35.0 sweep on the Tamil heaviest-24 variant (750M to 114M), the Tamil core list (20.2G to 13.2G), the base core (11.7G to 9.9G), and Mbugwe (7.79G to 4.95G); instructions fell by 13% to 85% on the heaviest Tamil grammars and about 3% to 85% elsewhere, with a +0.78% regression on one light grammar (source: `docs/research/optimization/README.md`). Keeping the results of compound rules per form halved the counted steps on 617 North Sámi words, from 656.4 to 327.3 million steps ([#1693](https://github.com/sillsdev/PanGloss/pull/1693)). Recognising equal results of a single rule saved 24.3% of the steps on 500 heavy North Sámi words. On Swahili the steps fell by 1.4%, and on Tamil they did not change ([#1541](https://github.com/sillsdev/PanGloss/pull/1541)). Keeping root searches per form saved 21.3% of the steps on Sena and at most 1.2% on the other grammars ([#96](https://github.com/sillsdev/PanGloss/pull/96)). The merged changes were not counted in instructions. The prototype of the first one was: 2.49 times fewer on 30 North Sámi words ([#1685](https://github.com/sillsdev/PanGloss/issues/1685)). Where the steps hardly moved, a small gain is possible, and so is a small loss, because the cost of building keys shows up as dearer steps and not as more of them.

The obvious design, one table for all states, did badly in an early trial. On 44 Aweti words, with a cap of 200,000 steps per word, the run took 21.3 s with the table and 9.7 s without it, and the peak of memory rose from 43 to 363 MB. The two runs did not do the same work, because with the table eight more words finished within the cap. For words that reached the cap either way, each step had become about three times dearer. On a second grammar, Sena, the table was 2.6% faster and used no more memory. The key had to be built at every lookup, hit or miss, and that cost was not recovered on Aweti. These figures are elapsed times.

**At load.** Listing affixes by edge segment saved 11.8% of steps on Cebuano and at most 4.9% on four older grammars ([#95](https://github.com/sillsdev/PanGloss/pull/95)). Working out at load which rule can never follow which other rule had an extreme effect on 11 words of a draft Swahili grammar with several entries per affix, from 256.7 to 0.45 million steps. On the Swahili grammar in use the steps fell by 0.12% ([#587](https://github.com/sillsdev/PanGloss/pull/587)). Instructions were not counted for either change. An index removes refused tries, which are cheap, so here the steps may overstate the gain. There is more to gain. In version 0.57.0 the code that decides which rules to try takes 31% of the instructions on 39 Swahili words and 22% on 39 Icelandic words, because it still visits each rule to find that it is excluded. These are upper limits on what a complete index could save.

Everything known at load could in principle be compiled into one automaton (Kaplan and Kay 1994). We made one such trial, on the Sena grammar. The composed network was 50 times smaller than a hand-built one and about 1,300 times slower to apply, because its loops kept many paths open. This says little about composition as such, but it does show that size does not predict speed. Load time is also paid by the user who wants to parse a single word. One look-ahead test added 10% to 16% to the load instructions of a grammar that uses it.

If each row of a table is a string of bits with one bit per rule, combining rows takes one machine operation for every 64 rules.

**Cheap first.** A filter for sound rules, which asks whether the target and both contexts fit anywhere, lowered instructions by 27.7% on Cebuano, 12.7% on North Sámi, 10.3% on Turkish and 1.0% on Tamil, and on all six grammars of this file by some amount ([#1694](https://github.com/sillsdev/PanGloss/pull/1694)). The samples were 60 words per grammar, and 12 for Tamil. An earlier version of the change was checked on 4,000 random grammars with words of at most three letters, where all of its 949,343 refusals were right. Asking whether an affix pattern could match at all, before computing how, lowered instructions by 84.9% on the 24 heaviest words of a Tamil list, 4.0% on Swahili and 0.3% on Sena, counted by the processor itself ([#585](https://github.com/sillsdev/PanGloss/pull/585)).

**Constant-factor engineering (outside the five strategies).** A faster hash function brought between 16.3% and 47.7% on six grammars ([#123](https://github.com/sillsdev/PanGloss/pull/123)), although not one step count changed.

Storing the results of single comparisons in a table raised the instructions by 0.73% and 0.85% on two Tamil word lists. A comparison costs about as much as a lookup, and half of the lookups found nothing.

**What the strategies need from each other.** The facts settled at load supply the look-ahead tests: which material a rule adds, on which side, and which features it writes. Stand-ins make every test harder, because each must read optional and repeatable segments correctly. In PanGloss at least six pieces of code answer the question "can this pattern stand here, over optional and repeatable segments?", each in its own way, and the lost reading mentioned in Section 3.2 came from one of them. One shared and well-tested routine would be safer. Whether it would also be faster has not been measured.

## What a reader cannot repeat

The grammars of sections 1 to 4 change daily, one of them is not public, and the word lists are not all public. A published version should repeat sections 1 to 4 on public grammars at a named release, with their word lists.
