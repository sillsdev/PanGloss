# Stems guessing, wildcard synthesis and the suggest tiers: what was tried

Report 28 in the spell-checking research series, written 2026-12-14. It records what PanGloss tried
for unknown words between v0.39.31 and v0.40.0, what failed and why, and what prior art says about
the next step. It covers three pieces of work:

- `stems`: guessing a stem and its inflection classes for a word the lexicon does not have
  (#1256, #1271).
- `suggest`: the phonetic tiers 0.5 and 1.5 (#1188, PR #1229).
- `suggest` with a cost table: edit 1 before edit 2 (#1259, PR #1266).

Series convention: `[M]` = measured by the cited work, `[S]` = derivation shown here, `[A]` = carried
from a cited source. **This report measured nothing itself.** Every `[M]` is taken from an issue, a
pull request or a worker's report on it. Wall times are from a loaded Linux box and are diagnostic;
instruction counts are callgrind on Linux unless the text says Windows.

Grammars are named by their lane codes (tam, swh, sme). Example forms are invented.

---

## Verdict up front

1. **The engine now guesses stems.** Report 27 said an unseen stem "remains unreachable". Since
   #1269 (merged 2026-12-14) that is no longer true: `stems` strips the affixes the grammar can
   strip and tests what is left under every inflection class.
2. **The guess is exact and costs about 2.4x a request that does not guess** (tam, wall time)
   `[M]`. Four fifths of that cost is synthesis repeated once per class.
3. **Two shortcuts failed.** Grouping classes ahead of time found almost no groups on the one
   grammar measured. Relaxing the class gates to rule words out early changed answers on all three
   grammars tested; only swh is a clean count, since the tam and sme counts include words cut by
   the deadline.
4. **The reason is one rule, stated in section 3:** a class gate on an allomorph is not a filter.
   It decides which allomorph wins. Any future shortcut has to respect that.
5. **One exact saving has landed and one is in progress.** The shared rule cache landed as #1280
   (2026-12-14); the recorded-allomorph gate test is in progress. A third, one synthesis pass for
   all classes, has an approved plan (three review rounds, plan r4, 2026-12-14) and no code yet.
6. **The phonetic tiers are cheap at edit distance 1 and not yet at edit distance 2**: +34% per
   request on tam `[M]`, from 3 requests. The likely cause is the tier 1.5 mixed list, not an eager
   build (section 5). PR #1229 is held until a measured fix brings it under 10% or the owner
   decides.

---

## 1. What `stems` does now

For a word with no parse, the guess runs the analysis rules with no lexicon lookup, which leaves a
set of *analysis words*: the forms that remain after the grammar has un-applied affixes and
phonology. For each analysis word it tries one *wildcard root* per inflection class. A wildcard
root has the class's features and the analysis word's own shape. The engine synthesises the word
forward from that root and keeps the class if the result is the word that was typed.

The answer is one choice per stem, each with its ranked list of classes. `complete: false` marks an
answer that a limit or the deadline cut short. The owner's rule for #1256 is that the list holds
every choice the engine can find, ranked, in a stable order, and says so when it was cut.

Facts about the implementation that later sections rely on:

- The wildcard roots are built once per lexicon revision. That is a compiled artifact of the
  lexicon, not a memo. The PanGloss lead's rule is "build once per revision is structural, not a
  memo", taken from the owner's memoization rules of 2026-11-25. It is a lead decision and not a
  new owner approval; no repo document records the owner rule itself, and
  `docs/research/optimization/README.md` ("Owner policy on memos") states the lead's reading.
- A request tries at most 512 (analysis word, class) pairs. Past that the answer reports
  `classes_capped`.
- The class loop holds no result across classes. The only shared state is the work budget.

### What #1256 fixed `[M]`

Before #1269, `stems` on an unknown word mostly offered the whole word as the stem. The table
compares the same word lists before and after, at limit 5.

| grammar | words | stems before | stems after | whole-word share of stems, before | after |
|---|---|---|---|---|---|
| tam | 315 | 241 | 600 | 97% | 38% |
| swh | 435 | 435 | 1,330 | 100% | 31% |
| sme | 500 | 499 | 1,224 | 99% | 40% |

No word lost a choice. The same change stopped rebuilding the wildcard parser on every request:
20 one-word requests went from 5.6 s to 1.3 s.

### What it costs `[M]`

On 50 requests of 40 words each (tam, about 16% of the words unknown), v0.39.31 took 8.4 to 8.9 s
and the #1269 head 20.2 to 21.5 s. v0.39.31 answered `unavailable` for an unknown word, so it is a
floor and not a like-for-like baseline.

The profile of one unknown word (#1271 diagnosis, tam):

| measure | value |
|---|---|
| instructions per unknown word | about 129 M (about 40 ms) |
| share spent in synthesis | 81% |
| share spent in analysis | 17% |
| class syntheses per word | 181 |
| class syntheses per analysis word | 24 |
| syntheses that produce a word | 16% |
| words produced, and distinct among them | 720, 95 (7.6x repeated) |
| syntheses that die at a gate before any pattern match | 26% |

So most of the cost is the same pattern matches and the same rewrites, run once per class on the
same shape.

### Two other word sets (counts only) `[M]`

- **vern's 8,979-word tam set is synthetic** (diag-1271-wholeword, 2026-12-14). It holds 8,979
  distinct words built from 3,019 lemma forms, each a bare lemma or a lemma with a case ending
  glued on at random (source: vern PR #295, `integration-fixture.mjs`). It is not a real-text
  benchmark. On v0.40.0, 85.5% of its choices are whole-word, and 300 of its words gave 122 `none`
  (41%), 62 accepted and 116 with choices, 116 of 139 choices whole-word (83%). That is why the
  section 1 sweep shows 31% to 40% whole-word on real corpus words and vern shows 85.5%: a glued-on
  random ending cannot be a real suffix chain, so only the zero-affix analysis parses. It is not a
  PanGloss defect. Read the whole-word table above as real-corpus behaviour, not as what vern sees.
- **vern's real tam text** (the tam Guide text, 428 unknown words, vern PR #295): v0.39.31 took
  2.3 s and 1.6 s, with 0 choices (it answered `unavailable`); v0.40.0 took 4.9 s and 4.4 s, with
  670 choices, 59% of them whole-word. That is about 2x v0.39.31.

---

## 2. What was tried

`Exact` means the answer is the same as the per-class loop's for every word, not only for the
words in a test.

| approach | exact? | result | status |
|---|---|---|---|
| Build the wildcard parser once per lexicon revision (#1256) | yes | 5.6 s to 1.3 s per 20 one-word requests `[M]` | landed, #1269 |
| A. Group classes by the gates that can tell them apart, computed from the grammar, and synthesise once per group | yes | 267 groups for 295 classes on one grammar: nearly every class is its own group `[M]` | rejected |
| B. Probe each analysis word once with every class gate open; skip the word if the probe finds nothing | **no** | answers differ on 49 of 435 words (swh), 41 of 315 (tam), 420 of 500 (sme) `[M]` | rejected, unsound |
| L1. Test the recorded allomorph's own class gate before running any earlier allomorph | yes | guess parse -29%, synthesis -37%, pattern matching -70% (tam, 30 words) `[M]`; 0 differences on tam 2,000 and swh 435 | in progress |
| Share the parser's rule cache with the wildcard parser | yes | removes 1.11 G instructions (about 0.3 s) after each lexicon change `[M]` | landed, #1280 (2026-12-14) |
| L2. Run the recorded allomorph's pattern before the earlier ones | yes | synthesis 1.56 G to 1.50 G, pattern matching up from 250 M to 260 M `[M]`; one word was cut by the deadline under valgrind, so the result is inconclusive and not worth the code | rejected |
| Try classes lazily, or stop at the deadline | reorders only | no saving on the default request, which asks for every class | rejected |
| A per-word table of pattern-match results | yes | at most 11% of the guess parse after L1 `[S]`; it is a memo | not pursued |
| L3. One synthesis pass that carries all classes and splits only where they differ | yes, if every class-reading decision is made per class | estimate only; see section 4 | plan approved (3 review rounds), no code |

Why each rejected approach failed:

- **A** assumed that few gates read class features. The measured grammar (one grammar, one data
  point; the report does not name it, and tam has 33 stratum-0 classes, so it is not tam) gave 267
  groups for 295 classes, 90.5%, so the static grouping separates nearly every class. A saving
  under 10% is derived (28 of 295 is 9.5%). Classes
  that a static test tells apart often still behave alike on a given word, which is what L3 uses.
- **B** assumed a gate can only remove answers. Section 3 shows why that is false. The swh result
  is the clean one: both runs were deterministic there, and one stem kept 11 of its 23 classes.
  The tam and sme counts also include words cut by the deadline.
- **L2** makes a matching recorded allomorph run twice. Synthesis fell 4%, but the design report calls the run inconclusive (a total pattern-match rise, one word cut by the deadline under valgrind) and not worth the code.
- **Lazy synthesis** conflicts with the complete-list rule, and the early stop it relies on never
  fired on tam, where a word has fewer than five stems.

---

## 3. The rule: a class gate chooses, it does not only filter

An affix rule tries its allomorphs in order. An allomorph whose class gate is closed is skipped.
The first allomorph whose pattern matches is the one that applies, and unless it has environments,
a required syntactic feature structure or a free-fluctuation partner, the loop stops there. A word
is emitted only when the allomorph that applies is the one the analysis recorded. The C# loop is
the same (`SynthesisAffixProcessRule.Apply`, the `for` loop over `_rule.Allomorphs`).

So opening a gate can remove an answer `[S]`. An invented example:

- Rule R has two allomorphs. The first adds `-da` and requires class feature F. The second adds
  `-ta` and has no gate. Both patterns match the stem `mok`.
- The word is `mokta`, so the analysis recorded the second allomorph.
- A class **without** F skips the first allomorph, applies the second, and yields `mokta`. It is a
  valid class for the stem.
- A class **with** F applies the first allomorph, which is not the recorded one, and stops.
  It yields nothing.
- A probe with every gate open behaves like the class with F and reports that the word is dead.
  That is wrong for the class without F.

The same holds at three sites: the allomorph loop of an affix rule, the first eligible subrule of
a rewrite rule at each site, and the validity check that rejects a word when an earlier allomorph
could have applied. In each, the choice for a class is the first alternative whose gate is open
for that class and whose pattern matches. An earlier gate therefore cannot be relaxed for
convenience. No published statement of this rule was found (section 6); it is derived.

L1 is the exact use of the same fact: if the recorded allomorph's own gate is closed for a class,
nothing can be emitted for that class, so the earlier allomorphs need not run.

---

## 4. The planned step: one pass for all classes (L3)

The plan runs one synthesis per analysis word. The word carries the ordered set of classes still
alive on it, called lanes. Work that does not read a class feature, such as a pattern match on the
shape or the building of a rule's output, runs once. Every decision that reads a class feature is
made per lane, and the lanes separate only when their decisions lead to different work. The
invariant is that each lane's words equal the per-class loop's words, field by field and in order.

A probe on the L1 build counted how much would be shared `[M]` (2026-12-14; the totals are in the
#1271 plan comment, and the counts are repeated here):

| grammar | class syntheses | distinct shared runs | ratio | pattern-match runs, ratio | rewrite runs, ratio |
|---|---|---|---|---|---|
| tam | 4,582 | 308 | 14.9x | 21,653 to 603, 36x | 21,050 to 2,580, 8.2x |
| swh | 19,844 | 851 | 23.3x | 49x | 4.6x |

The swh row is partial: 18 of its 60 words were cut by the deadline. Splits are denser on swh
(674 of 1,229 affix keys split) than on tam (73 of 346).

Expected result, all estimates:

- Synthesis after L1 is 1.56 G instructions per 30 tam words. The plan expects 0.45 to 0.6 G, which
  puts the guess parse at 1.05 to 1.2 G against 2.24 G.
- For request time, the review of the plan corrected its headline. The guess is only part of a
  request, and v0.39.31's time is roughly the part L3 does not touch. On the plan's own inputs the
  tam request lands at about 1.5 to 1.8x of v0.39.31, not 1.1 to 1.2x `[S]`.
- The per-lane work that remains is assumed to be 20 to 30% of today's synthesis. That figure is
  not measured.

Review status on 2026-12-14: the plan is approved (Fable round 3, LAND, plan r4) and no code
exists yet. The order is the identity harness, L1 and the shared rule cache first (the cache is
#1280, merged), then S1, then the S0, S2a, S2b and S3 stack, which merges only after a tam gain of
at least 25% and identity on every grammar swept. The gate reports both the real corpus set and
vern's synthetic set (section 1). The 1.5 to 1.8x above is an estimate. The review's earlier
points, kept where the plan still holds them:

- A step that applies to some lanes must leave the other lanes' prior state intact. The template
  step's pass-through of an input with no output has to be decided per lane.
- Writing a lane's fields back into a word must cover every morph record that carries the root,
  because infixation and reduplication split the root's record.
- The identity check has to compare every word that no budget cut, and has to show that no word
  goes from complete to cut.
- The differential test against a single-lane run should also run on real grammars, not only on
  fixtures.

Two points from round 1 were superseded in the later rounds (the placeholder variant and the
plain-word reference), so the plan itself is the reference, not this list.

The two time ratios in this report come from different loaded-box windows: 2.4x (section 1) uses
the #1269 window (v0.39.31 at 8.4 to 8.9 s), and 1.5 to 1.8x uses the design window (v0.39.31 at
3.84 s with no limit, 3.14 s at limit 5, fat LTO). Do not compare them directly.

---

## 5. Suggest: the phonetic tiers and the cost-table order

### Phonetic tiers (#1188, PR #1229)

A grammar that states sound-alike pairs gets two extra tiers in `suggest`: one phonetic change
before edit 1, and two changes (or one change plus one ordinary edit) before edit 2. Order is by
tier, then cost, then word, so a keyboard edit never precedes a phonetic change. The request field
`phonetic: false` turns the tiers off.

Windows instruction counts, PR head against its base `[M]`:

| grammar | max edits | per request, tiers on | build and load | `phonetic: false` |
|---|---|---|---|---|
| tam | 1 | +0.79% | | +0.01% to +0.12%, answers identical |
| sme | 1 | +0.09% | | same |
| swh | 1 | +0.56% | | same |
| tam | 2 | **+34.43%** | **+46.88%** | same |

On tam at edit 2 the candidates tried rose from 981,930 to 996,365 and the verified ones from 2,290
to 2,868. The first request alone went from 3,299 candidates to 6,885. sme and swh at edit 2 were
not run.

What this shows and does not show:

- With the tiers off the cost is unchanged, so the cost is in the tiers and not in the plumbing.
- Candidates tried rose 1.5%, but verified candidates rose 25%, and each verification is a parse.
- The figure rests on 3 requests (4 typos), and the measuring tool refused a verdict on the
  default rows.
- **Cause, observed on Linux (diag-1229-e2, status PARTIAL; the Windows magnitude did not
  reproduce).** Nothing is built eagerly: the phonetic pair data is already lazy, so the
  +46.88% build and load is request 0 itself, which sits inside that window (tam edit 1 build and
  load is +0.0% to +0.9%). The extra work is the tier 1.5 mixed list: each tier-0.5 parent times
  about 700 edit-1 neighbours. Neither the 64 cap nor the 256 cap bounds it, and it goes through
  the per-candidate screen because the ball filter is dropped before the tier. On a request that
  stops early the tier adds +722 tried and +380 verified (3,573 and 1,652 against 2,851 and
  1,272, +9.4% of load plus request in callgrind); a request that exhausts edit 2 pays about +1%.
  The Windows split between screen and verify is not reproduced.
- **Exact-lazy cannot remove it** (design-1229-lazy). The no-table path is already lazy. Tier 1.5
  ranks above edit 2 (cost 1.5 against 2), so an answer-identical search must try every mixed word
  before the first edit-2 word; laziness saves only when `maxSuggestions` fills inside tier 1.5,
  which the sample never did. Do not re-propose lazy generation or build-on-first-use.
- **Next** (the order is the plan, not a result): first the answer-preserving lever, keeping the
  edit-2 ball for the mixed tier when every pair side is one letter, since such a word is within
  edit 2 of the typo; then a lazy path for the cost-table mixed list, which is eager today; both
  measured on Windows with a per-tier counter. If the cost is still over 10%, it goes to the owner
  as options, one being a cap on the mixed list that changes answers where it cuts.
- PR #1229 is held until the edit-2 cost is under 10% or decided by the owner.
- The measuring tool had a defect found on the way: its typo selection did not honour its count
  limit.

### Cost table: edit 1 before edit 2 (#1259, PR #1266)

With a cost table, `suggest` could spend its budget on edit-2 words before it had finished edit 1.
PR #1266 makes a cost-table request generate and verify edit 1 before any edit-2 word, with a
test that a table never answers fewer suggestions than no table for the same budget.

Two findings to keep:

- The reported symptom did not reproduce on a 46-word table shaped like the reporter's. The fix
  rests on the ordering argument and its test, not on a reproduced failure.
- The reporter's real cost table was refused by the loader (no `schemaVersion`, and keys that are
  upper case or symbols). Since #1272 (merged) the loader accepts any lowercase NFC grapheme, and
  what is still refused is upper case and a missing `schemaVersion`. A refused table means the request ran with no table at all, which can
  look like a ranking fault.

---

## 6. Prior art

A literature pass on 2026-12-14 asked what is published about synthesising one stem under many
classes in one pass. Its notes were written by research agents from the papers; the marks below
say how far each source was read.

### What transfers

- **Guessers enumerate, then order `[A]`.** Finite-state guessers replace the stem slot with a
  pattern and reuse the class's own affix network (Koskenniemi 2018, read; Beesley and Karttunen
  2003, second hand). Paradigm-based systems list every (stem, class) pair that can produce the
  form and then rank (Esplà-Gomis et al. 2011; Forsberg and Hulden 2016; Clément, Sagot and Lang
  2004; all read). `stems` has the same shape, and its test is stricter: the class must reproduce
  the form exactly.
- **Candidate sets are large and one form does not settle them `[A]`.** Esplà-Gomis et al. report
  56.4 compatible candidates per word with the right one at average rank 9.1. Détrez and Ranta
  2012 report that one form settles 46 to 97% of lexemes and two forms 92 to 100%. Classes that
  differ only in forms the user has not typed cannot be separated by ranking.
- **Run once with the set of alternatives as context `[A]`.** The closest design is contexted
  constraint satisfaction (Maxwell and Kaplan 1989, read) and variational execution (Wong et al.
  2018; Meinicke et al. 2016; both read): split the set only where an alternative changes control
  or data, and join when the states are equal again. Maxwell and Kaplan call the rewrite that
  keeps only the overlap of two contexts "incorrect", because the alternatives outside the overlap
  lose their fact. That is the pass-through point in section 4.
- **A merge key must hold everything a later step reads `[A]`.** Oepen and Carroll 2000 (read)
  found that a packing key without needed information over-generalised. Ford 2004 (read) states
  the same condition for memoising a parse.
- **Check by differential testing `[A]`.** The variational-execution papers validate against
  brute-force runs and report timeouts apart from results.
- **Ordering signals that need no corpus `[A]`.** Suffix similarity to known lemmas, class size,
  and the fewest or shortest stem variables (Ahlberg, Forsberg and Hulden 2014, read). These may
  order a complete list. They must never prune it.

### What does not transfer

- **Compiling the system.** Continuation classes share an affix tail through minimisation, and
  priority union gives first-match in one network (Karttunen 1998, read), but both need the whole
  rule system as one regular relation. Priority union also decides per whole string, not per site.
- **Flag diacritics as a speed technique.** They are the class-as-register idea, and removing them
  is per-class enumeration. Drobac et al. 2014 (read) report size falling from 168 MB to 17 MB on
  one analyser and rising from 3.7 to 5.3 MB on another, with lookup speed falling to about 30%.
- **Paradigm induction and statistical or neural classifiers.** The grammar already defines the
  classes, and these methods rank the top answer; they do not list every valid one.
- **Subsumption packing.** It needs an unpacking pass to restore exact answers.

### What is not published

- No source treats exact first-match choice under shared evaluation. The rule in section 3 is
  derived, so a differential test against the per-class run is the only evidence available.
- No source says how to compare a shared run with an enumerated run under a work budget. The
  shared run does common work once, so the two stop at different points.
- No published account was found of how FieldWorks, HermitCrab, XAmple or AMPLE propose a root
  for an unknown word.
- Shared evaluation does not always win. Variational execution beat brute force on 3 of 7
  programs (Wong et al. 2018), and all published sharing figures come from other domains.

Not opened, so not assessed: Tomita's graph-structured stack, Kaplan 1987, Kaplan and Newman 1997,
Karttunen 2006.

---

## 7. Corrections to earlier reports

| report | claim | status |
|---|---|---|
| `27-prefix-constrained-fst-prediction.md`, section 4, "Scope" | an unseen stem "remains unreachable" | true of the prefix walk; the engine reaches it through `stems` since #1269 |
| `13-first-measurements.md`, caveat 6 | the guess branch was never exercised | still true of report 13's runs; first exercised and measured here (section 1) |
| `00-synthesis.md`, "`WordAnalysis.guessed` is a first-class unknown-root signal" | the signal is "already computed per analysis" | only when root guessing is requested; it is off by default and costs what section 1 reports |
| `00-synthesis.md`, Divvun item 6 | unknown words should take a different path | this is now the case: `check` and `suggest` do not guess, `stems` does |
| `20-review-correction-and-candidates.md`, "What the parent session added" and proposal 1 | the analysing engine exists to solve the unknown-word problem | for unseen stems the runtime path now exists, at the cost in section 1 |

---

## 8. What to measure next

1. Windows instruction counts for an unknown-word `stems` request, before and after L1. The
   compare tool has no `stems` command yet.
2. The number of live bundles per rule under L3 on swh and sme. The prior art names this as the
   sign of accidental splitting.
3. The share of L3's cost that stays per lane. The 20 to 30% in section 4 is assumed.
4. Whether swh's cut words complete under L3. That may matter more than tam's request time.
5. The +34% at edit 2 on tam with the ball lever and the cost-table lazy path (section 5), with a
   per-tier counter; then sme and swh at edit 2.
6. The L3 measure gate reports both the real corpus set and vern's synthetic set.

## Sources

- PanGloss #1256 and PR #1269; #1271 and its diagnosis, design and plan reports; #1188 and PR
  #1229; #1259 and PR #1266.
- Ahlberg, Forsberg and Hulden 2014: https://aclanthology.org/E14-1060/
- Clément, Sagot and Lang 2004: https://aclanthology.org/L04-1457/
- Détrez and Ranta 2012: https://aclanthology.org/E12-1066/
- Drobac et al. 2014: https://aclanthology.org/L14-1609.pdf
- Esplà-Gomis et al. 2011: https://www.dlsi.ua.es/~japerez/pub/pdf/ranlp2011a.pdf
- Ford 2004: https://pdos.csail.mit.edu/~baford/packrat/thesis/thesis.pdf
- Forsberg and Hulden 2016: https://aclanthology.org/W16-2405/
- Karttunen 1998: https://arxiv.org/abs/cmp-lg/9804002
- Koskenniemi 2018: https://aclanthology.org/W18-0206.pdf
- Maxwell and Kaplan 1989: https://aclanthology.org/W89-0203.pdf
- Meinicke et al. 2016: https://www.cs.cmu.edu/~ckaestne/pdf/ase16.pdf
- Oepen and Carroll 2000: https://aclanthology.org/A00-2022.pdf
- Wong et al. 2018: https://arxiv.org/pdf/1809.04193
