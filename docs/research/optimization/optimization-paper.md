# Five ways to search less: exact speedups for a parser that undoes rules

John Lambert and John Maxwell

*Draft for review. Target venue: `[TBD]`. Statement on the use of AI: `[TBD]`. Places marked `TODO(measure)` need a number that does not exist yet.*

## Abstract

A morphological parser of the HermitCrab type undoes the rules of a grammar to find every way a word could have been built. Undoing is ambiguous, so the search can grow exponentially, and a parser used to check linguists' grammars may not drop a single reading. We describe five strategies that make such a parser faster and, when their conditions hold, leave its results unchanged: look ahead, let one form stand in for many, do each distinct piece once, settle at load what the grammar alone decides, and ask the cheap question first. Each reduces one factor of a cost formula. For each we give the condition under which no reading is lost, a proof sketch, a small algorithm, and a count to make before building it. One invented grammar serves as the example throughout, and a small model parser counts the factors on it. We report what the strategies gained on real grammars, and where each stopped paying.

## 1. Introduction

Suppose a language has the noun roots *mat* "stone" and *kisa* "net", and a rule that drops *t* before *k*. The compound of the two is then pronounced *makisa*. A parser gets only *makisa*, and has to ask what might have happened: was a *t* lost here, is the final *a* part of a suffix, does a root end after *ma*?

HermitCrab (Maxwell 1994) answers such questions by *undoing* the rules. It starts from the word, reverses the rules from last to first, and stops when what remains could be a root. Each root found is then run forwards through the recorded rules, and only results that give the original word are kept. Linguists use the current implementation, part of SIL's Machine library, to test the grammars they write. If the parser returns nothing, the linguist concludes that the grammar is wrong, so a reading lost for the sake of speed misleads the person who relies on it. In this paper *exact* means that a speedup returns the same readings as before, each as often as before. It does not say that the readings equal those of another parser. It is said of words that finish: a parser stops a word that exceeds a limit on work or memory, and a speedup can move a word to the other side of such a limit.

Undoing is less certain than doing. A deletion rule runs forwards in one way, and backwards in as many ways as there are places where something might have stood. Affixes that attach in a free order come off in any order. A compound may be split anywhere. Words that take minutes or exhaust memory appear in ordinary grammars.

We worked on this problem in PanGloss, a Rust reimplementation of HermitCrab. It is checked against the original with a shared conformance suite and with random grammars, and the known differences are listed (Appendix B). At the time, each speedup seemed to be its own trick. For this paper we sorted a record of 414 changes, measurements and rejected ideas. We placed 240 under five strategies; the other 174 concern limits, loading, tools and correctness. The record is uneven. One idea can have several entries, 115 of the 414 (and 93 of the 240) are work on the original parser in C#, and we have checked only about a tenth of the entries against their source. None of the five strategies is new, and work on parsing knows them all under other names. What we offer is an account of how they work together in a parser that undoes phonological rules: what must hold for each to be safe, how to tell beforehand whether it will pay, and what happened when it did not.

## 2. The problem

### 2.1 An example grammar

All examples use one invented grammar. It has six noun roots (*mat*, *pilu*, *sane*, *tika*, *luma*, *kisa*) and three verb roots (*pana*, *sulit*, *keta*). Nouns take the prefixes *ne-* "my" and *i-* "this" and the suffixes *-ka* (plural), *-si* "in", *-nu* (diminutive), *-pe* "with", *-lim* "big" and *-ma* (topic), each at most once and in any order. Two nouns can form a compound whose first member is a bare root. A verb is built by a *template*, a fixed series of slots that are either required or optional: an optional object suffix *-mi*, then a tense suffix *-ta* or *-ku*, which is required, then an optional negative prefix *sa-*. One sound rule deletes *t* before *k*.

The grammar is real in the sense that parsers load it. We parsed 40 words with the released C# HermitCrab 3.9.8, with PanGloss 0.57.0, and with a model parser of about 200 lines written for this paper. All three gave the same 74 readings for the same 33 words, and none for the other seven. The grammar, the word list, the model and all outputs are in [`paper-example/`](paper-example/README.md).

A *reading* is a derivation: the roots, the rules, and the order in which the rules apply. The word *nematsi*, "in my stone", has two, because *ne-* or *-si* may be added first.

The model exists because the released program has no option to switch most of the strategies off. The model can, and it counts exactly the quantities that this section defines. Its numbers illustrate how the strategies behave. They are not measurements of PanGloss, and we keep the two apart.

### 2.2 States, readings and dead ends

Take the word *matka*. It ends in *-ka*, so the parser may remove that suffix. What it holds now is one *state* of the search. The state has two parts, one that looks forward and one that looks back.

The *core* looks forward. It is the form that is left, here *mat*, with the requirements on it, here "a noun, and *-ka* is used up". We write $\sigma = (f, q)$ for a form $f$ with requirements $q$. The core alone decides which rules can still be undone and which roots can be found.

The *trail* looks back. It lists what has been undone so far, here only *-ka*. When *matpilu* is split as a compound, the core becomes *pilu*, and the trail records the compound rule and the member *mat* that was split off. We write $\tau$ for the trail.

From the core the parser finds *proposals*. A proposal is a root together with the rules that lead from the core to it. For the core *mat* there is one, the root *mat* with no further rule. We write $P(\sigma)$ for the set of proposals.

A proposal can still be wrong, and only the trail can show it. The parser runs the rules forwards again: it takes *mat*, adds *-ka*, applies the sound rule, and gets *maka*. That is not *matka*, so the proposal is rejected. We write $R(\sigma, \tau)$ for the proposals in $P(\sigma)$ that, continued by the trail $\tau$, give the original word when the rules are run forwards, and in which every member already split off is a root of the right category. These are the readings below the state. For *matka*, $P$ has one member after *-ka* is removed and $R$ has none.

A state with $R(\sigma, \tau) = \varnothing$ is *dead*, and the parser does not know this until it has searched everything below it. Some states are dead for a plainer reason: even $P(\sigma)$ is empty. The split *matp + ilu* leaves the core *ilu*, from which no root can be reached, whatever the trail says. The dead states counted in Table 2 are of this plainer kind.

The first half of the parser, *analysis*, explores states. The second half, *synthesis*, runs finished trails forwards and compares the result with the word. Analysis may propose too much, because synthesis throws the excess away, but it must never propose too little.

![Diagram of the search for makisa. The word becomes the state ma(t)kisa. Nine rules are tried on it, eight fail and the compound rule fits. It leads to the state kisa. The roots mat and kisa are found, and synthesis leads back to the word.](paper-figures/fig-1-search.svg)

**Figure 1.** The search for *makisa*. Undoing the deletion gives a form with an optional *t*. Nine rules are tried on it and one fits. The four letters name the factors of the cost.

### 2.3 A cost formula

Let $D$ be the number of distinct cores that the analysis expands, $m$ the average number of times each is expanded, and $r$ the average number of rules tried per expansion. Let $c$ be all the work of the analysis divided by the number of tries. Root lookups, look-ahead tests and table keys are not tries themselves, so their cost is charged to the tries. An answer taken from a table is not an expansion, and its cost goes to $c$ too. Then the work of the analysis is

$$T = D \cdot m \cdot r \cdot c .$$

With averages defined in this way the formula is an identity. It leaves out loading, synthesis, memory, and whole-word finite-state pre-screening (`Screen`, which sits in front of HermitCrab and intersects backward pre-images over compiled layers rather than traversing states $(D, m, r, c)$). It cannot predict a time, but it sorts ideas. Two questions can be asked of any proposed speedup: which factor does it reduce, and how large is that factor now? For *makisa* without any strategy the model counts $D = 14$, $m = 1.36$, $r = 6.63$ and $c = 4.13$, which multiply to 520 comparisons of segments.

The factors are not equally dangerous. $D$ and $m$ can grow exponentially with the word and the grammar, while $r$ is at most the number of rules. $c$ grows with the length of the form, and much faster when a pattern can be laid over optional segments in many ways. A deletion with $n$ possible places gives up to $2^n$ forms. If $j$ affixes can come off in any order, there are up to $j!$ paths over $2^j$ sets of removed affixes. For two-level rules, a relative of the rules used here, recognition is NP-hard in general (Barton 1986), although Koskenniemi and Church (1988) argue that natural languages have few of the interactions that cause the trouble and found recognition of Finnish words linear in word length. The strategies below do not remove the worst case. They keep ordinary grammars away from it.

On six real grammars under active development, with 40 random words each, between 96% and 99% of the tries of affix rules gave nothing. In other respects the grammars differ. PanGloss counts its own work in *steps*; a step is roughly one small operation of the matcher or of a lexicon lookup. A *branch* is everything the search does below one state. On Swahili at least 40% of all steps were spent in branches without a root, and on Turkish at least 8%. Synthesis took 1% of the steps on Tamil and 40% on Cebuano. Note that the branch census (`HC_BRANCH_CENSUS=1`) switches off seven production optimizations (`HeadGate` and, after #1907, transitively `RequiredRootGate`; `early_root_check`; `eligible_prefix_ends`; `root_ends`; `AffixedMemo`; `SplitMemo`; and `CachedPrefixRoots`). That inflated Tamil by 9.0% (+1.80M non-production steps), pushed Turkish, Swahili, and Cebuano slightly below their ordinary step totals by removing `early_root_check`'s own lookups, and raised Icelandic and North Sámi 14 and 11 times (excluded). Clean post-#1891 census numbers will replace these once the census is repaired. A strategy that pays on one grammar may therefore have little to do on the next. The full counts, and what the method could not assign to a branch, are in [`paper-measurements.md`](paper-measurements.md).

## 3. The five strategies

Each strategy gets the same treatment: an example, the condition for safety, the algorithm, when it pays, what it brought and where it stopped. Section 3.6 lists what to count before building.

Gains are quoted in the unit in which they were measured. Steps are the same on every machine. *Instructions* are those of the processor, counted by a simulator or by the processor itself. The two units can disagree (Section 5), so a step count close to zero leaves open whether the change gained anything. Figures for different grammars or units must not be combined. A *heavy* word is one of the few that cost far more than the rest of a list.

The results come from Turkish, Icelandic, Swahili, Cebuano, North Sámi and Tamil, and from some older grammars. Sena and Mbugwe are Bantu languages, like Swahili; Aweti is Tupian; Indonesian, like Cebuano, is Austronesian.

The conditions protect the readings to different degrees. Strategies 3.1, 3.4 and 3.5 leave out only what gives nothing, and 3.3 copies whole answers, so under their conditions each reading is also found as often as before. Condition (3) for stand-ins guarantees only that no reading is lost. Duplicates have to be dealt with separately.

### 3.1 Look ahead

*Do not enter a state from which no reading can follow.*

Take *matpilu*, the compound "stone fish". The compound rule may split it in six places, and without further thought the parser analyses the second part of each split: *atpilu*, *tpilu*, *pilu* and so on. Five of these lead nowhere, because what stands to the left of the split is not a root. One question to the lexicon, asked before the second part is touched, removes them. The word also has to be tried as a verb, but a verb needs a tense suffix, and *matpilu* ends in neither *-ta* nor *-ku*. In the model, ten states become two, and 294 comparisons become 117.

![Two search trees for matpilu. Before: ten states, eight of them dead. After: two states, matpilu and pilu.](paper-figures/fig-2-look-ahead.svg)

**Figure 2.** Look ahead. Dashed boxes are states from which no reading can follow.

Let $A(\sigma, \tau)$ be a test that answers "maybe" or "no". It is safe if

$$R(\sigma, \tau) \neq \varnothing \enspace \Rightarrow\enspace A(\sigma, \tau) = \text{maybe}. \tag{1}$$

The trail matters here. In *apilu* the split *a + pilu* leads to the same core as *mat + pilu* does, and *pilu* is a root. The answer is still a certain "no", because the member already split off, *a*, is not a root. A test may also use what synthesis is known to reject.

*Proof sketch.* The readings below a state are its own together with those of its children. A child with $R = \varnothing$ contributes none, so leaving it out changes neither which readings there are nor how often each is found. The argument goes from the leaves of the search up to the start. ∎

A safe test usually comes from *relaxation*. Every reading below the state must meet certain conditions, and the test checks only some of them, or a weaker version. In the example the full condition is "the first member is a noun root that takes part in a compound which gives this word". The test keeps "is a noun root". A looser test is always safe and refuses less.

```
expand(σ, τ):
  for each rule that fits σ, giving σ' and τ':
      if A(σ', τ') = no: skip
      else: expand(σ', τ')
```

Let $d_A$ be the share of all work that lies below states the test would refuse, and let the test cost $a$ on each of the $N_A$ states where it is asked. It pays if

$$d_A \cdot T > N_A \cdot a . \tag{2}$$

**What it brought, and where it stops.** Asking whether a root can end at a compound split *before* the rest of the word is matched saved 53.4% of the steps on 1,953 North Sámi words, and at most 3.7% on the other grammars ([#673](https://github.com/sillsdev/PanGloss/pull/673)). The test also runs on live states, where it is pure cost. A test for required template slots, the tense question above, saved between 5% and 21% of the steps on four of five grammars when it was introduced ([#77](https://github.com/sillsdev/PanGloss/pull/77)). It has since become dearer through a correction, and in version 0.57.0 it takes 58% of the instructions spent on nine random Tamil words. A look-ahead has to be measured again when the grammar or the test changes.

### 3.2 One stand-in for many

*When many forms would be treated alike, carry one that stands for all of them.*

In *makisaka*, "stone nets", a *t* may have been lost before either *k*. That gives four possible forms: *makisaka*, *matkisaka*, *makisatka* and *matkisatka*. Searching each of them separately repeats almost everything. Instead the parser writes one form, *ma(t)kisa(t)ka*, in which the brackets mean "may or may not be there". The lexicon settles the first *t* when it finds *mat*, and the second when it finds *kisa*. In the model 52 states become 21, and 3,636 comparisons become 1,122. The idea is Maxwell's (1994), who marked restored segments as optional to "avoid bifurcation of the search", and HermitCrab has had it from the start.

![Before: four forms, each with its own search. After: the single form ma(t)kisa(t)ka with one search.](paper-figures/fig-3-stand-in.svg)

**Figure 3.** One stand-in. Two places where a *t* may have been lost give four forms, or one form with two marks.

Write $\gamma(\hat f)$ for the set of plain forms that a stand-in $\hat f$ represents. No reading is lost if every operation $\mathit{op}$ of the parser respects this meaning:

$$\bigcup_{\hat g \in \mathit{op}(\hat f)} \gamma(\hat g) \enspace \supseteq\enspace \bigcup_{f \in \gamma(\hat f)} \mathit{op}(f). \tag{3}$$

*Proof sketch.* By induction on the number of operations, the stand-ins at each stage represent every plain form that the separate searches would have reached, so every root is found. Where the left side is larger, extra proposals arise, and synthesis rejects those that do not give the word. ∎

The parser must also remove duplicates that come from one derivation. At the split of *ma(t)kisa* the optional *t* could go to either side, and synthesis accepts both copies, since both are correct.

A second kind of stand-in keeps one member of a class of equals. If a form contains *(t)(t)(t)* and a rule needs one *t*, there are three ways to choose it with the same result, and the leftmost is enough. Here one has to show that all members of the class lead to the same readings.

```
undo "t is lost before k" on f:
  for each k in f: insert an optional t before it
  return the single form
match(pattern, f̂):
  at an optional segment, try both to read it and to pass over it
```

**What it brought, and where it stops.** The gain of optional segments by themselves is not measured, since the parser was never without them. `TODO(measure): optional segments replaced by explicit alternatives, on short words of a public grammar.` Dropping redundant restored segments saved 34.8% of the steps on Mbugwe ([#875](https://github.com/sillsdev/PanGloss/pull/875)). As merged, that change was not exact: it lost readings that the old analysis had found by accident, through an unrelated rule, and a later change finds them again. Choosing once in a run of equal optional segments, together with a second rule, saved more than 87% of the steps on three of four constructed words and 1.1% on 3,180 real Cebuano words ([#237](https://github.com/sillsdev/PanGloss/pull/237)). A stand-in also makes every reader of the form harder to write. One routine took a mark for "any number of *t*" to mean "one *t* or none", and lost a reading until it was corrected ([#1687](https://github.com/sillsdev/PanGloss/pull/1687)). Merging the orders in which independent rules are undone would have lost readings, since each order is a reading here, for a gain of at most a factor of 1.14 in the work of undoing affixes on the grammar we measured. We did not build it.

### 3.3 Do each distinct piece once

*When different paths reach the same subproblem, solve it once.*

To take *nemakisakasi*, "in my stone nets", apart, the parser may remove *ne-* first or *-si* first. Both ways lead to *ma(t)kisa(t)ka* with the same two affixes used up. With strategies 1 and 2 in use, the model makes 19 visits for this word, but only to 9 different cores. If the answer for each core is kept, 9 visits are enough.

![Left: a tree of nineteen nodes labelled A to I, many letters more than once. Right: the same search as a graph with nine nodes.](paper-figures/fig-4-once-each.svg)

**Figure 4.** Once each. The tree on the left visits nine different states nineteen times. In the graph on the right the six derivations are still the six paths from top to bottom. This figure and `model.py` illustrate *full-state tabling* (which PanGloss rejected after the Aweti trial below), whereas PanGloss's shipped tables perform bounded *local* sub-operation reuse.

Let $g(\sigma, \tau)$ be a piece of work. Its result can be reused under a key $\kappa$ if

$$\kappa(\sigma, \tau) = \kappa(\sigma', \tau') \enspace \Rightarrow\enspace g(\sigma, \tau) = \tau \cdot h \ \text{ and }\ g(\sigma', \tau') = \tau' \cdot h \ \text{ with the same } h, \tag{4}$$

that is, if equal keys give the same result apart from the trail, which is put in front of the stored answer for each path. Whatever $g$ reads of the trail, such as the rule undone just before, belongs in the key. Condition (4) describes full-state tabling as illustrated by `model.py`; for local sub-operation reuse, $g$ is instead a single transition, split, battery replay, or trie lookup, and the recursive search and syntactic checks stay outside the table.

*Proof sketch.* List every input that $g$ reads. Each must be part of the key, or be constant as long as the table lives. Then two calls with equal keys compute the same $h$, and a lookup can replace the second. A search that was cut off by a limit is incomplete and must not be stored. ∎

Inputs are easily forgotten. We tried a key without the set of used affixes in the model, and on 1,662 random strings, 223 of them with a reading, it was never wrong, since in this grammar the form alone tells which affixes are gone. After we added a second suffix pronounced *-si*, with the meaning "near", the short key gave *pilusisi* the reading "fish-in-in", which uses one suffix twice, and lost one of the two correct readings.

```
expand_once(σ, τ):
  if κ(σ, τ) not in table: table[κ(σ, τ)] = the results of expanding σ, without τ
  return [τ · h  for h in table[κ(σ, τ)]]
```

If each distinct piece is asked for $m$ times on average, building and looking up a key costs $c_\kappa$, and the piece costs $w$, the table saves work when

$$c_\kappa < \Bigl(1 - \frac{1}{m}\Bigr) w . \tag{5}$$

**What it brought, and where it stops.** PanGloss rejected full-state tabling (what `model.py` illustrates) after an early trial. On 44 Aweti words, with a cap on the work per word, the run took 21.3 s with the table and 9.7 s without it, and the peak of memory rose from 43 to 363 MB. More words finished with the table, but where a word reached the cap either way, each step had become about three times dearer. On Sena the table was 2.6% faster at equal memory. All of these are elapsed times of single runs.

Instead, PanGloss ships bounded **local** sub-operation reuse, which discards features and trails and leaves syntactic unification, rule counts, and recursion outside the cached entry: `ShapeGraph` caches `(rule, shape)` transitions ([#481](https://github.com/sillsdev/PanGloss/issues/481)), `SplitMemo` caches compound rule splits ([#1693](https://github.com/sillsdev/PanGloss/pull/1693)), `Twins` replays equal results within one rule or battery ([#1541](https://github.com/sillsdev/PanGloss/pull/1541)), and `RootSearchCache` caches single trie lookups ([#96](https://github.com/sillsdev/PanGloss/pull/96)). Keeping the results of compound rules per form halved the counted steps on 617 North Sámi words ([#1693](https://github.com/sillsdev/PanGloss/pull/1693)). Its prototype had cut the instructions by a factor of 2.49 on 30 words ([#1685](https://github.com/sillsdev/PanGloss/issues/1685)). Recognising equal results of a single rule saved 24.3% of the steps on 500 heavy North Sámi words, 1.4% on Swahili and none on Tamil ([#1541](https://github.com/sillsdev/PanGloss/pull/1541)). Caching `(rule, shape)` transitions in `ShapeGraph` lowered instructions by 13% to 85% on the heaviest Tamil grammars and 3% to 85% elsewhere, with a +0.78% regression on one light grammar ([#481](https://github.com/sillsdev/PanGloss/issues/481)). Tables seem to pay on particular pieces that are both repeated and expensive.

### 3.4 Settle at load what the grammar alone decides

*If the answer does not depend on the word, work it out once, when the grammar is loaded.*

Rather than a disjoint search family, this strategy is the load-time staging of facts used by look-ahead (3.1) and cheap-first tests (3.5).

In the state *pilusi* the parser may try nine noun rules: two prefixes, six suffixes and the compound rule. Seven fail, and that could have been foreseen without the word, since *-ka*, for example, only comes off a form that ends in *a*. When the grammar is loaded, each affix can be listed under the segment that it needs at its edge. A form that starts in *p* and ends in *i* then calls up a single affix, *-si*, and the compound rule, which can apply to any form. Two rules are tried instead of nine. The compound rule fits at *pilu + si* and has to be tried, although *si* is not a root.

![Before: the state pilusi with lines to nine rules, of which seven fail. After: pilusi looks up a table with rows such as "ends in i: -si" and tries only -si and the compound rule.](paper-figures/fig-5-at-load.svg)

**Figure 5.** Settle at load. The table is made once per grammar. Each state reads the rows for its first and last segment. The open circle marks a rule that fits but leads to a dead state.

Suppose rule $\rho$ can apply to $\sigma$ only if a condition $E(\rho, x)$ holds, where $x = \phi(\sigma)$ is a small fact about the state, such as its last segment. The rows

$$L[x] = \lbrace \rho : E(\rho, x) \rbrace \tag{6}$$

can be computed without a word. It is safe to try only the rules in $L[\phi(\sigma)]$.

*Proof sketch.* If $\rho$ is not in $L[\phi(\sigma)]$, then $E(\rho, \phi(\sigma))$ is false, so $\rho$ cannot apply and trying it would give nothing. When $\sigma$ contains a stand-in, $\phi$ has several possible values, and the rows of all of them are joined. ∎

The last sentence of the proof is easily overlooked in code. If the model looks only at the last segment and ignores that it may be optional, 26 of the 1,662 random strings come out wrong, against 223 that have a reading.

```
at load:   for each rule ρ, for each x with E(ρ, x): add ρ to L[x]
in σ:      for each ρ in the union of L[x] over the possible values x = φ(σ):
               try ρ on σ
```

Several rows can be combined, for example by category, by edge segment, and by the rule undone just before. If the table costs $L_0$ at load and saves $s$ per word, it pays after $L_0 / s$ words.

**What it brought, and where it stops.** Working out at load which rule can never follow which other rule took 11 words of a draft Swahili grammar, with several entries per affix, from 256.7 to 0.45 million steps. On the Swahili grammar in use the steps fell by 0.12% ([#587](https://github.com/sillsdev/PanGloss/pull/587)). An index removes refused tries, which are cheap, so steps may overstate its gain. A complete index could save at most 31% of the instructions on 39 Swahili words. That is the share of the code that decides which rules to try in version 0.57.0, which still visits each rule to find that it is excluded.

In principle everything known at load could be compiled into one automaton (Kaplan and Kay 1994). In our one trial, on Sena, the composed network was 50 times smaller than a hand-built one and about 1,300 times slower to apply, because its loops kept many paths open. Load time is also paid by the user who wants to parse a single word.

### 3.5 Ask the cheap question first

*Most tries fail, so make failing cheap.*

To undo *-ka* on *pilusi*, a general matcher reads the whole form as "a stem followed by *ka*" and finds at the end that there is no *ka*. It is quicker to look at the last segment, which is *i* and not *a*, and to stop there. The full match is needed only if the edge fits. In Figure 6 this makes the failing try six times cheaper and the successful one a third dearer. Since most tries fail, the exchange is a good one.

![Two rows of six letter cells for -ka and -si on pilusi. Before: all six cells are read for both. After: one cell is read for -ka, and two plus six for -si.](paper-figures/fig-6-cheap-first.svg)

**Figure 6.** Cheap question first. A failing try stops after one segment, while a successful one pays for the extra question.

Let the cheap test cost $a$ and let a share $p$ of the tries pass it. The full test costs $b$. Asking the cheap question first pays if

$$a + pb < b \quad\Longleftrightarrow\quad a < (1-p)b . \tag{7}$$

It is safe under condition (1), applied to a try and not to a state: a "no" must be certain. The states visited and the order of the results stay the same, and only the price of a try changes.

The full match always comes last. If there are several independent tests before it, with costs $a_i$ and pass rates $p_i$, they should be asked in increasing order of $a_i / (1 - p_i)$.

*Proof.* Take two neighbours in the sequence. Asking 1 before 2 costs $a_1 + p_1 a_2$, and the reverse costs $a_2 + p_2 a_1$. The first is smaller exactly if $a_1(1-p_2) < a_2(1-p_1)$. Any order that breaks the rule contains two neighbours whose exchange lowers the cost. ∎

Real tests are seldom independent, so the rule is only a guide.

```
try(ρ, σ):
  for each cheap test of ρ, by increasing a/(1−p):
      if it says no: return nothing
  run the full match
```

**What it brought, and where it stops.** A filter that asks whether the target and both contexts of a sound rule fit anywhere lowered the instructions on all six grammars, by 27.7% on Cebuano, 10.3% on Turkish and 1.0% on Tamil ([#1694](https://github.com/sillsdev/PanGloss/pull/1694)).

The order of the questions matters. In a recent change ([#1891](https://github.com/sillsdev/PanGloss/pull/1891)), asking first about the edge of the form and then about its category cost instructions on three of four grammars. With the category first, simulated instructions fell by 17.0% on Turkish, 2.8% on Icelandic and 1.4% on Swahili, and Tamil, at −0.7%, is too close to call (Appendix C). Storing the results of single comparisons in a table made two Tamil word lists almost 1% slower in instructions. A comparison costs about as much as a lookup, and half of the lookups found nothing.

**Constant-factor engineering (outside the five strategies).** Building nothing before a try has succeeded (lazy allocation), faster data layouts, and faster hashing change no search decision and have no pass rate $p$ or soundness gate (1). They are kept separate from the five strategies above, though they can move instruction counts sharply: replacing the hash function with `FxHash` lowered instructions by 16.3% to 47.7% on six grammars ([#123](https://github.com/sillsdev/PanGloss/pull/123)), while leaving every step count unchanged.

### 3.6 What to count before building

Each strategy attacks a quantity that can be counted before anything is built. A diagnostic run asks the new question, records the answer and does not act on it. The same run is a safety test, because the answers can be compared with what the unchanged parser finds.

**Table 1.** What to count, when to build, and how to test safety.

| Strategy | Count | Build if, stop if | Safety test |
|---|---|---|---|
| Look ahead | the work below the first refused state on each path, as a share $d_A$ of all work; the cost $a$ of the test | (2) holds and $d_A \ge 15\%$ on several grammars, or one grammar has words that do not finish; stop if it saves under 5% of the instructions where it should help, or costs over 1% elsewhere | no refused state has a reading below it |
| One stand-in | the *merge ratio*: distinct cores divided by classes of equals. For optional segments, two searches are compared instead, one with separate forms and one with stand-ins (*makisaka*: 52 cores against 21, about 2.5) | the ratio is 1.3 or more, or grows with the number of places | all members of a class give the same answers |
| Once each | visits per distinct key, $m$; the cost of a key and of the piece; peak memory | (5) holds and $m \ge 1.3$ on the pieces that carry most of the work; a lasting table has a fixed size limit | the piece is computed again at each hit and compared |
| At load | refused tries, sorted by the first fact that refuses them, and their share of the instructions | that share is 10% or more; stop if a finished index saves under 5% or loading becomes noticeably slower | the omitted rules are tried too, and none applies |
| Cheap first | $a$, $b$ and $p$ in instructions, with $p$ taken on the tries that reach this test | (7) holds with a margin on every grammar; stop if any grammar becomes 1% slower | the full match is run after each "no" |

The ratio of 1.3 was used while the work was being done. The other bars are proposals that we drew from the review, and we have not tested whether other values would serve better.

## 4. Putting them together

It is natural to apply the strategies in a different order from the one in which we explained them. Merging (3.2) comes first, because it shrinks all later counts and makes equal states more common. Then dead states are refused (3.1), what still repeats is shared (3.3), the rules are indexed (3.4), and what remains of each try is made cheap (3.5). We tried only this order. Table 2 follows *nemakisakasi* through the sequence.

**Table 2.** The model parser on *nemakisakasi*, with strategies added one by one. $T$ counts comparisons of segments, including those made by look-ahead tests, index lookups and keys. All rows give the same six derivations. "Dead" counts cores without any proposal. With *once each*, $m$ is 1 because a repeated core is answered from the table and not expanded.

| Strategies in use | forms | $D$ | dead | $m$ | $r$ | $c$ | $T$ |
|---|---|---|---|---|---|---|---|
| none | 4 | 170 | 158 | 3.81 | 5.94 | 5.43 | 20,885 |
| + one stand-in (3.2) | 1 | 72 | 54 | 2.35 | 5.97 | 6.25 | 6,305 |
| + look ahead (3.1) | 1 | 9 | 0 | 2.11 | 6.26 | 9.97 | 1,186 |
| + once each (3.3) | 1 | 9 | 0 | 1.00 | 7.00 | 13.32 | 839 |
| + settle at load (3.4) | 1 | 9 | 0 | 1.00 | 2.33 | 21.05 | 442 |
| + cheap question first (3.5) | 1 | 9 | 0 | 1.00 | 2.33 | 20.14 | 423 |

![Dot plot on a logarithmic scale, one dot per line. 20,885 comparisons without strategies, then 6,305, 1,186, 839, 442 and 423 as the five strategies are added.](paper-figures/fig-7-all-five.svg)

**Figure 7.** Work for *nemakisakasi* as the strategies are added, on a logarithmic scale. The factor by which each strategy divides the work is written beside its dot.

Each strategy moves the factor it is meant to move. The others move too, however. $c$ rises from 5 to 21 mainly because root lookups, tests and keys are spread over far fewer tries. In addition, the tries that disappear are mostly failures, and with the fifth strategy in use a failure is cheap. Only $T$ shows whether a change was worth it.

The gains do not multiply. Over all 40 words, the five strategies used alone divide the work by 5.0, 2.5, 1.7, 3.0 and 2.5, in the order of Section 3. The product of these is 155. Used together, they divide it by 24.8. They overlap, since a state that is never entered needs no index, no table and no cheap test. The last strategy saves 60% of the work alone and 5% as the fifth, because the index already refuses most of what it would have refused. The table of 3.3 even costs a little once the other four are in place: without it the total for the 40 words is 6,956 comparisons, and with it 6,965. For this reason a speedup must be assessed on the parser as it is, and assessed again when its neighbours change.

## 5. How we assess

**What each measure can tell.** Steps are the same on every machine and in every run. One run is enough, and a small difference in steps is a real difference in counted work. But a step is not a fixed amount of work: in PanGloss 0.57.0 it costs on average 284 processor instructions on Tamil and 877 on Cebuano. Whatever happens inside a step stays invisible.

So the size of a gain, or its absence, has to be read from instructions. Between two released versions the instructions on Tamil fell by 16.1% and the steps by 0.8%. The steps can even point the wrong way. When the required-slot test of 3.1 was switched off on Sena, the processor executed 2.5% more instructions, while the steps, taken from an earlier trial, fell by 0.6%. On 323 Swahili words the simulator counted 2.6% more instructions and the parser 6.4% fewer steps in the same run ([trials](https://github.com/sillsdev/PanGloss/blob/main/docs/research/parse-cost-weights-history.md)). Many results in Section 3 are older than this comparison and were counted in steps only. We keep them, name their unit, and mark in Table 3 those that a reader might take for "no effect".

A simulator (callgrind) counts instructions exactly and does not depend on what else the computer is doing. In 18 comparisons of released versions it stayed within 0.84 percentage points of the processor's own counter. A single filter can be further off. For #673, on nine long North Sámi compounds, the simulator says −67.8% and the processor −64.5%, a gap of 3.3 points. Results that are small, surprising or about the overhead of a filter should therefore be checked by processor time as well. Appendix A has the figures.

**Samples.** A sample of the heaviest words shows whether an idea works at all, and a random sample shows what a user will notice. The large percentages in Section 3 mostly come from heavy words or from the grammar that prompted the change.

**The same readings.** The rule is to compare readings after each change with those of the version before, as multisets and on every grammar we have. It was not always followed to the letter. Of the changes in Table 3, #1694 was compared on 60 words per grammar before it was merged and #1678 on samples; for #77 a number of Mbugwe words did not finish; and #875 left 22 words uncompared that had run out of memory before.

Real grammars use few of the possible interactions, so changes are also switched on and off on small random grammars, and the run has to report how often the change *acted*. The conditions in a safety argument are also removed on purpose, to see that some test then fails. For the short key of 3.3 none did until the grammar was changed. Rejected ideas are kept with the number that killed them, so that they can come back when the number changes.

**Agreement with the C# parser** is a separate question, and we claim it only within limits. PanGloss is checked against the C# parser with a shared conformance suite and with random grammars, and the known differences are listed, as [documented differences](https://github.com/sillsdev/PanGloss/tree/main/docs/divergences) or as open issues. In some of them PanGloss finds a correct reading that the C# parser misses. In others PanGloss is wrong, on invented grammars and on a few words of real lists. Appendix B gives both kinds.

**The ablation we do not have.** Section 4 adds and removes strategies in a model. The same experiment on the parser itself would be the best evidence for this paper. `TODO(measure): each strategy switched off in one test-only build of PanGloss, on the same words of several publicly available grammars, in steps and in instructions.`

## 6. Results

Each line of Table 3 stands alone. The versions, word lists and grammars differ from line to line. "H" marks a list of heavy words.

**Table 3.** Measured effect of selected changes, by strategy. The mark ° stands on a result that was counted in steps only and is close to zero. It is not evidence that the change gained or cost nothing there. Instructions are from the simulator (s) or the processor (p), where marked.

| Strategy | Change | Grammar and words | Steps | Instructions |
|---|---|---|---|---|
| Look ahead | root-end test moved ahead of the match ([#673](https://github.com/sillsdev/PanGloss/pull/673)) | North Sámi, 1,953; the same, 9 H; Indonesian, 70; Sena, 1,710 | −53.4%; −70.4%; −3.7%; −0.5% | not counted; −67.8% s, −64.5% p; −2.8% s; −0.1% s |
| | root and affixes fill a member, four parts together ([#1678](https://github.com/sillsdev/PanGloss/pull/1678)) | a small fusional grammar with affixes allowed in compounds, 582; test off → on | 658.8M → 8.04M | |
| | required template slots, when merged ([#77](https://github.com/sillsdev/PanGloss/pull/77)) | Sena; Aweti | −5.2%; −21.3% | |
| | the same test, later and on other word lists, on → off ([trials](https://github.com/sillsdev/PanGloss/blob/main/docs/research/parse-cost-weights-history.md)); steps marked ‡ are from an earlier trial | Sena; Swahili, 323; Mbugwe; Aweti | −0.6% ‡; −6.4%; +2.0% ‡; +2.3% ‡ | +2.5% p; +2.6% s; +6.0% p; +17.3% p |
| Stand-in | redundant restored segments, not exact as merged, see 3.2 ([#875](https://github.com/sillsdev/PanGloss/pull/875)) | Mbugwe | −34.8% | |
| | one choice in a run of equals, with a second rule ([#237](https://github.com/sillsdev/PanGloss/pull/237)) | Cebuano, 3,180 | −1.1% ° | |
| Once each | `(rule, shape)` transitions in `ShapeGraph` ([#481](https://github.com/sillsdev/PanGloss/issues/481)) | Tamil heaviest-24; Tamil core; base core; Mbugwe | 750M → 114M; 20.2G → 13.2G; 11.7G → 9.9G; 7.79G → 4.95G | −13% to −85% (heaviest Tamil); −3% to −85% (others); +0.78% (one light grammar) |
| | results of compound rules ([#1693](https://github.com/sillsdev/PanGloss/pull/1693)) | North Sámi, 617 | 656.4M → 327.3M | prototype, 30 words: divided by 2.49 |
| | equal results of one rule ([#1541](https://github.com/sillsdev/PanGloss/pull/1541)) | North Sámi, 500 H; Swahili, 499; Tamil, 500 | −24.3%; −1.4% °; 0.0% ° | |
| | root searches ([#96](https://github.com/sillsdev/PanGloss/pull/96)) | Sena; others | −21.3%; 0% to −1.2% ° | |
| At load | affixes by edge segment ([#95](https://github.com/sillsdev/PanGloss/pull/95)) | Cebuano; four others | −11.8%; 0% to −4.9% ° | |
| | rules that cannot follow ([#587](https://github.com/sillsdev/PanGloss/pull/587)) | a draft Swahili grammar, 11; Swahili in use | 256.7M → 0.45M; −0.12% ° | |
| Cheap first | sound-rule filter ([#1694](https://github.com/sillsdev/PanGloss/pull/1694)) | Cebuano; N. Sámi; Turkish; Tamil (instructions: 60, 60, 60 and 12 words) | −5.8%; −12.8%; −4.9%; −0.7% | −27.7%; −12.7%; −10.3%; −1.0%, all s |
| | could the pattern match ([#585](https://github.com/sillsdev/PanGloss/pull/585)) | Tamil, 24 H; Swahili; Sena | −74% to −87% on other lists; +1.6%; +0.6% | −84.9%; −4.0%; −0.3%, all p |
| Constant-factor (outside) | faster hashing ([#123](https://github.com/sillsdev/PanGloss/pull/123)) | six grammars | 0% | −16.3% to −47.7%, all s |

Changes that act on $D$, $m$ and $r$ gave the most extreme ratios, on grammars that have the problem. Elsewhere their steps changed little, and for most of them instructions were not counted there. The merged changes that act on $c$ helped, by very different amounts, every grammar on which their instructions were counted. The steps often understate this or miss it.

Of the 414 entries we reviewed, 74 that belong to one of the five strategies were rejected, closed, removed or replaced. In most of the cases we describe, the factor was already small or the test cost more than it saved, and both can be measured before anything is built. Some ideas lost readings, which matters most to users. In the C# parser one proposed root test gave a wrong "no" 334,508 times on Mbugwe ([machine#568](https://github.com/sillsdev/machine/issues/568)), and a bound on the length of a form rejected correct parses in the ordinary unit tests ([machine#601](https://github.com/sillsdev/machine/issues/601)). The first was found by checking the refusals without acting on them.

**The whole parser.** Everything so far compares PanGloss with itself. Table 4 compares two released programs, PanGloss 0.57.0 and the C# HermitCrab 3.9.8, the newest release at the time, on five public grammars with their public word lists.

**Table 4.** Elapsed time for parsing, eight processor cores for each program, night of 28 December 2026. "Pauses" is the time in which the C# program stood still to clean up memory, as a share of its parsing time. It includes a little of the loading.

| Grammar | Words tried | C# finished | C# | Pauses | PanGloss | PanGloss is faster by |
|---|---|---|---|---|---|---|
| Icelandic | 269 of 9,588 | 261 | 598 s | 69% | 0.077 s | about 7,700 times † |
| Tamil | 14,334 (all) | 14,250 | 501 s | 52% | 2.2 s | 220 times |
| Swahili | 6,705 (all) | 6,683 | 191 s | 62% | 1.0 s | 180 times |
| Cebuano | 7,044 (all) | 7,039 | 84 s | 73% | 0.89 s | 94 times |
| Turkish | 11,089 (all) | 11,066 | 50 s | 60% | 0.73 s | 68 times |

The times come from one machine and leave out loading on both sides. The C# program had ten minutes for each grammar. On Icelandic it had started 269 words when the time ran out, and PanGloss was timed on the same 269. The mark † says that other programs were busy during that C# run, which may have made it slower. A PanGloss time is the median of five runs, and a C# time is one run. Appendix B has the other conditions and compares the readings.

The factors must not be read as the gain from the five strategies. They cover the whole programs, with their languages, data structures, use of memory and threads. The C# parser also uses some of the same strategies, for instance a look-ahead for required slots ([machine#575](https://github.com/sillsdev/machine/pull/575)). How much each strategy contributes is the question of the missing ablation in Section 5.

## 7. Related work

**Undoing ordered rules.** Maxwell (1991) observed that the ambiguities created by undoing phonological rules multiply, and that most of them can be left unresolved until the lexicon is consulted. Maxwell (1994) describes the parser called Hermit Crab, which encodes these ambiguities in the form itself, including restored segments marked as optional. Strategy 3.2 is a continuation of that work. The alternative is to compile the rules. Kaplan and Kay (1994) showed that such rules denote regular relations as long as a rule is not allowed to apply to its own output, so that a whole cascade can be composed into one transducer. Karttunen, Kaplan and Zaenen (1992) went further for two-level rules and composed them with the lexicon as well. This is the limiting case of strategy 3.4. In our one trial a small composed network was slow to apply.

**Filtering and tabling in parsing.** Shieber, Schabes and Pereira (1995) treat parsers as deduction systems and note that relaxing the prediction step affects neither soundness nor completeness. Our condition (1) is the same idea for rule undoing. Van Noord (1997) describes *goal weakening*, which merges slightly different goals into a more general one, and *selective* memoization, which keeps results for some goals only. He reports that tables for the head-corner relation cost more than they brought, which agrees with our experience of the table for everything. Norvig (1991) showed that a simple top-down parser with automatic memoization behaves much like Earley's algorithm, and Johnson (1995) takes up the cases that this approach leaves open, left recursion above all.

**Typed feature grammars.** Kiefer, Krieger, Carroll and Malouf (1999) are closest to strategies 3.4 and 3.5. Their rule filter, computed off-line, records which rule can feed which, ruled out 50% to 60% of the failing unifications, and saved about 45% of parsing time. Their *quick check* compares a few feature paths that fail often before it attempts a full unification. They too insist that no legal rule application may be ruled out. Munteanu and Penn (2004) find by static analysis of the grammar which feature paths will cause a unification to fail, and index on them; that is strategy 3.4 applied to retrieval from a chart.

**State-space search.** Undoing independent rules in every order is the problem that partial-order reduction addresses in model checking (Flanagan and Godefroid 2005). That method keeps one order per class. Here every order is a reading, so the skipped ones would have to be put back, and the possible gain was small (3.2).

**Measuring parsers and finding slow cases.** Oepen and Carroll (2000) argue for detailed and comparable profiles of parsers on shared test data. Goldsmith (2009) fits power laws to execution counts over inputs of growing size, and PerfFuzz (Lemieux and others 2018) generates inputs that trigger pathological behaviour. We know of no application of either to grammars, where the "input" to be grown is the grammar. We think it would be useful.

## 8. Limits

The evidence has several weaknesses. The grammars are few and were not chosen at random. They are those that people were working on, and most changes were prompted by the grammar on which their gain is largest. Many figures come from different versions of the parser and the grammars, so Table 3 supports statements about single changes and no statement about the whole.

The model parser was written by us to show the strategies, and its cost measure is ours. It charges one comparison per segment when a key is built, for instance, and another charge would move the point at which tables pay. It also assumes that a full match reads the whole form even when it fails. Much of the 60% that strategy 3.5 saves alone follows from that assumption. The example grammar is tiny, and its percentages should not be expected elsewhere.

The proofs are sketches at the level of the search. They assume that the code computes the tests they describe, and the lost reading in 3.2 shows that this assumption can fail. For the code itself we have tests and not proofs.

Finally, the only other parser we compare with is the C# HermitCrab, of which PanGloss is a port. Neither the times in Table 4 nor the differences in Appendix B say how either would compare with a parser of another design.

## 9. Conclusion

A parser that undoes rules spends most of its time on possibilities that come to nothing. Five strategies reduce this waste, and each is aimed at one source of it: dead states, equal forms, repeated paths, hopeless rules, and expensive failures. Their conditions for safety are simple to state. A "no" must be certain, a stand-in must mean the same to every reader and give each derivation once, a key must contain every input, and a list must contain every rule that could apply.

Knowing when to use them takes measurement. The factor to attack differs from grammar to grammar, the strategies take work away from each other, and a test that once paid can become the main cost. The counts in Table 1 have to be made before anything is built, and made again when the parser around the change has changed.

## References

Full records are in `optimization-paper.bib`.

- Barton, G. Edward. 1986. [Computational complexity in two-level morphology](https://aclanthology.org/P86-1009/). *ACL*, 53–59.
- Flanagan, Cormac, and Patrice Godefroid. 2005. [Dynamic partial-order reduction for model checking software](https://doi.org/10.1145/1040305.1040315). *POPL*, 110–121.
- Goldsmith, Simon Fredrick. 2009. [Measuring empirical computational complexity](http://www2.eecs.berkeley.edu/Pubs/TechRpts/2009/EECS-2009-52.html). PhD dissertation, University of California, Berkeley.
- Johnson, Mark. 1995. [Memoization in top-down parsing](https://aclanthology.org/J95-3005/). *Computational Linguistics* 21(3), 405–417.
- Kaplan, Ronald M., and Martin Kay. 1994. [Regular models of phonological rule systems](https://aclanthology.org/J94-3001/). *Computational Linguistics* 20(3), 331–378.
- Karttunen, Lauri, Ronald M. Kaplan, and Annie Zaenen. 1992. [Two-level morphology with composition](https://aclanthology.org/C92-1025/). *COLING*.
- Kiefer, Bernd, Hans-Ulrich Krieger, John Carroll, and Rob Malouf. 1999. [A bag of useful techniques for efficient and robust parsing](https://aclanthology.org/P99-1061/). *ACL*, 473–480.
- Koskenniemi, Kimmo, and Kenneth Ward Church. 1988. [Complexity, two-level morphology and Finnish](https://aclanthology.org/C88-1069/). *COLING*.
- Lemieux, Caroline, Rohan Padhye, Koushik Sen, and Dawn Song. 2018. [PerfFuzz: automatically generating pathological inputs](https://doi.org/10.1145/3213846.3213874). *ISSTA*, 254–265.
- Maxwell, Michael. 1991. [Phonological analysis and opaque rule orders](https://aclanthology.org/1991.iwpt-1.13/). *Second International Workshop on Parsing Technologies*, 110–116.
- Maxwell, Michael. 1994. [Parsing using linearly ordered phonological rules](https://aclanthology.org/W94-0206/). *Computational Phonology: First Meeting of the ACL Special Interest Group in Computational Phonology*, 59–70. Also [arXiv:cmp-lg/9411015](https://arxiv.org/abs/cmp-lg/9411015).
- Munteanu, Cosmin, and Gerald Penn. 2004. [Optimizing typed feature structure grammar parsing through non-statistical indexing](https://aclanthology.org/P04-1029/). *ACL*.
- van Noord, Gertjan. 1997. [An efficient implementation of the head-corner parser](https://aclanthology.org/J97-3004/). *Computational Linguistics* 23(3), 425–456. Also [arXiv:cmp-lg/9701004](https://arxiv.org/abs/cmp-lg/9701004).
- Norvig, Peter. 1991. [Techniques for automatic memoization with applications to context-free parsing](https://aclanthology.org/J91-1004/). *Computational Linguistics* 17(1), 91–98.
- Oepen, Stephan, and John Carroll. 2000. [Parser engineering and performance profiling](https://doi.org/10.1017/S1351324900002394). *Natural Language Engineering* 6(1), 81–97.
- Shieber, Stuart M., Yves Schabes, and Fernando C. N. Pereira. 1995. [Principles and implementation of deductive parsing](https://arxiv.org/abs/cmp-lg/9404008). *Journal of Logic Programming* 24(1–2), 3–36.
- SIL Global. [Machine](https://github.com/sillsdev/machine), a natural language processing library that contains the C# HermitCrab. Software.
- [PanGloss](https://github.com/sillsdev/PanGloss). Software, version 0.57.0.

## Appendix A. Steps, simulator and processor

To see how far the simulator and the steps can be trusted, we compared four pairs of released versions on up to six grammars, 18 comparisons in all, by three measures. The processor has a counter of retired instructions, which was read in five rounds for each side. Table A1 shows six of the comparisons. The others are in [`paper-measurements.md`](paper-measurements.md).

**Table A1.** Change from one released version to a later one, by three measures. Each pair contains all changes between the two releases, so a line says something about the measures and nothing about a single change. We did not check for every pair that a step meant the same in both releases, which may explain part of a gap.

| Releases | Grammar | Processor's counter | Simulator | Steps |
|---|---|---|---|---|
| 0.41 to 0.42 | Tamil | −16.1% | −16.0% | −0.8% |
| 0.51 to 0.52 | Cebuano | −42.5% | −42.2% | −34.6% |
| 0.51 to 0.52 | Tamil | −10.5% | −10.4% | −4.8% |
| 0.47 to 0.48 | North Sámi | −8.8% | −9.6% | −13.1% |
| 0.54 to 0.57 | Swahili | −9.9% | −10.0% | −6.5% |
| 0.54 to 0.57 | Icelandic | +0.7% | +0.7% | 0.0% |
| all 18: largest distance from the processor | | | 0.84 points | 15.4 points |
| all 18: mean distance | | | 0.20 points | 2.98 points |

A step count alone never proves that a change gained nothing. The release in the first line contains [#1290](https://github.com/sillsdev/PanGloss/pull/1290), which moved some copying behind a cheap question and left the steps of every word it was checked on unchanged. The Icelandic line shows the opposite case, a small loss that the steps did not record. In the 12 comparisons in which the processor saw a change of 1% or more, the steps had the right sign. That is no rule, however. They had the wrong one for the required-slot test on Sena and on Swahili (Section 5), and [#585](https://github.com/sillsdev/PanGloss/pull/585) raised the steps on Swahili by 1.6% and lowered the instructions by 4.0%. The definition of a step has also changed several times, so step counts of different versions can be compared only if it stayed the same between them. The same doubt applies to some rejected ideas, whose bounds are counts of the parser's own work.

The simulator has limits too. It ignores the memory system, and our 18 comparisons come from one processor and cover parsing without loading. For a single filter it was further from the processor than for whole releases: 3.3 points for #673 (Section 5), and for the required-slot test on one Cebuano grammar the two read +0.1% and +5.6% ([#294](https://github.com/sillsdev/PanGloss/issues/294)). The second gap may come from work outside the function that the simulator counts, such as writing the output, but this was not settled. A release mixes many changes and can hide such gaps.

We no longer use elapsed time to compare two versions of PanGloss. The table of all states in 3.3 and the composed network in 3.4 are early trials of that kind. The comparison with the C# parser in Table 4 uses elapsed time because the two programs do not share a count of steps.

## Appendix B. PanGloss and the C# parser

**Conditions of Table 4.** The machine was an Intel i7-12700, with Linux under Windows. The C# program had 4 GB of memory for each grammar. Since it is stopped by time on the Icelandic list, the factor for the whole list is probably larger, while the busy machine may have made that run look slower than it is. All other runs had a quiet machine. The C# times include the pauses for memory. On the four lists that it completed, the words that the C# program did not finish ended in an error. PanGloss did not parse the same number of words there, because they contain letters that the grammar does not define.

**Readings on real word lists.** The two parsers do not always agree. For Turkish and Cebuano we compared the readings, as sequences of roots and affixes, on every word that both finished. Table B1 gives the differences by cause.

**Table B1.** Words on which the readings of the two parsers differ, by cause.

| Cause | Turkish, of 11,066 words compared | Cebuano, of 7,039 words compared | PanGloss gives |
|---|---|---|---|
| harmony variable left unfilled in C# | 34 | 0 | fewer readings |
| the same, together with the last cause | 2 | 0 | fewer readings |
| C# tests the environment of an affix or root at each piece when it is split | 0 | 40 | more readings |
| class of sounds listed by its members | 0 | 6 | one more on 1 word, one or two copies fewer on 5 |
| all | 36 | 46 | |

In the first row, the C# parser leaves the variable of a vowel harmony rule unfilled and so accepts a form that the grammar does not generate. The shared conformance suite counts this as [a defect in C#](https://github.com/sillsdev/machine/issues/746). The defect in the third row is [known](https://github.com/sillsdev/machine/issues/630), and a C# parser with a correction for it agrees with PanGloss on all 40 words. In the last row the two parsers read a class of sounds that is listed by its members differently: PanGloss admits only the listed sounds, and C# admits every sound that has the features they share. Here the suite's ruling is that C# is right, because FieldWorks defines such a class this way on purpose, and [PanGloss will change](https://github.com/sillsdev/PanGloss/issues/1895). So on 6 Cebuano words, and in part on 2 Turkish ones, PanGloss is the parser that is wrong.

PanGloss gives no reading at all for 8 of the 36 Turkish words. Nobody who knows Turkish has judged the extra C# readings one by one. The C# side of Table B1 is a development build, which gives the same totals of readings as version 3.9.8.

For the other three grammars only the number of readings was compared. It was the same for every word of Tamil and Swahili and for the 261 Icelandic words that the C# program finished, which does not show that the readings are the same. The raw results of the benchmark are [in the repository](https://github.com/sillsdev/PanGloss/tree/main/tools/bench/results/2026-12-28).

**Random grammars.** Recent random tests on invented grammars found several cases in which PanGloss misses a reading that C# gives, among them [#1893](https://github.com/sillsdev/PanGloss/issues/1893), [#1894](https://github.com/sillsdev/PanGloss/issues/1894), and one being corrected in [#1889](https://github.com/sillsdev/PanGloss/pull/1889). In the latest of these tests every difference on the words compared has been traced to a cause. The random grammars do not cover every kind of rule, so more differences may follow. Speedups should not add to the list of differences. #875 did, for a time.

## Appendix C. The order of two questions

A change merged on 2026-12-29 shows the ordering rule of 3.5 at work ([#1891](https://github.com/sillsdev/PanGloss/pull/1891)). Before the full match of an affix rule, the parser can ask whether the category of the rule fits and whether the edge of the form can carry the affix. The first version of the change asked about the edge first.

**Table C1.** One change in two versions, of which the second was merged, 500 words per grammar, instructions counted by the simulator. Three of the four grammars changed between the two runs, and each version was compared with the parser without it on the same grammar.

| Asked first | Unit | Turkish | Icelandic | Swahili | Tamil |
|---|---|---|---|---|---|
| edge | instructions | −17.2% | +5.5% | +4.0% | +2.5% |
| | steps | −7.8% | −3.0% | −0.6% | −0.3% |
| category | instructions | −17.0% | −2.8% | −1.4% | −0.7% |
| | steps | −7.1% | −4.1% | −0.5% | −0.3% |

A profile of the Icelandic words explains the loss. The category refuses about nine tries in ten, and the edge, when asked first, about one in seven. The parser therefore looked at edges 1.47 million times where it had done so 0.24 million times before, and this made up about nine tenths of the extra instructions. With these two rates, the comparison in the proof of 3.5 says that the edge question belongs in front only if it costs less than about a sixth of the category question.

With the category first, the change is a gain on Turkish, Icelandic and Swahili. Tamil's −0.7% is smaller than the 0.84 points by which the simulator missed the processor in Appendix A, so it is too close to call. The change also saves 7.6% of the instructions on Cebuano, and on 20 heavy North Sámi words it costs 0.2% more, which is again too close to call. The steps fell in both versions on every grammar and gave no sign of the loss.

Three limits apply. The first version failed seven tests of the repository, so it is evidence about cost and nothing else. The counts were taken on the pre-merge branch commit (`e73c3904b`), before some small corrections from review, and were not repeated on the squash-merged commit (`65560430c`). In addition, `dispatch_affix` runs before `self.tick()` and charges one work unit per dispatch set (`charge_refusal`) for all edge-refused rules rather than one tick per refused rule, so pre- and post-#1891 step counts in Table C1 are not on the same accounting unit. The overhead of a filter is also a case that Section 5 asks to check by processor time, and this has not been done.
