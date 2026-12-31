# How a compound non-head that carries affixes is found cheaply

A compound rule that sets `inflectBeforeCompounding` or `deriveBeforeCompounding` (divergence 143) may join a first member that carries up to two affixes. The bounded pass that finds such a member (`pg-rules/src/morph/affixed_non_head.rs`) asks, at every split, what each allowed rule would leave, and looks each remainder up. Nearly all of that work finds nothing.

`pg-rules/src/morph/affixed_filter.rs` turns the question round. One walk of the word through the root trie says where a root can end. From there the affixes' inserted segments, kept in a small trie, say where a root with one, two or three affixes can end, and which affix is then outermost. A split where no such form ends is skipped. Elsewhere only the rules the walk names are unapplied. The pass itself still does the unapplying and synthesis still confirms, so the filter never makes a reading. It only withholds rule applications.

Three more parts work with it: the parts of speech a chain of rules needs, an early synthesis of the member alone, and a memo that lives for one parse. All four sit behind one switch, `EngineSwitches.cache.affixed_non_head_filter` (on by default). With it off the pass tries every allowed rule at every split, which is how `pg-parse/tests/affixed_nonhead_filter_gate.rs` compares full readings.

## What the filter promises

If some chain of at most `d` allowed unapplications turns a shape into one the root search answers, the chain's first rule is in the set the filter gives for that shape and `d`. The pass applies this at each of its levels with the applications still left, so by induction every chain that reaches a root is still walked. The capped flag depends only on chains that reach a root, so it is unchanged too.

Cases, by affix allomorph:

- **Plain.** The right-hand side copies the whole input once, in order, as one uninterrupted run. Segments are inserted only before and after it. No input part can match nothing and be restored as segments (`copies_whole_input`). Undoing such an affix leaves a verbatim slice of the shape, and the material removed is exactly the inserted constraints, tested with the same `flat_unifiable` the matcher uses. Whatever the copied parts demand of the stem is ignored, which only widens the answer. This covers prefixes, suffixes, circumfixes and null affixes.
- **Opaque.** Every other allomorph: infix, reduplication, truncation, modification, reordering, and a rule of another character table. It is always in the set. A plain rule that could come before one is admitted on its own segments alone, because the stem below an opaque rule is unknown.

Phonological rules have already been undone when a compound rule splits the word, and they leave optional segments (a deleted segment put back, an epenthesis taken off) and stars (a deletion that may have happened any number of times). The walk passes over an optional segment wherever the matcher or the root search may. A stem keeps the stars next to it even when the affix took a copy, so a position next to a run of stars stands for the whole run.

Two things the filter relies on outside the lexicon: an allomorph whose analysis pattern does not compile has no matcher and never unapplies, and a chain of slot rules is read only if one non-final template takes it in slot order, so a chain no template can take, whatever is added below it, is not extended.

A supplied-root overlay does not weaken it: the pass reads only the grammar's own roots. The overlay's roots still get the ordinary search at every split.

## Parts of speech along a chain (`Chains`)

A compound rule states the features its non-head must have, and each affix states what it needs of its stem. Undoing an affix replaces the features of the word by what the stem must have had (`ana_syn_fs`, the function the analysis itself uses). Starting from the rule's `non_head_required_syn_fs`, every chain of at most three allowed rules gives such a state. A chain is kept only when some root of the grammar fits its state. The state also records whether a derivational rule came off, because the productivity restriction is tested on the root only when none did.

This refuses no reading. A member that synthesis accepts gives, at each step back, features that unify with the state of the chain so far: the affix's required features unify with its stem's, the features an affix sets are removed from the state before the stem is asked for them, and a value the affix leaves alone passes through both. So the root's features unify with the last state, and that is the test (`stem_takes_root`). A blocked form is no exception. When a lexical family replaces a derived stem by an irregular entry, the features of the word already include that entry's, and its bare root is also found directly at the same split.

A rule with more than 63 states falls back to one state that takes every root. The plan is built once per rule when the grammar is compiled.

## A member that cannot finish is dropped early

Before the pass's candidate is given to the head's analysis, the member is replayed alone through synthesis (`member_can_finish`). It is the code that later finishes the member inside the compound, and that code reads only the member, never the head. A member it cannot finish would fail for every head, so dropping it loses nothing. Without this step such a member costs one whole analysis of the head.

## What one parse keeps (`AffixedMemo`)

The same first-member shape comes back at many splits of one word, below different affixes of the head. The memo keeps, for one parse, where the first members of a shape can end and which members the pass found. Its key is the rule, the stratum and the exact shape. Those three determine the answer, because the pass starts from a new word with no trail. A repeat is charged one work unit for the ends, and one plus the number of words for the members. The capped flag is stored with the members and raised again. Nothing is stored from a search that the work cap stopped. The size and accounting rules are in `docs/development/memoization-exceptions.md`, exception 6.

## What was checked

`pg-parse/tests/affixed_nonhead_filter_gate.rs` parses every string of two to four letters with 432 small invented grammars, with the switch on and off, and compares the sorted readings and the capped flag; it also checks that no reading of the grammar without the option is lost. A grammar is one of 12 affix sets, 6 phonologies, 4 kinds of affix and, without phonology, 4 ways to join the members. The affix sets cover infixes, reduplication, truncation, modification, restored material, null affixes, inflection-class limits, a doubled segment that one deletion star can stand for, and a third affix that the bound refuses. The phonologies include a deletion of one segment and of any number, an epenthesis and a change that merges two segments. The kinds are slot rules, derivational rules, derivational rules that change the part of speech, and both options at once with a required slot. One root is limited to a stem name and one derived form is blocked by an irregular one. The test tries five letters only where the bound needs them; one run with five letters throughout also agreed. The same file compares a banned rule or template, the fired rules, supplied roots and observed parses.

Argued but not tested: a compound rule with more than 63 chain states, a memo that reaches its limit, and an allomorph whose pattern does not compile.

The readings are the same, but two readings of one word may come out in another order, because a dropped candidate no longer holds a place in the list.

A split's results are deduplicated by head shape, root allomorph and the rules taken off the non-head. Without the rules in that key an affixed member could hide the bare member of the same root, and which one survived depended on the order of the splits. The first-member walk makes the matcher try the splits in another order. With the old key, 41 of 264 of these grammars lost a bare reading with the filter on and none did with it off, where the bare member happened to come first. The key keeps both in either order.

## Cost

Work steps against the same engine without the four parts. "Off" has no option set.

| list | off | inflect before | inflect after | derive before | derive after |
|---|---|---|---|---|---|
| large suffixing grammar, one noun compound rule, 100 words | 28.39M | 34.21M | 27.88M | 35.85M | 27.88M |
| invented right-headed grammar with genitive classes, 500 words | 1.28M | 4.36M | 1.54M | 2.82M | 1.34M |
| small fusional grammar (143 roots, 21 phonological rules), whole noun template opened, both compound rules, 582 words | 6.72M | 658.8M | 8.04M | - | - |
| the same grammar, 60 words chosen for compounds | 5.75M | 129.2M | 7.82M | - | - |
| the same grammar, 11 further words chosen for compounds | 1.01M | 196.7M | 3.44M | - | - |

In the invented grammar 116 words gain readings from inflect. The other 384 cost 1.03 times the off figure. The gain is therefore the price of the new readings, not of the search for them. The first line is below the off figure because the memo also saves repeated walks for bare first members.

In the small fusional grammar no word of the 582 gains a reading, yet inflect costs 1.20 times the off figure: about a quarter of the words hold a short root with an ending that really segments. Of the 60 words chosen for compounds 6 gain a reading. Every answer in the table is the same with the filter on and off.

A stress case remains dear: when a full case template is open inside compounds and both members really segment, inflect costs 1.31 times the off figure (6.7 times without the filter) on 100 words. There the extra candidates are complete analyses. Merging head analyses that differ only in their non-head would be the next step, in the shared cascade.
