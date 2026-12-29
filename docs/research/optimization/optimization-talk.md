---
marp: true
theme: pitch
paginate: true
header: ''
title: Five ways to search less
description: How a parser that undoes the rules of a grammar was made faster, and how each speedup is checked
style: |
  /* A talk has fewer words on a page than the pitch, so its text and figures are larger and its margins smaller. */
  section { font-size: 25px; line-height: 1.45; padding: 100px 48px 52px; }
  section h1 { font-size: 48px; margin-bottom: 20px; }
  section p { margin-bottom: 14px; }
  section header { left: 48px; top: 46px; font-size: 17px; padding: 3px 14px; }
  section::after { font-size: 15px; right: -18px; bottom: -32px; }
  section img { display: block; width: 984px; max-width: none; margin: 0 -12px; }
  section.tall img { width: 940px; }
  section small { display: block; font-size: 19px; line-height: 1.4; }
  section .idea p { font-size: 28px; color: var(--accent); margin-bottom: 18px; }
  section .duo { display: grid; grid-template-columns: 1fr 1fr; gap: 18px; margin-top: 14px; }
  section .duo p { margin: 0; background: var(--paper); border-radius: 14px; padding: 14px 20px; font-size: 23px; line-height: 1.4; }
  section .duo strong { display: block; font: 600 31px/1.25 var(--sans); color: var(--accent); }
  section .duo p + p strong { color: var(--ink); }
  section.tall .duo p { font-size: 21px; padding: 10px 20px; }
  section .word { font-size: 22px; gap: 14px; margin: 14px 0 30px; }
  section .word span { padding: 18px 26px 16px; }
  section .word span b { font-size: 44px; margin-bottom: 10px; }
  section .word span i { font-size: 22px; }
  section .formula p { font: 400 60px/1.2 var(--serif); text-align: center; margin: 14px 0 34px; }
  /* pages without a figure */
  section.large { font-size: 29px; }
  section.large ul { margin-bottom: 26px; gap: 18px; }
  section.large.cards2 li { font-size: 25px; line-height: 1.4; padding: 22px 26px; }
  section.large.cards2 li strong:first-child { font-size: 30px; }
  section.large ol { margin-top: 18px; padding-left: 36px; }
  section.large ol li { margin-bottom: 30px; }
  section table { font-size: 24px; margin: 10px 0 20px; }
  section.large table { font-size: 27px; margin: 14px 0 30px; }
  section th, section td { padding: 11px 14px; }
  section.large th, section.large td { padding: 17px 16px; }
  section td:not(:first-child), section th:not(:first-child) { text-align: right; }
  section.cover { padding: 84px 72px; }
  section.cover h1 { font-size: 78px; max-width: none; }
  section.cover p { font-size: 30px; max-width: 800px; }
  section.cover h6 { font-size: 20px; }
  section.cover .scripts { width: 900px; right: auto; left: 72px; bottom: 190px; justify-content: flex-start; }
  section.cover .scripts span { font-size: 54px; line-height: 1.6; padding: 8px 28px 12px; }
---

<!-- _class: cover -->
<!-- _paginate: false -->

# Five ways to search less

How a parser that takes words apart was made faster, and how we check that no reading is lost.

<div class="scripts"><span>ne</span><span>mat</span><span>kisa</span><span>ka</span><span>si</span></div>

###### John Lambert and John Maxwell<br>Slides for the paper of the same name (draft) · PanGloss · December 2026

<!--
The paper is optimization-paper.md in the same folder. It has the conditions, proof sketches, algorithms, sources and all figures quoted here.

The five boxes are the pieces of the example word nemakisakasi.
-->

---

<!-- header: The problem -->

# Undoing a word means guessing

The parser gets *makisa* and must find out how it was built. It tries to undo every rule of the grammar. Most tries lead nowhere.

![The search for makisa: nine rules are tried on the state ma(t)kisa and only the compound rule fits; it leads to the root kisa, and running the rules forwards gives makisa again](paper-figures/fig-1-search.svg)

<!--
PanGloss is a Rust version of HermitCrab, the parser that linguists use to test the grammars they write. If the parser returns nothing, the linguist concludes that the grammar is wrong. A reading lost for the sake of speed therefore misleads the person who relies on it.

In the picture, a t may have been lost before k, so the parser writes ma(t)kisa. Nine rules are tried on that form. Eight fail. The compound rule fits and splits off the root mat, and what is left, kisa, is a root too. Then the rules are run forwards, to check that they give makisa.

On six real grammars, with 40 random words each, between 96% and 99% of the tries of affix rules gave nothing.

The four letters come back two pages further on.
-->

---

<!-- _class: large -->
<!-- header: The example word -->

# An example word

<div class="word"><span><b>ne-</b><i>my</i></span><span class="root"><b>mat</b><i>stone</i></span><span class="root"><b>kisa</b><i>net</i></span><span><b>-ka</b><i>plural</i></span><span><b>-si</b><i>in</i></span></div>

In this invented language *t* is dropped before *k*. "In my stone nets" is ***nemakisakasi***.

It has six readings, one for each order of adding the affixes.

A model parser without any strategy needs **20,885 comparisons**.

<!--
All examples come from one invented grammar with nine roots, a handful of affixes and one sound rule. We parsed 40 words with the released C# HermitCrab 3.9.8, with PanGloss 0.57.0 and with a model parser written for the paper. All three gave the same 74 readings.

The model parser exists because the released program has no option to switch most of the strategies off. Its numbers show how the strategies behave. They are not measurements of PanGloss.

A reading is a derivation: the roots, the rules, and the order in which the rules apply.

This word returns with strategy 3 and at the end. The other pictures use shorter words from the same grammar.
-->

---

<!-- _class: cards2 large -->
<!-- header: The cost -->

# Four numbers make up the work

<div class="formula">

*T* = *D* · *m* · *r* · *c*

</div>

- **D: different states** Look ahead (1), one stand-in for many (2)
- **m: visits to each state** Do each piece once (3)
- **r: rules tried per visit** Settle at load (4)
- **c: cost of one try** Cheap question first (5)

Each strategy lowers one of the four.

<!--
T is the work of taking a word apart. Loading, the forward check and memory are left out.

With these averages the formula holds by definition. It cannot predict a time. It sorts ideas: which number does a proposed speedup lower, and how large is that number now?

D and m can grow exponentially with the word and the grammar. r is at most the number of rules. c grows with the length of the form.

For makisa without any strategy the model counts D = 14, m = 1.36, r = 6.63 and c = 4.13, together 520 comparisons.
-->

---

<!-- header: Strategy 1 · fewer states -->

# Look ahead

<div class="idea">

Do not enter a state from which no reading can follow.

</div>

![Before: ten states are visited for matpilu, eight of them dead. After: the lexicon is asked first, and two states remain](paper-figures/fig-2-look-ahead.svg)

<div class="duo">

**−53.4% steps** on 1,953 North Sámi words, by asking early whether a root can end here.

**Where it stops** On the other grammars it saved at most 3.7%. The question costs work everywhere.

</div>

<!--
matpilu is "stone fish". Five of its six splits have a left part that is not a root. One question to the lexicon, asked before the rest is searched, removes them. As a verb the word would need a tense suffix, and it has none.

It is safe if a "no" is certain. The test may say "maybe" too often. It may never say "no" to a state below which there is a reading.

A step is PanGloss's own count: roughly one small operation of the matcher or of a lookup.

Another test of this kind, for required slots of a verb template, paid when it was introduced. It has since become dearer. In version 0.57.0 it takes 58% of the instructions spent on nine random Tamil words. A look-ahead has to be measured again when the grammar or the test changes.

Source: section 3.1 of the paper, #673 and #77.
-->

---

<!-- header: Strategy 2 · fewer states -->

# One stand-in for many

<div class="idea">

When many forms would be treated alike, carry one that stands for all.

</div>

![Before: four forms of makisaka, each with its own search, 52 states. After: one form with two optional t's and one search, 21 states](paper-figures/fig-3-stand-in.svg)

<div class="duo">

**−34.8% steps** on Mbugwe, by dropping restored sounds that were redundant.

**Where it stops** At first that change lost some readings. A later change finds them again.

</div>

<!--
makisaka is "stone nets". A t may have been lost before either k. The brackets mean "may or may not be there". The lexicon settles the first t when it finds mat, and the second when it finds kisa.

The idea is Maxwell's (1994), and HermitCrab has had it from the start. What the brackets gain by themselves is not measured, since the parser was never without them.

It is safe if every operation of the parser treats the stand-in as all the forms it represents. That makes every reader of the form harder to write. One routine took a mark for "any number of t" to mean "one t or none", and lost a reading until it was corrected.

Mbugwe is a Bantu language.

Source: section 3.2, #875 and #1687.
-->

---

<!-- _class: tall -->
<!-- header: Strategy 3 · fewer visits -->

# Do each distinct piece once

<div class="idea">

When different paths reach the same state, solve it once.

</div>

![Left: a tree of nineteen visits for nemakisakasi. Right: the same search as a graph of nine states with the same six paths](paper-figures/fig-4-once-each.svg)

<div class="duo">

**Half the steps** on 617 North Sámi words, by keeping the results of compound rules.

**Where it stops** One table for all states: 21.3 s, against 9.7 s without it (44 Aweti words).

</div>

<!--
The parser may remove ne- first or -si first. Both ways lead to the same form with the same affixes used up. The six derivations are still the six paths through the graph on the right.

It is safe if the key under which an answer is stored contains everything the work depends on. A search that was cut off by a limit is incomplete and must not be stored.

The times for the table of all states are elapsed times of single runs, with a cap on the work per word. The peak of memory rose from 43 to 363 MB. More words finished with the table. On Sena, a second grammar, the table was 2.6% faster at equal memory.

Tables seem to pay on particular pieces that are both repeated and expensive.

Aweti is a Tupian language, Sena a Bantu language.

Source: section 3.3, #1693.
-->

---

<!-- header: Strategy 4 · fewer rules -->

# Settle at load what the grammar decides

<div class="idea">

If the answer does not depend on the word, work it out once, at load.

</div>

![Before: nine rules are tried on pilusi and seven fail. After: a table made at load lists the affixes by first and last segment, and only -si and the compound rule are tried](paper-figures/fig-5-at-load.svg)

<div class="duo">

**256.7 → 0.45 million steps** on 11 words of a draft Swahili grammar.

**Where it stops** On the Swahili grammar in use the same change saved 0.12%.

</div>

<!--
pilusi is "in a fish". -ka only comes off a form that ends in a. That is known before any word is seen. So each affix is listed under the segment that it needs at its edge.

It is safe if the list contains every rule that could apply. When the last segment is optional, it has several possible values, and the rows of all of them have to be joined. That is easily overlooked in code.

The change in the left box works out at load which rule can never follow which other rule. The draft grammar had several entries per affix.

An index removes tries that are refused early, and those are cheap, so steps may overstate its gain. Load time is also paid by the user who wants to parse a single word.

Source: section 3.4, #587.
-->

---

<!-- header: Strategy 5 · cheaper tries -->

# Ask the cheap question first

<div class="idea">

Most tries fail, so make failing cheap.

</div>

![Before: every try of -ka and -si on pilusi reads all six segments. After: the failing try reads one segment, the successful one two and then six](paper-figures/fig-6-cheap-first.svg)

<div class="duo">

**−27.7% instructions** on Cebuano, by asking first whether a sound rule fits anywhere.

**Where it stops** On Tamil the same filter saved 1.0%. A try that passes pays for both questions.

</div>

<!--
To undo -ka on pilusi, a general matcher reads the whole form and finds at the end that there is no ka. The last segment alone settles it.

The formula in the figure: a is the cost of the cheap test, b the cost of the full match, p the share of the tries that pass the cheap test. In the example a failing try becomes six times cheaper and a successful one a third dearer.

It is safe if a "no" is certain, as in strategy 1.

The order of several cheap questions matters too. In a change that is not merged yet, asking about the edge first and the category second cost instructions on three of four grammars, and the other order saved them on three.

The instructions were counted by a simulator, on 60 Cebuano and 12 Tamil words.

Source: section 3.5, #1694.
-->

---

<!-- header: All five -->

# The gains overlap

![Comparisons for nemakisakasi in the model parser: 20,885 with no strategy, then 6,305, 1,186, 839, 442 and 423 as the strategies are added](paper-figures/fig-7-all-five.svg)

Over all 40 example words the five together divide the model's work by **24.8**. Multiplying their separate gains would promise **155**. So a speedup has to be assessed on the parser as it is.

<!--
All rows give the same six derivations.

The order here differs from the order of the pages. Stand-ins come first, because they shrink all later counts. We tried only this order.

A state that is never entered needs no index, no table and no cheap test. The last strategy saves 60% of the work when it is used alone, and 5% as the fifth.

The numbers come from the model parser with its tiny grammar. Such percentages should not be expected elsewhere.

Source: section 4.
-->

---

<!-- _class: cards2 large -->
<!-- header: The same readings -->

# How we check that nothing is lost

- **Say why it is safe** If its condition holds, no reading is lost.
- **Compare** The same readings before and after a change.
- **Try odd grammars** Small random ones, change on and off.
- **Break it on purpose** Remove the condition. A test should fail.

The arguments are sketches. Not every change was compared on every word.

<!--
The rule is to compare the readings after each change with those of the version before, on every grammar we have. It was not always followed to the letter. Some changes were compared on samples, and some words did not finish. Section 5 of the paper names them.

The run on random grammars also has to report how often the change acted.

The arguments are sketches at the level of the search. For the code itself we have tests and not proofs, and strategy 2 shows that code can fail to do what the argument assumes.

"Lost" is said of words that finish. The parser stops a word that exceeds a limit on work or memory, and a speedup can move a word to the other side of such a limit.

In the C# parser one proposed root test gave a wrong "no" 334,508 times on Mbugwe. It was found by recording the refusals without acting on them.

Source: sections 5 and 6.
-->

---

<!-- _class: large -->
<!-- header: How we measure -->

# A step count alone can mislead

| What changed | Steps | Instructions |
|---|---|---|
| Tamil, between two releases | −0.8% | −16.1% |
| Six grammars, a faster hash function | 0% | −16.3% to −47.7% |
| Swahili, a look-ahead switched off | −6.4% | +2.6% |

Steps are our own count, the same in every run. But a step costs about 284 instructions on Tamil and 877 on Cebuano. So the size of a gain has to be read from instructions.

<!--
The first row is a comparison of two released versions of PanGloss.

In the last row the steps point the wrong way. Without the look-ahead for required slots the parser took fewer steps, and the processor had more to do. That is one run on 323 Swahili words, with the instructions counted by a simulator.

The simulator counts exactly and does not depend on what else the computer is doing. In 18 comparisons of released versions it stayed within 0.84 percentage points of the processor's own counter. A single filter can be further off: for one we found a gap of 3.3 points.

Results that are small, surprising or about the overhead of a filter should be checked by processor time as well.

Many results in the paper were counted in steps only. We keep them, name their unit, and mark those that a reader might take for "no effect".

Source: section 5 and appendix A.
-->

---

<!-- header: Against the C# parser -->

# Two whole programs, side by side

| Grammar | Words | C# HermitCrab | PanGloss | Faster by |
|---|---|---|---|---|
| Icelandic | 269 | 598 s | 0.077 s | about 7,700 times † |
| Tamil | 14,334 | 501 s | 2.2 s | 220 times |
| Swahili | 6,705 | 191 s | 1.0 s | 180 times |
| Cebuano | 7,044 | 84 s | 0.89 s | 94 times |
| Turkish | 11,089 | 50 s | 0.73 s | 68 times |

These factors are not the gain of the five strategies. Readings differ on 36 of 11,066 Turkish and 46 of 7,039 Cebuano words. For the others only their number was compared.

<small>† Other programs were busy during that C# run. Parsing only, eight cores each. PanGloss 0.57.0, C# 3.9.8.</small>

<!--
PanGloss 0.57.0 and the C# HermitCrab 3.9.8, five public grammars with their public word lists, night of 28 December 2026. A PanGloss time is the median of five runs, a C# time is one run.

On Icelandic the C# program had started 269 of 9,588 words when its ten minutes ran out. PanGloss was timed on the same 269. The C# program stood still to clean up memory for between 52% and 73% of its parsing time. A few words in each list did not finish in C#.

The factors cover the whole programs, with their languages, data structures, use of memory and threads. The C# parser also uses some of the same strategies.

Readings were compared on the words that both programs finished, 11,066 for Turkish and 7,039 for Cebuano. 34 of the Turkish differences go back to a defect in C#, and 40 of the Cebuano ones to a known defect in C#. On 6 Cebuano words, and in part on 2 Turkish ones, PanGloss is wrong and will change. For Tamil, Swahili and Icelandic only the number of readings was compared. It was the same for every word that was compared.

Random tests on invented grammars found further cases in which PanGloss misses a reading that C# gives.

Source: section 6 and appendix B.
-->

---

<!-- _class: large -->
<!-- header: Next -->

# What comes next

1. **Switch each strategy off in the real parser.** So far only the model can do that.
2. **Measure the stand-ins** against separate forms.
3. **Count before building.** How large is the number to be lowered?

Paper, example grammar and data: [docs/research/optimization](https://github.com/sillsdev/PanGloss/tree/main/docs/research/optimization)

<!--
The first point is the experiment that would be the best evidence for the paper: one test-only build, the same words, in steps and in instructions.

For the third point the paper has a table with one row per strategy: what to count, when to build, when to stop, and how to test safety.

We sorted a record of 414 changes, measurements and rejected ideas. 240 fall under the five strategies, and 74 of those were rejected, closed, removed or replaced. In most of the cases we describe, the number to lower was already small, or the test cost more than it saved. Both can be measured before anything is built.

Source: sections 3.6, 5, 6 and 9.
-->
