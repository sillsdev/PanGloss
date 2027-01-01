# Optimization research ledger

One row per parser-speedup idea, including landed, rejected and open ones. Maintained by `.claude/skills/optimization-research/SKILL.md`; landing
is `.claude/skills/land-an-optimization/SKILL.md`. Entry format: `.claude/skills/optimization-research/references/ledger-format.md`.
Synthetic data only: no real-language words, project names or home paths. Counts are work steps or instructions unless stated.

Seeded 2026-11-27 from a survey of `docs/research/`, PanGloss issues and `sillsdev/machine` performance issues. Rows marked (survey) are summarised
from issue titles and first paragraphs and have not been re-measured here; check the linked issue before relying on a number.

Incoming work from other agents goes in `drafts/` (one file per idea, in the entry format). The research lead folds each into this file and deletes the draft.
Folded 2026-11-27: the smoking-guns list, the exponent-clamping research and the graph-sharing research (sections below). Long entries live in their own files in this directory.

Sections: [next to optimize](#next-to-optimize-2026-12-31), [owner policy on memos](#owner-policy-on-memos-2026-11-27), [2026-11-27 smoking guns](#2026-11-27-smoking-guns), [2026-11-27 prioritisation pass](#2026-11-27-prioritisation-pass), [2026-12-08 screen pass](#2026-12-08-screen-pass), [entries](#entries).

## Next to optimize (2026-12-31)

The order is set in two epics; this section only points at them. It replaces the 2026-12-21 table and the orders in the [2026-12-08 screen pass](#2026-12-08-screen-pass) and the [2026-11-27 pass](#2026-11-27-prioritisation-pass).

- **Parser and speller, not the screen:** PanGloss #2110. Round 1 is core deepening and parity (#2105, #2106, #2109, #2107). Round 2 is MorphLM and ranking (#1785), core parser (#1878, #1953), synthesis census first (#2108 before #550, #573, #1271; see the [census](#2026-12-31-synthesis-census)) and speller speed (#2073, #2000, #1849). Round 3 is packaging and size. Also open: the compound deletion-filter cost (#2102) and allocator share (#548).
- **Screen, parked until the owner unparks it:** PanGloss #2118, the 10x redesign. In order: #2112, #2113, #2116, #2111, #2115, #2114, #2117, each behind its own measurement experiment (#2114's surface-DFA gate was missed: see [query-surface-dfa](#query-surface-dfa)).

**Where the time went on 2026-12-21**, before the wins landed since (measured on 5,000 random words per grammar, one thread, user CPU, start-up subtracted; Linux on a loaded box, provisional; "query" is a run of single-object queries after #1547):

| grammar | plain screen, ms per word | full parse, ms per word | parse / screen | query run, ms per word | parse / query |
|---|---|---|---|---|---|
| tam | 0.03 to 0.05 | 4.1 | about 100 | 2.4 (20 affix, root, template and slot queries), 4.9 (20 phonological rules) | 1.7, 0.8 |
| swh | 0.01 | 1.5 | about 100 | 0.09 (7 phonological rules) | about 15 |
| sme | 0.03 to 0.05 | 35.6 | about 1,000 | 3.6 (16 phonological rules) | about 10 |

The plain screen is far past the owner's target of ten times cheaper than a parse. The query screen misses it on tam, because each query runs its own chain of automata over the same word.

## Ideas

| Idea | Status | Target blowup | Issues | Entry |
|---|---|---|---|---|
| query-surface-dfa | rejected: build over 2 s per object against a 2 ms gate, 0 of 55 objects built within 100,000 layer-state tuples on tam (30 affixes, 5 roots), swh (8 affixes) and sme (8 affixes, 4 roots) (2026-12-31, this entry) | every `queryWords` / `screen --query` word runs the marked chain for a root or affix the word cannot spell | #2114, #2118 | [entry](#query-surface-dfa) |
| split-class-one-constraint | landed (#1889, merged 2026-12-29; steps on 481 synthetic-variant words, against the unsplit table: 1.42x before, 1.08x after) | every segment test of a class that spans two identity words run twice, doubling again at each position under a repeat | #1873, #1889, #1842 | [entry](#split-class-one-constraint) |
| compound-rows | landed (#1693) | a compounding rule searching an equal shape again within one word | #1685; sillsdev/machine#653 | [entry](#compound-rows) |
| affix-edge-refusal | landed (PR #1891, merged 2026-12-29; measured: instructions -18% on a Turkish grammar of today, -17% on an older one, -8% on ceb, -3% on isl, -1.4% on swh, -0.7% on tam, +0.2% on 20 heavy sme words; readings identical) | every affix rule pays for a whole attempt on a word whose edge it cannot match | #1842 | [entry](#affix-edge-refusal) |
| affixed-non-head-filter | landed (PR #1678, merged 2026-12-24; #934 closed) | every allowed affix tried on every compound split, twice over, in a grammar that sets a before-compounding option | #934 | [entry](#affixed-non-head-filter) |
| screen-first-batch | landed (PR #1568, merged 2026-12-22; `batch --screen-first`, opt-in; measured: user CPU on 5,000 words down 43% on sme, 18% on tam, 8% on swh; Linux, provisional) | a full parse of words the grammar cannot parse | PanGloss #1553 | [entry](#screen-first-batch) |
| query-one-pass-marks | rejected (2026-12-31, #2116 gate failed: PinScreen 4–9x slower on tam, ~20x slower on sme) | one marked chain per query and word in `screen --query` | PanGloss #739, #1555, #2116 | [entry](#query-one-pass-marks) |
| screen-guided-parse | rejected (2026-12-31, #1556: built and timed with the read-out included; on sme the read-out costs about 1.4 s per word against about 10 to 30 ms to parse it and stops at the step cap, so no word is guided; the by-deletion gain of 1.80x median on sme, 1.54x on tam, 1.44x on swh excluded the read-out) | rules tried on every form though no reading of the word can use them | PanGloss #1556 (gate: PanGloss #762) | [entry](#screen-guided-parse) |
| deletion-tail-filter | landed (#1725, merged 2026-12-29; with one restored-segment node per gap holding a set of sounds; off where its load-time condition fails; filter on against off, grammars of 2026-12-28: Northern Sámi 500w 0.213x steps / 60w 0.346x, Icelandic 40w 0.911x; it acts on none of Tamil, Turkish, Swahili, Cebuano; 0 reading diffs; 48,295 acting fuzz grammars, 1 lost, whose shape now switches the filter off; 3 seeds of one declined shape still lost) | a deleted segment restored in places the rest of the word can never follow | PanGloss #1556, #1725 | [entry](#deletion-tail-filter) |
| screen-fused-last-layer | landed (#1184, merged 2026-12-11) | the pre-image of the layer next to the top, built for every word | PR #1184 | [list](#landed-screen-work-2026-12) |
| screen-identity-early-yes | landed (#1223, merged 2026-12-12) | passes run after a `yes` is already certain (Amharic) | PanGloss #1137 | [list](#landed-screen-work-2026-12) |
| query-shared-tables | landed (#1475, merged 2026-12-18) | plain tables rebuilt for every query | PanGloss #739 | [list](#landed-screen-work-2026-12) |
| query-two-phase-aggregate | landed (#1481, merged 2026-12-19) | every query run on words no query marks | PanGloss #739 | [list](#landed-screen-work-2026-12) |
| query-fused-marked-last | landed (#1547, merged 2026-12-21) | the marked pre-image of the layer next to the top | PR #1547 | [list](#landed-screen-work-2026-12) |
| surface-nfa-tier1 | landed (#2115, #2073; #2115 dev `[optimized]` gate: 4/5 core grammars 0.09–0.41 MiB, yes/no 7.8–57×, edit-2 5.03–13.25× with 0 `ball_capped`, 0 FN/over across 73,168 queries; #2073 raised caps to 48 MiB / 32M eps-free arcs / 1.5M bisim states with worklist partition refinement keeping the largest block: `sme` now compiles at 38.58 MiB in 10.68 s (`SCRN` 48,413,631 B / 46.17 MiB <= 48 MiB WASM pack cap), 2.872 -> 0.077 ms/form / 145,996 -> 288 steps/form, `speller-bench` p50 `d1_kbd` 1422.8 -> 322.0 ms, `d1_rand` 1999.4 -> 329.1 ms, `d2` 2008.1 -> 1003.0 ms, `tier0` p95 359.5 -> 15.8 ms; `ceb` failed probe cold build 15.48 -> 34.01 s) | per-word backward pre-image and edit-ball products for plain screen and suggest | PanGloss #2115, #2073 | [list](#landed-screen-work-2026-12) |
| wildcard-shares-rule-cache (the stems wildcard morpher reuses the base morpher's rule cache) | landed (PanGloss #1280, merged 2026-12-14; 1.11 G instructions per lexicon revision removed; callgrind on Linux, provisional) | a second RuleCache::build per lexicon revision for the wildcard morpher (~1.1 G instructions on tam) | PanGloss #1271 | [entry](#wildcard-shares-rule-cache) |
| partial-aware-final-template-refusal (keep the analysis-side final-template check for words that cannot reach a partial rule) | landed (#1155, part of #1036) | chains of template, rule, template that synthesis refuses, once any rule is partial and HermitCrab turns the check off grammar-wide (AnalysisAffixTemplateRule.cs:74) | PanGloss #1036; machine#643 | [entry](#partial-aware-final-template-refusal) |
| multi-msa-pair-gate (dead adjacent affix pairs) | landed (PR #587) | sibling MSAs of one affix multiplying analysis candidates that synthesis rejects at the outer rule's feature gate | PanGloss #584 | [entry](#multi-msa-pair-gate) |
| shape-table (per-word shape graph) | landed | same rule re-matched on the same shape across parent paths | PanGloss #481, PR #488; machine#653 | [entry](#shape-table) |
| match-memo (per-parse rule-match memo) | landed, superseded by shape-table | same as above | PanGloss #477, PR #480 | [entry](#match-memo) |
| root-trie-cache | landed (standing-approved cache; one of seven listed in `memoization-exceptions.md`) | repeated root-trie searches in one word | PanGloss #92 | [entry](#root-trie-cache) |
| analysis-memo-bounds | landed in port, memo later removed | analysis memo OOM on explosive words | divergence 045 | [entry](#analysis-memo-bounds) |
| analysis-memo-net-cost | rejected: each step about 3x dearer and memory 363 MB against 43 MB (44 words, memo-is-a-net-cost.md) | memo overhead exceeds hits | divergence 045 | [entry](#analysis-memo-net-cost) |
| live-frontier-streaming | landed (Fix B) | in-flight search frontier memory | none | [entry](#live-frontier-streaming) |
| work-cap | landed (the cap; containment, not a speedup; #144 (explicit language bounds) still open) | non-terminating words | PanGloss #144 (open) | [entry](#work-cap) |
| shape-table-lazy-rows | idea, owner decision needed | shape-table overhead on low-repeat grammars (+0.78% on one light grammar) | follow-up to #481 | [entry](#shape-table-lazy-rows) |
| fst-dedupe-instances | rejected: 112 of 20,000 fuzz cases differ (machine#594) | duplicate FST traversal instances | machine#594 | [entry](#fst-dedupe-instances) |
| fst-two-pass-traversal | rejected: arc checks down only 1.6% for 2.3x traversal instances (machine#596) | FST arc checks | machine#596 | [entry](#fst-two-pass-traversal) |
| final-template-prune | rejected: 0 prunes on three real grammars (machine#590) | final-template interleaving | machine#590 | [entry](#final-template-prune) |
| lexical-reachability-splits | rejected: ceiling 2% of clones and 9% of traversals (machine#585) | compounding split materialisation | machine#585 | [entry](#lexical-reachability-splits) |
| expand-alternatives-memo | rejected: word clones unchanged at 4,747,013 (machine#584) | synthesis `ExpandAlternatives` | machine#584 | [entry](#expand-alternatives-memo) |
| edge-segment-prefilter | rejected: 0 work steps saved, time only (machine#564) | affix prefilter | machine#564 | [entry](#edge-segment-prefilter) |
| root-substring-prune | rejected: +7.7% total work (machine#572, closed unmerged); do not port | analysis outputs with no root | PanGloss #23 (open); machine#562, PR #572 | [entry](#root-substring-prune) |
| optional-run-enumeration | open (the sound alternative to the deletion prune; estimated ceiling 68% to 75% work) | optional-segment runs in affix-process matching | machine#635 | [entry](#optional-run-enumeration) |
| copy-agreement-empty-copy | landed upstream (machine#645, which closed machine#634) | copy-agreement prune keeps empty copies | machine#634 | [entry](#copy-agreement-empty-copy) |
| share-frozen-shapes | open | deep copy of Shape per Word clone | machine#593, #592 | [entry](#share-frozen-shapes) |
| share-frozen-featstructs | open | deep copy of feature structures per clone | machine#595, #587, #588, #589 | [entry](#share-frozen-featstructs) |
| stratum-streaming | open | per-word memory across strata | machine#639 | [entry](#stratum-streaming) |
| alternatives-as-diffs | open | per-word memory of folded analyses | machine#640 | [entry](#alternatives-as-diffs) |
| required-slot-lookahead-costs | landed (#1934, merged 2026-12-29; C1 interned required-slot summaries and call-local bitmask lookahead; ceiling was 17% of parse instructions on 80 random tam words, callgrind, provisional) | repeated scans in the required-slot look-ahead | machine#598; PanGloss #66, #65, #1884, #1934 | [entry](#required-slot-lookahead-costs) |
| shared-template-slot-batches | open (port waits; slot walk exists, per-template look-ahead not ported) | per-template re-walk of trailing slots | machine#546, #566; PanGloss #66 | [entry](#shared-template-slot-batches) |
| restriction-driven-pruning | parked (PanGloss #90, comment of 2026-11-03) | restricted affixes and clitics tried on every word | PanGloss #90 | [entry](#restriction-driven-pruning) |
| ordered-matches-rescan | open | k rescans for the k-th environment match | PanGloss #15 | [entry](#ordered-matches-rescan) |
| template-clone-deferral | open (wall-clock only) | clone per template in analysis | machine#586 | [entry](#template-clone-deferral) |
| fst-flat-registers | open (wall-clock only) | FST traversal registers | machine#591 | [entry](#fst-flat-registers) |
| tracing-keeps-merging | open | tracing disables equivalent-analysis merging | machine#565 | [entry](#tracing-keeps-merging) |
| emission-lexical-cull | open | candidates culled only after emission | machine#512 | [entry](#emission-lexical-cull) |
| measurement-noise | open (tooling, not an idea) | Windows instruction counts spread about 0.6% per round | PanGloss #260 | [entry](#measurement-noise) |
| unordered-stratum-order-explosion | parked, measured | unordered-stratum rules explored in every order: 2.25x total, 3x to 11x on the heaviest words (one heavy Bantu grammar); the lever is synthesis of the expanded variants | PanGloss #574 | [file](unordered-stratum-order-explosion.md) |
| screen-layer-minimisation | landed (#676 for #669, and #697), measured on the forward screen that #997 replaced (screen cold time about 100 ms to about 100 us per word on one Bantu grammar; relation-exact); the backward screen still reads this per-layer reduction | redundant states inside cascade layers multiplying the screen DFA's tuples (2,318 Zone 0 states, about 37 distinct) | PanGloss #669, #662, #676, #697 | [file](screen-layer-minimisation.md) |
| screen-run-composition | landed (backward screen slice 1: #1047, steps tam 163.7M to 103.0M, sme 172.1M to 24.1M, rows identical; slice 2, #1134, merged 2026-12-10 (tag-writing layers, blocks of up to three copies, keep 600%): tam instructions per word 5.54M to 2.86M, sme 1.33M to 0.74M, rows identical; forward screen: landed as #703, removed with it by #997 on 2026-12-08; backward screen: prototype 2.1x to 8.2x fewer steps per word on four grammars with identical rows; earlier measurement above) | one pre-image and one reduction per layer per word (28 and 36 per word on two lane grammars), half to three quarters of them changing nothing | PanGloss #703, #997 | [file](screen-run-composition.md) |
| screen-query-one-chain | landed (PanGloss #1023: 11 single-affix queries over 40 words repeat a 28-pre-image chain 11 times; 8 of 8 rule queries refused on a 41-copy stratum) | a query runs one whole screen per carrier layer, and more than 16 carriers refuses it | PanGloss #739, #699 | [file](screen-query-one-chain.md) |
| screen-query-shared-chain | landed (PanGloss #1078: the plain chain of a word is built once for all queries of a run; rows byte-identical to #1073 on tam, swh, sme, Aweti; timings in the file; Linux, provisional) | every query re-runs the plain pre-image chain of every word, so Q queries cost Q plain screens | PanGloss #1078, #739 | [file](screen-query-shared-chain.md) |
| screen-set-labelled-arcs | landed: slice 1 (#1093, per-word automaton, merged 2026-12-10) and slice 2 (#1164, reducer, table and product read set arcs, merged 2026-12-11). Diagnostic (WSL) steps on the 8 buildable screen grammars: amharic 0.65x, aweti 0.45x, indonesian 0.65x, tam 1.19x, swh 1.18x, sme 1.42x, etu 1.09x, sena 1.28x; Windows instruction counts pending | one automaton arc per token and one table arc per class member, so work per state grows with the alphabet | PanGloss #957 (related) | [file](screen-set-labelled-arcs.md) |
| screen-distinct-layer-build | landed (PanGloss #1045: each distinct layer reduced and read once; Aweti reduction 0.90 s to 0.02 s, rows and tableBytes identical; Linux, provisional) | per-session build work repeated per layer copy and per query carrier | PanGloss #965 (related) | [file](screen-distinct-layer-build.md) |
| screen-flat-scratch | landed (#1053 flat scratch arena, merged 2026-12-09; #1471 generation-stamped dense index, merged 2026-12-18; the reduction was 58% to 77% of per-word time before them; not built: epsilon removal fused into the product, the third change of #1042, dropped because #1053 found it needs a different trim order) | a constant factor paid per pre-image: fresh allocations, about ten passes, epsilon arcs written and then removed | PanGloss #1042 | [file](screen-flat-scratch.md) |
| screen-inert-layer-skip | parked, measured on the uncomposed chain (47% to 74% of 3 to 36 pre-images returned their input); composition and the fused last layer leave 1 or 2 pre-images per word on the three lane grammars, so there is almost nothing left to skip there; re-measure only on Aweti or Amharic | every layer runs for every word although most leave it unchanged | none yet | [file](screen-inert-layer-skip.md) |
| screen-coreach-table | landed (#1298, merged 2026-12-15; used only with `--template-stage on`; tam stage-on screen -41% Ir per word, 29.35 M to 15.10 M steps, rows identical; Linux, provisional). The query chain's fused search does not use it yet | the stage's fused search explores 99.4% dead triples | PanGloss #1170 | [file](screen-coreach-table.md) |
| screen-ball | landed (PanGloss #1094: one two-pass screen of the whole edit ball, survivors identical to candidate-at-a-time on three lane grammars; Linux, provisional) | candidate-at-a-time screening of 100,000 to 420,000 spellings per word in `suggest` at two edits | PanGloss #919, #1094 | [file](screen-ball.md) |
| screen-one-pass-quotient | rejected: 0 of 42,651 pre-image automata are acyclic on six grammars (counters in a measurement build, 2026-12-08; see the entry) | refinement rounds per reduction | none | [file](screen-one-pass-quotient.md) |
| rejected-2026-12-08-screen | rejected: see the list; each of the six bullets carries its own number and source (for example 0 of 1,497 blocks) | six screen dead ends with the reason each died | see list | [list](#rejected-2026-12-08-screen-do-not-re-propose) |
| deletion-reinsertion | rejected: 3 counterexamples vs hc.dll ba6dfa10 (fable-pass r2 deletion-2; sillsdev/machine#655); prune cuts work 68% to 75% on one Tamil grammar but loses analyses C# finds (64 of 300 fuzz grammars as written; 7 of 300 for the per-rule narrowing) | optional re-insertion of deleted segments re-runs the template battery: +52% heavy, +16% random words (one Tamil grammar) | sillsdev/machine#655 (merged 2026-12-07 in its narrowed form; evidence posted as a comment) | [file](deletion-reinsertion.md) |
| metathesis-skipped-optional-pairings | landed as #614 (owner decision 2026-12-02): exact to generation truth apart from the shared `pp+` gap, at +114% work on the synthetic 339-entry stress grammar and +0.18% on 58 real metathesis fixtures; the cheaper pairing-worlds design (+22.4%) is not exact to truth (misses 6 of 179) and was not landed (`rust/tools/generation_truth.py`) | one widened shape for two pairings: cross-pairing mixtures plus hc.dll's own feature-union over-approximation, refuted per word by affix stripping, lookup and synthesis | PanGloss #392, #393, PR #614; machine#649 | [file](metathesis-skipped-optional-pairings.md) |
| machine-655-redundant-deletion-matches | landed (PanGloss #875 for #874, merged 2026-12-05; sillsdev/machine#655 merged 2026-12-07; Machine head a7ee83fd limits the prune to one-subrule one-node rules and never with variable bindings; on by default with an off switch; Mbugwe 5.121G to 3.339G work steps, -34.8%, 27 memory-capped words now answer, other five grammars byte-identical, Linux provisional) | the same deletion re-insertion blowup (up to 2^N optional copies per gap), filtered by a two-sided redundant-match test | sillsdev/machine#655; PanGloss #874 | [entry](#machine-655-redundant-deletion-matches) |
| machine-670-deletion-star | landed (PanGloss #882, merged 2026-12-07; sillsdev/machine#670 is still an open PR; flag on by default with the #655 off switch; one-segment deletions unapplied as a star, morphological rules match it once; Mbugwe +3.4% work against main, Northern Sami -4.0%, other six lanes within +1.0%, 0 readings lost) | the readings lost to the one-copy-per-pass unapplication, and the star's own search cost when morphological rules repeat it | sillsdev/machine#670; PanGloss #882 | [entry](#machine-670-deletion-star) |
| deletion-star-bounds (bleeding bound and run gating, pre-image pinning; the partial-aware final-template refusal landed as #1155) | landed with PanGloss#1036 (PR #1108): against main Mbugwe 1.22x work, Indonesian 1.28x, Cebuano 1.04x, Northern Sami 1.03x, other six grammars within 2%; 0 readings gained or lost on 12,168 words | the single-star design's invisible un-applications stacked through template-rule-template chains that synthesis refuses | PanGloss #1036; sillsdev/machine#670 | [entry](deletion-star-bounds.md) |
| root-answers-table | landed (#262; PR #1981, merged 2026-12-30, moved it into the shared 1 MiB optional-memo pool and listed it in `memoization-exceptions.md`, which settles #559) | repeated root-trie search per canonical sharing a shape in the last analysed stratum of an explosive word | PanGloss #559, #262 | [entry](#root-answers-table) |
| null-derivation-hypotheses | measured; exposure zero; folded into machine#653 | a null noun-to-verb affix duplicates every verb shape as a noun hypothesis: 1.87x | machine#653, #635 | [entry](#null-derivation-hypotheses) |
| env-split-allomorph-fanout | rejected: 0.6% to 2.2% collapse ceiling on three grammars (controlled edit; census mean group size 1.00 to 1.02) | one analysis match per environment-split allomorph: median +0.4% per affix | none | [entry](#env-split-allomorph-fanout) |
| deep-template-optional-slot | rejected: 1.6x to 3.3x per word is real ambiguity (cal-deep-template-16, pangloss batch) | a 17th optional template slot: 1.6x to 3.3x, genuine extra readings | PanGloss #66, machine#598 | [entry](#deep-template-optional-slot) |
| online-copy-length-guard | idea | reduplication `X => X X`: n-1 split points explored, length test after acceptance | PanGloss #235, machine#634 | [entry](#online-copy-length-guard) |
| co-accessibility-table-for-cyclic-patterns | idea (sharpened by affix-acceptance-prefilter) | no feasibility prune for cyclic (zero-or-more) patterns | machine#596 (related) | [entry](#co-accessibility-table-for-cyclic-patterns) |
| synthesis-rewrite-carry | parked, measured: -4.28% instructions on Mbugwe, -0.04% Tamil base, -0.06% Sena; not worth new retained per-word state | the stratum rule loop re-copies the word's working shape and segment list for every phonological rule, including rules that rewrite nothing | PanGloss #535; PR #566 (closed, branch kept) | [entry](#synthesis-rewrite-carry) |
| template-slot-dominance-rows | idea, owner approval needed | k optional slots give 2^k slot subsets | PanGloss #495, machine#653 | [entry](#template-slot-dominance-rows) |
| unread-register-projection | idea (speculative) | visited key includes capture registers nothing reads | none yet | [entry](#unread-register-projection) |
| one-build-identity | rejected: 0.2% to 0.3% of instructions self, 1.3% to 2.5% inclusive (callgrind, three grammars) | three `WordKey` builds per cascade edge (constant factor) | none | [entry](#one-build-identity) |
| phonological-analysis-rows | idea, owner approval needed | reversed phonological rules re-run per same-shape canonical | none yet | [entry](#phonological-analysis-rows) |
| state-tabled-continuations | parked (form (ii), the stratum table; form (i) landed as twin replay in the template battery, #1352, and in the free-rule cascade, #1541, merged 2026-12-21: sme work 687.0M to 520.0M, -24.3%, analyses identical) | same analysis state reached by k orders expanded k times: 0.59 of stratum work under repeat arrivals on one heavy Bantu grammar (twins: conditioned allomorphs that strip to the same residue), 0.60 on Aweti (rule order) | machine#653/#654 (shape half), PanGloss #574, #890, PR #1352; sillsdev/machine#726; sillsdev/fieldworks-parser-conformance#224 | [file](state-tabled-continuations.md) |
| template-allomorph-twin-replay | landed (PanGloss #890, PR #1352; owner-approved 2026-12-15, steps down 3.7x on the three tam words) | sibling conditioned allomorphs in one template battery stripping to the same residue and re-expanding the same subtree (`twins.rs`) | PanGloss #890, PR #1352; sillsdev/machine#726; sillsdev/fieldworks-parser-conformance#224 | [file](state-tabled-continuations.md#landed-form-i-allomorph-twin-replay-890-owner-approved-2026-12-15) |
| synthesis-input-dedup | idea (measure first) | 370 expanded alternatives synthesise to 6 identities | none yet | [entry](#synthesis-input-dedup) |
| compounding-rows-with-filter-key | idea, owner approval needed | shape graph skips compounding | none yet | [entry](#compounding-rows-with-filter-key) |
| static-commutation-sleep-sets | rejected: 1.0x to 1.1x estimated (19 of 22 free rules on one edge; rule census) | order multiplicity of commuting unapplications | none | [entry](#static-commutation-sleep-sets) |
| synthesis-rewrite-preparation-hoist | parked (PR #566 closed unmerged) | candidate-independent preparation inside the synthesis site scan: about 15% of instructions on mid-weight words of one heavy Bantu grammar | PanGloss #535, PR #566 | [entry](#synthesis-rewrite-preparation-hoist) |
| allocator-share | in-progress (2026-12-03 owner decision: mimalloc is the pangloss binary global allocator, landed; PROVISIONAL Linux callgrind -13% to -15% parse instructions, Windows PENDING); (2026-12-03 owner approved #548: S3 is PR #791, merged (callgrind: swh -4.4%, tam -2.6%, sme -5.4% of parse instructions, analyses and work steps byte-identical on 10 sweep lists), S2a is PR #797, merged (swh -1.2%, tam -5.1%, sme -2.4%); retune-parser-work after both: KEEP 200 / 1.25 / 0 / 150 (docs/design/parse-cost.md); Windows instruction-compare pending; S1 and S4 under 1% on swh and tam, decided later) | malloc, free and realloc are 19.8%, 20.5% and 10.1% of parse instructions on swh, tam and sme (callgrind on v0.39.3 plus main, load excluded); earlier: 29.3%, 22.0% and 10.6% on three other grammars; preloaded alternative allocator deferred | PanGloss #548 | [entry](#allocator-share) |
| synthesis-of-dying-variants | measured; split into the four design rows below | 99.9% of synthesis work on the heaviest word is on variants that die; 81.6% of one word's variants die on the first re-applied rule | PanGloss #550 | [entry](#synthesis-of-dying-variants) |
| compound-head-gate | landed (with #1874 and #1835; hardened in PR #2100, merged 2026-12-31; #1812 stays open for the remaining gaps) | a compound split taken although no root that may be head can start what it leaves | #1812, #1835 | [entry](#compound-head-gate) |
| compound-first-member-search | landed (#631, merged 2026-12-01) | compound rules search the whole root trie once per split: 8.3x on a compounding grammar, 99.4% of it with no eligible first member | PanGloss #437; machine#657 | [entry](#compound-first-member-search) |
| restored-segment-compound-splits | landed (#673 and #691, both merged 2026-12-02; #673 alone: a North Sámi rules variant from 49.04M to 10.50M on its 12 longest words, analyses identical; D1c (prefix walk behind the root cache) in #691: a further -6.4% there and -13.3% on a 491-word sample, every grammar PARSE-EXACT, no word up; D2 not built: superseded by compound-tail-cutoff) | optional segments restored by deletion and lengthening un-application give up to r+1 first-member ends per optional run; each end repeats the prefix root search and the head walk: 23.85M on a 27-letter compound before #673 | PanGloss #626, #673, #437 | [file](restored-segment-compound-splits.md) |
| required-root-gate | landed (#1907, #1913, merged 2026-12-29; 21.0% fewer work steps and 25.7% fewer instructions on 400 words of one grammar with irregular form types) | every word unapplies the null affix of every variant type's obligatory slot, and only synthesis finds that no root has the type | #1820, #1907, #1913 | [entry](#required-root-gate) |
| compound-tail-cutoff | landed (#808, merged 2026-12-03; sme 500: work steps 87.44M to 74.14M -15.2%, CPU -16%; sme 25 costliest 18.44M to 12.30M -33%; no word with more work; analyses identical; swh -5%, tam -0.1%; census: head tail 57.5% of compound work on 25 sme words, 43.0% on 500) | a FieldWorks compound head `[h0 ANY+]` is a self-looping accepting state; every first-member split walks it to the end of the shape and the walk after the boundary is the same redundant work (the results differ by split; sillsdev/machine#667) | PanGloss #789 | [file](restored-segment-compound-splits.md#c1-tail-cut-off-compound-tail-cutoff) |
| group-close-eager | landed (#831, merged 2026-12-04; sme 500 and swh 500 `batch --threads=1`: work steps identical, 74,143,899 and 5,590,693, statuses identical; sme load 5 words: peak RSS +0.6%, wall within noise; tam: peak RSS -0.2% to 0%) | the capture-group close table was a lazy `OnceLock`, so the first word to reach `group_end_mask` was charged its allocations and a word's work count depended on word order; the table is now built in `optimize()` with the tail-loop table, so cost is order independent (`cost_order_independent.rs`) | PanGloss #824 | [entry](#group-close-eager) |
| compound-nonhead-productivity-walk | landed (#892, merged 2026-12-07; tam grammar with an N+V compound rule, one long word: work steps 11.04M to 9.84M -10.9%; a 16-word synthetic grammar: first members without the exception feature, 678 to 310 steps on the costliest; analyses identical) | the first-member eligibility walk of a compound rule read only the non-head syntactic requirement, so a root failing the rule's non-head exception feature still let every split through to the head traversal and was refused afterwards | PanGloss #890 | [entry](#compound-nonhead-productivity-walk) |
| affix-acceptance-prefilter | landed in PR #585 (2026-11-27; Windows instruction counters, 5 repeats, 100 words: Tamil p145 cap24 -84.94%, Swahili -4.03%, Sena -0.30%, Mbugwe -0.24%; Linux work steps Tamil 3.9x to 7.5x down, Swahili +1.56%, Sena +0.6%). Earlier: gate passed (measurement branch, draft PR #578, not for merge): work down 4.6x (119 Tamil words) and 7.5x (24 heaviest), CPU 3.6x to 6x, analyses identical, 0 disagreements over 105,814 checked calls; census: empty traversals are 85.7% to 90.4% of work on two Tamil runs, 0.4% Sena, 1.3% Aweti; shadow pass finds 0 disagreements on 5 runs | register-free live-state pass before each affix traversal; empty traversals cost 2,213 to 6,941 steps each on Tamil against 8 to 13 elsewhere; auditor's wall-time estimate 3.5x to 5x (systematic sample) and 5x to 7x (cap-word list) on one Tamil grammar, at most 1.01x on Sena and Aweti (estimate) | none yet; relates machine#596, #564 | [entry](#affix-acceptance-prefilter) |
| reject-path-may-accept-first | landed (#1290, merged 2026-12-15; Linux callgrind, provisional: tam prose rejects -15.37%, Tamil sweep words -1.39%, Swahili -0.9%; exact: same answers, order and work charge) | the affix acceptance pass runs before the star copy and the optional-run plan, so the 96.7% of allomorph calls it rejects skip both | PanGloss PR #1290; sillsdev/machine#662 (recogniser pass; `machine#670` is open for deletion stars) | [entry](#reject-path-may-accept-first) |
| check-star-borrow | landed (#1302, merged 2026-12-19; Linux callgrind, provisional, vern tam check replay of 2,842 words: #1108 parent 45.53G, base 55.20G, #1290 alone 48.67G, #1290 plus this 46.70G (-15.4% against base, -4.1% against #1290); tam sweep first 500 -0.19%, Mbugwe first 150 -0.20%, Indonesian -1.37% against base; exact: same answers, order and work charge) | an accepted analysis allomorph call still copied every segment (a `Segment::clone` allocates its lane vector) to clear stars, and ran `star_repeats` twice per star | none: Machine has no `star_segs` or deletion star (machine#670 is open) | [entry](#check-star-borrow) |
| reject-path-edge-run | landed (#1305, merged 2026-12-19; Linux callgrind, provisional: tam prose rejects 555 words 9.704G to 9.067G (-6.57%), vern tam check replay 2,842 words 43.08G to 40.85G (-5.18%); same answers and order; work steps fall on rejected words, never rise) | the landed edge prefilter ignored an optional word edge, and 67% of rejected analysis allomorph calls end on an optional segment, so each ran the whole acceptance pass | PanGloss PR #1305; sillsdev/machine#698 (`AnalysisAffixProcessRule.cs:61-65` `EdgePasses` returns true on any optional node; same gap, read not replayed) | [entry](#reject-path-edge-run) |
| reject-path-constraint-table | rejected: a per-rule-invocation constraint table raised instructions +0.73% (110 tam prose rejects, vern tam grammar), +0.85% (tam sweep first 500); Linux callgrind, provisional; PanGloss branch reject-path-constraint-table | the table hit only 50% (1.26 M of 2.52 M lookups over 6,137 rule invocations), not the 33x the research census counted per state, and a lookup costs about what `flat_unifiable` does | none: Machine has no `may_accept` | [entry](#reject-path-constraint-table) |
| target-occurrence-rule-dispatch | rejected: 0 of 21,727 no-site calls lack a target on one production grammar (fable-pass r2 prefilter-census); Aweti win 0.65% of work | synthesis scans every phonological rule on every candidate, 90.9% of calls find no site: bound 1.31x to 1.62x work on Mbugwe | PanGloss #535 | [entry](#target-occurrence-rule-dispatch) |
| rewrite-site-filter | landed (PR #1694, merged 2026-12-24; skip a rewrite rule on a shape with no place where left context, target and right context fit; Linux callgrind figures in the PR) | a phonological rule copies the shape and runs its matchers on forms it cannot change | PanGloss #535; sillsdev/machine#737 | [entry](#rewrite-site-filter) |
| match-before-copy | idea | mutable shape built before any site is known (about 13 allocations per call) | PanGloss #535 | [entry](#match-before-copy) |
| per-node-class-masks | idea (constant factor; the per-rule-invocation form is rejected, see reject-path-constraint-table) | the same (constraint, node) pair is tested by every allomorph and instance | none yet | [entry](#per-node-class-masks) |
| trail-prefix-synthesis-sharing | idea | variants with a shared trail prefix are synthesised one by one | none yet | [entry](#trail-prefix-synthesis-sharing) |
| segment-bundle-interning | idea | per-node lane vectors cloned per rewrite call | none yet | [entry](#segment-bundle-interning) |
| analysis-shape-conformance-in-synthesis | idea (speculative; not exact as stated) | candidates synthesised through every stratum before the surface comparison | none yet | [entry](#analysis-shape-conformance-in-synthesis) |
| recorded-allomorph-replay | parked, measured (2026-12-31: at most 5.8% of parse instructions on mbugwe, under 1% on four others) | 81.6% of synthesis variants on one heavy word die on the recorded allomorph's MPR gate (2026-11-27) | PanGloss #550 | [entry](#recorded-allomorph-replay) |
| synthesis-template-walk-index | parked, measured (2026-12-31: at most 6.0% of parse instructions) | synthesis template walk overhead | PanGloss #573 | [entry](#synthesis-template-walk-index) |
| pending-rule-once-per-word | in-progress (2026-12-31: built, -13.9% parse instructions on swh; not merged) | pending rule re-applied once per template, 4.7x to 5.6x inside a variant | PanGloss #573 | [entry](#pending-rule-once-per-word) |
| synthesis-prefix-table | parked, idea, owner decision needed | variants share rule prefixes 3x to 4.8x | PanGloss #573 | [entry](#synthesis-prefix-table) |
| wildcard-parser-per-revision | landed (PanGloss #1269, merged 2026-12-14: built once per lexicon revision; 20 one-word requests 5.6 s to 1.3 s; Linux wall time, provisional) | the wildcard parser was rebuilt on every `stems` request | PanGloss #1256 | [entry](#wildcard-parser-per-revision) |
| stems-recorded-allomorph-gate | landed (#1286, merged 2026-12-15, and #1293, merged 2026-12-19; sweeps identical; prototype measured: guess parse -29%, synthesis -37%, tam, 30 unknown words; callgrind on Linux, provisional; Windows count owed) | earlier allomorphs run their patterns for a class whose recorded allomorph is gated out | PanGloss #1271, PR #1286; sillsdev/machine#697 | [entry](#stems-recorded-allomorph-gate) |
| one-pass-wildcard-synthesis | in-progress (plan r4 approved 2026-12-14; shared allomorph walk #1293 merged 2026-12-19; lane type #1291 open; merges only after the 25% tam gate and identity; probe: class syntheses share 14.9x on tam and 23.3x on swh; gain is an estimate) | 181 class syntheses per unknown word, 16% of them productive | PanGloss #1271 | [entry](#one-pass-wildcard-synthesis) |
| suggest-phonetic-tier-cost | measured (Windows counts: tam edit 2 +34.43% per request and +46.88% build and load; edit 1 +0.09% to +0.79% on three grammars; cause open) | the phonetic tiers add verified candidates at edit distance 2 | PanGloss #1188, PR #1229 | [entry](#suggest-phonetic-tier-cost) |
| lexicon-tandem-analysis | rejected: 23.5% dead steps against a 30% gate (machine record) | lexicon-guided un-application | machine#585, #601 | [entry](#lexicon-tandem-analysis) |
| rule-inversion-by-transducer | rejected: 2.1% of analysis work is phonological rules (callgrind, deletion-rule grammar) | spurious ambiguity of inverted rules | none | [entry](#rule-inversion-by-transducer) |
| subsumption-packing-of-analysis-shapes | rejected: 0 subsumable pairs among 16,176 and 12,595 expansions (machine record) | packing equal-or-more-general analysis states | none | [entry](#subsumption-packing-of-analysis-shapes) |
| quick-check-path-vectors | rejected: no isolated measurement (idea already present; see affix-acceptance-prefilter) | unification failure filters | none | [entry](#quick-check-path-vectors) |
| call-subsumption-tabling | rejected: 1.12x collapse against a 1.3 gate (machine record) | tabling a coarser key | none | [entry](#call-subsumption-tabling) |
| generalised-nogood-learning | rejected: 0 subsumable nogoods; 112 of 20,000 fuzz cases differ for the unsound form (machine#594) | learned conflicts | machine#594 | [entry](#generalised-nogood-learning) |
| dynamic-partial-order-reduction | rejected: at most 1.14x of stratum work (state-repeat census) | order multiplicity | none | [entry](#dynamic-partial-order-reduction) |
| symmetry-breaking | rejected: no isolated measurement (symmetric copies are the output) | equal readings reached in different orders | none | [entry](#symmetry-breaking) |
| persistent-vectors-for-shapes | rejected: no isolated measurement (shapes are tens of nodes; no source read) | shape copying | none | [entry](#persistent-vectors-for-shapes) |
| synthesis-trail-replay-of-syntactic-state | rejected: 0 of 17,489 censused variants die on a syntactic or template-order check | synthesis variants | none | [entry](#synthesis-trail-replay-of-syntactic-state) |
| synthesis-whole-variant-dedup | rejected: 12,127 of 12,127 variants distinct on one heavy word (death census) | synthesis variants | machine#584 | [entry](#synthesis-whole-variant-dedup) |
| synthesis-length-bound | rejected: no isolated measurement (unsound in machine#601, Gate A) | synthesis variants | machine#601 | [entry](#synthesis-length-bound) |
| allomorph-validity-before-phonology | rejected: only 5% to 6% of variants reach phonology (death census) | synthesis variants | none | [entry](#allomorph-validity-before-phonology) |
| dead-syn-speedups | measured (branch `feat-1878-dead-syn-speedups`; release `--threads 1`, 2,808 words across six grammars: 0 analysis diffs; work steps -24.9% / -26.9% on 4 heavy compound-stress words at MaxRoots=2/3, -8.6% / -13.2% on 500 words at MaxRoots=2/3, -3.1% / -3.6% on a second compounding grammar at MaxRoots=2/3, -2.9% to -10.3% on four other grammars at 200 words each) | dead synthesis variants: unguided template scans in guided synthesis, coarse compounding bail-out in lookup replay, late phonology-free validity checks, and candidates provably longer than the surface word | PanGloss #1878, #2110 | [entry](#dead-syn-speedups) |
| synthesis-factored-alternative-product | rejected: no isolated measurement (needs the keyed table of synthesis-prefix-table) | synthesis variants | none | [entry](#synthesis-factored-alternative-product) |
| stems-class-groups | rejected: 267 groups for 295 classes (PanGloss #1271) | one synthesis per inflection class per unknown word | PanGloss #1271 | [entry](#stems-class-groups) |
| stems-relaxed-dead-word-probe | rejected: unsound, answers differ on 49 of 435 words (PanGloss #1271) | one synthesis per inflection class per unknown word | PanGloss #1271 | [entry](#stems-relaxed-dead-word-probe) |
| recorded-allomorph-first | rejected: synthesis 1.56 G to 1.50 G instructions while pattern matching rose from 250 M to 260 M (PanGloss #1271) | pattern matches of allomorphs before the recorded one | PanGloss #1271 | [entry](#recorded-allomorph-first) |
| stems-lazy-class-synthesis | rejected: no isolated measurement (the default request asks for every class, so trying classes later saves no work) | one synthesis per inflection class per unknown word | PanGloss #1271 | [entry](#stems-lazy-class-synthesis) |
| rejected-2026-11-27-research | rejected: no isolated measurement for most; each bullet carries its own number or says so | seventeen dead ends with the reason each died | see list | [list](#rejected-2026-11-27-research-do-not-re-propose) |
| merge-equivalent-allomorphs | landed (Phase 1 in PR #2084, `cd384260b`, 2026-12-31; `ceb` A/B measured -2.42% Ir, -2.41% work steps, -3.32% cost, 0 worse, 0 multiset diffs; Phase 2 rejected at 0/443 = 0.00% across 13 grammars, #1951) | homophonous roots across distinct `LexEntry` objects (and identical standalone affixes across rules) run full lookup, alternative expansion, synthesis and phonology once per copy | PanGloss #1951, #2084; sillsdev/machine `origin/mergeEquivalentAllomorphs` (`35cffd4a`) | [entry](#merge-equivalent-allomorphs) |
| analysis-exclude-anywhere-cooccurrence | landed (PR #1960, merged 2026-12-29; early analysis and lookup pruning with `ShapeGraph`, twins, trace, and family-blocking soundness guards) | `Exclude + Anywhere` co-occurrence rules checked only at the end of synthesis, so prohibited combinations finish analysis, expand alternatives and run synthesis | PanGloss #1952, #1960; sillsdev/machine#648 (`6c86f7a3`) | [entry](#analysis-exclude-anywhere-cooccurrence) |
| slot-trie-in-rule-cache | landed (PR #1958, merged 2026-12-29; `RuleCache` builds each stratum's `SlotTrie` once) | `StratumAnalyzer` rebuilds `SlotTrie` via a per-analyzer `OnceCell` on every stratum analysis call instead of once per stratum in `RuleCache::build` | PanGloss #1953, #1958 | [entry](#slot-trie-in-rule-cache) |
| required-slots-past-impure | landed (PR #1958, merged 2026-12-29; supply-set coverage and per-template budgets scan past bounded impure slots) | required-slot look-ahead breaks unconditionally at the first impure slot, missing unfillable required slots behind impure slots that cannot supply their material | PanGloss #1953, #1958; sillsdev/machine `origin/perf/hc-supply-set-lookahead` (`1afd0155`) | [entry](#required-slots-past-impure) |
| owes-impossible-partial | landed (PR #2029, merged 2026-12-30; analysis tracks owed partial rules and prunes impossible partial-match lookahead states) | stratum inputs that already owe a partial rule still search even when neither the current nor any deeper stratum can supply one | PanGloss #1953, #2029; sillsdev/machine `origin/partials-prune` (`767c9d70`) | [entry](#owes-impossible-partial) |
| final-stratum-unmerged-ab | rejected: measured 2026-12-31, parse instructions +0.5% to +3.2% on two grammars and -1.1% on one, peak RSS unchanged, reading order changes | final stratum (`s == 0`) merges equivalent analyses and retains `Word::alternatives` although it feeds no deeper stratum and `RootSearchCache` already caches root lookups | PanGloss #1953; sillsdev/machine#678 (`25582ca3`) | [entry](#final-stratum-unmerged-ab) |
| rule-reachability-prune | landed (PR #2045, merged 2026-12-31; work steps -67% on the #1842 benchmark fixture) | affix and compounding rules tried although no reachable root or rule can supply what they need | PanGloss #1842, #2045 | [entry](#rule-reachability-prune) |
| far-side-env-merge | landed (PR #2063, merged 2026-12-31; fewer synthesis passes, not measured on the corpora) | one synthesis pass per far-side environment of one affix allomorph | PanGloss #1536, #2063 | [entry](#far-side-env-merge) |
| bare-compound-prefix-bitmask | landed (PR #2086, merged 2026-12-31; one shared trie walk per shape, not measured on the corpora) | each bare compounding rule walks the non-head trie again | PanGloss #1878, #2086 | [entry](#bare-compound-prefix-bitmask) |
| screen-coreach-and-warm-cache | landed (PR #2092, merged 2026-12-31; not measured here) | plain-screen backward reach, and `.pgcl` decode on a warm screen cache hit | PanGloss #1847, #1557, #2092 | [entry](#screen-coreach-and-warm-cache) |
| screen-noredup-split | rejected: copy-witness on the pre-image rejects 0 of 654 `no` words on ceb (every pre-image is infinite, so a square always exists; harness for PanGloss #2111) | the plain screen says `yes` to words only a free reduplication copy lets through | PanGloss #2111, #2118 | [entry](#screen-noredup-split) |

Do not re-propose without new evidence: machine#601 and PanGloss #103 list the dead ends.

## Owner policy on memos (2026-11-27)

A memo, cache or retained table is allowed only when all of these hold: it is capped; it is scoped to one stratum or one word; it is freed when that scope ends; and the owner approved it before it was built. Since 2026-12-21 the owner's standing approval covers a memo whose hard cap is 1 MiB of real bytes or less; each one is still listed in [memoization-exceptions](../../development/memoization-exceptions.md), which holds seven today. A larger one still needs the owner first. Measurement-only instrumentation (counters, censuses, behind an environment variable) needs no approval. The approval removes the wait, not the burden of proof: a rejected or parked memo below still needs a measured gain.

A compiled artifact is not a memo. This is a lead decision, not a new owner approval: it applies the PanGloss lead's reading of the owner's memoization rules of 2026-11-25, "build once per revision is structural, not a memo". No repo document records that rule beyond the policy above. Data derived once from the grammar, or once per lexicon revision, and kept for as long as its source is unchanged needs no approval: the rule cache and the wildcard roots and parser of `stems` are examples (PanGloss #1269). The test is the key: a table keyed by a word, a shape or a request is a memo, and one keyed by the grammar or the lexicon revision is not.

Prefer, in this order:
1. Precompute from the grammar at load (a static relation, an index, a grouping).
2. Prune earlier (refuse a branch that provably cannot finish, before it is expanded).
3. Share common sub-expressions inside one operation (one loop iteration or one rule application, discarded afterwards).
4. Only then a stratum-scoped, capped table.

## 2026-11-27 smoking guns

Five constructs, each correctly authored, measured on release 0.35.0 (it has the shape graph) with controlled copies of real grammars (`pangloss import X.fwdata sn.json`, edit one entry, rule or environment, `pangloss batch ... --threads=1 --work-columns`). "Work" is work steps. The word lists are the 24 heaviest-tail Tamil words ("cap24", base 55.3M) and 600 random Tamil words (base 268.3M). The same algorithm runs in C# HermitCrab, so items 1 to 3 are Machine issues first. The lane's raw notes are not in the repository.

| # | Construct | Measured multiplier | Entry |
|---|---|---|---|
| 1 | unordered stratum of 22 morphological rules (the FieldWorks default order), one heavy Bantu grammar | 2.25x total, 3x to 11x on the heaviest words; `linear` is not equivalent (5 of 872 words differ) | [file](unordered-stratum-order-explosion.md) |
| 2 | a deletion rule triggered by a common affix (Tamil) | +52% on heavy words, +16% on random words; 4.2x on the words that contain the trigger | [file](deletion-reinsertion.md) |
| 3 | a null noun-to-verb derivation | 1.87x on verbal words | [entry](#null-derivation-hypotheses) |
| 4 | allomorph environment fan-out | linear, median +0.4% per affix, max +4.0% | [entry](#env-split-allomorph-fanout) |
| 5 | a 17th optional slot in a deep template | 1.6x to 3.3x, real ambiguity, no fix | [entry](#deep-template-optional-slot) |

Not found or not tested: free fluctuation, variants and compounding have no clean authoring path in the snapshot JSON; the `cal-*` ladders vary word length, not constructs, so they show no per-construct multiplier. One heavy Bantu word still ends in a memory cap after 0.93G steps; its top objects are a one-segment suffix rule (1.26M attempts, 1.09M `not_applied`, 1,297 optional segment sequences: machine#635), a family of six slot rules with identical attempt counts (machine#653 and shared trailing slots, PanGloss #66) and 5.86M morphological-rule attempts per 3.4k phonological candidates; growth is about 14 MB per million steps (machine#639, #640, #593).

## 2026-11-27 prioritisation pass

Five items were tried on 2026-11-27, plus six found along the way (f to k). Each line gives the measured result; commands and tables are in the linked entry. Counts are work steps or instructions, never wall time.

- **(0) affix acceptance prefilter (first).** Entry: [affix-acceptance-prefilter](#affix-acceptance-prefilter). Status: measured (census and audit). Empty affix traversals are 85.7% to 90.4% of work steps on one Tamil grammar and 0.4% to 1.3% on Sena and Aweti; the shadow pass disagreed with the real traversal 0 times on 5 runs; the wall-time gain is estimated at 3.5x to 7x on the Tamil grammar and at most 1.01x elsewhere. Next: one gated measurement build behind an env switch.
- **(a) unordered-stratum order explosion: state-repeat census.** Entry: [unordered-stratum-order-explosion](unordered-stratum-order-explosion.md), with [state-tabled-continuations](state-tabled-continuations.md). Status: measured. The census counts the share of stratum work that sits under a repeat arrival of an already-seen equal state key: 0.59 on the heavy Bantu grammar (ceiling 2.45x of that work; the allomorph-on-trail class is 79% of it, rule order 14%), 0.60 on Aweti (rule order is 78% of it), 0.07 on a second Bantu grammar (1.08x), about 0.001 on a Dravidian grammar. The census is analysis-only and a lower bound at the hook level. Census 2 explains the dominant class as allomorph twins (see the file); whole-parse ceilings are in the file. The oracle study shows the 5 differing words need a rule-before-template interleaving or order duplicates, and the analysis-only ceiling is 1.29x to 1.71x because synthesis is 53% to 74% of work: the next step aims at synthesis of expanded variants.
- **(b) env-split allomorph twins: the same state-repeat census plus a grammar census** of allomorphs sharing one analysis pattern. Entry: [env-split-allomorph-fanout](#env-split-allomorph-fanout). Status: rejected: 0.6% to 2.2% collapse ceiling on three grammars (controlled edit). Packable groups are rare in real grammars (mean 1.00 to 1.02 per pattern, max 3); collapse ceilings by controlled edit are 0.6% to 2.2% on three grammars and 6.8% on one with authored duplicate subrules.
- **(c) deletion re-insertion: attribution and prune design.** Entry: [deletion-reinsertion](deletion-reinsertion.md). Status: rejected as a result-preserving port (3 counterexamples against the pinned C#; see the entry and [machine-655-redundant-deletion-matches](#machine-655-redundant-deletion-matches)).
- **(d) null derivation: exposure census, fold into machine#653.** Entry: [null-derivation-hypotheses](#null-derivation-hypotheses). Status: measured. 1.87x reproduced on a controlled edit; 92% of the added work is the noun inflectional rules re-tried under the hypothesis; no static prune is sound; exposure today is zero (no real grammar of 27 checked has a null derivational affix); folded into machine#653.
- **(e) cascade key builds (three `WordKey` builds per cascade edge): profile.** Entry: [one-build-identity](#one-build-identity). Status: rejected: key construction is 0.2% to 0.3% of instructions self and key hashing 1.3% to 2.5% inclusive on three grammars, so the hoist is worth under about 1%.
- **(f) synthesis rewrite preparation hoist.** Entry: [synthesis-rewrite-preparation-hoist](#synthesis-rewrite-preparation-hoist). Status: in-progress (PanGloss #535).
- **(g) allocator share.** Entry: [allocator-share](#allocator-share). Status: in-progress (PanGloss #548; S3 PR #791 and S2a PR #797); six slices ranked in the entry.
- **(h) synthesis of dying variants.** Entry: [synthesis-of-dying-variants](#synthesis-of-dying-variants), split into [recorded-allomorph-replay](#recorded-allomorph-replay) (in-progress, PanGloss #550), [synthesis-template-walk-index](#synthesis-template-walk-index) and [pending-rule-once-per-word](#pending-rule-once-per-word) (measured) and [synthesis-prefix-table](#synthesis-prefix-table) (idea, owner decision). Status: measured. 81.6% of one word's synthesis variants die on the first re-applied rule.
- **(i) compound first-member search.** Entry: [compound-first-member-search](#compound-first-member-search). Status: in-progress (PanGloss #437, sillsdev/machine#657): root cause found, fix designed.
- **(j) literature pass.** Entries: [affix-acceptance-prefilter](#affix-acceptance-prefilter), [target-occurrence-rule-dispatch](#target-occurrence-rule-dispatch) and five more kept techniques, nine rejected ones (rows above). Status: measured bounds only. Of rule applications 91% to 97% return nothing (six Tamil words: 3,383 of 3,476 affix un-applications fail and never-matching rules carry 59.2% of work steps; four Mbugwe words: 9,580 of 10,540 phonological synthesis attempts apply nowhere). The two prefilters are exact in design and need a four-cell census (env `HC_PREFILTER_CENSUS`) before any code. Side finding: on Sena root lookup is 49.6% of work steps but 3.68% of instructions, so rank lookup ideas by instructions.
- **(k) state-repeat census 2.** Entry: [state-tabled-continuations](state-tabled-continuations.md). Status: measured. The census counts analysis work only (a lower bound at the two hooks); the dominant class on the heavy Bantu grammar is allomorph twins, not rule order; the stratum table (form ii) is not built this round. Next: census v2 (sibling flag and ordered-arrival hash probe).

Also open for the owner (from the graph-sharing research): is the per-word identity interner of one-build-identity inside the existing #249 and #481 approvals? Ideas phonological-analysis-rows, state-tabled-continuations, synthesis-input-dedup, compounding-rows-with-filter-key and template-slot-dominance-rows are memos or table extensions: approve a measurement-only phase (counters, no pruning) first?

## 2026-12-08 screen pass

A research pass on the screen (the FST cascade of ADR 0017 that answers yes, no or undecided before HermitCrab parses), after the backward pre-image screen replaced the forward one in #997. The screen has no C# counterpart, so nothing here is a Machine issue. Counts are the screen's own `steps` and `preimages` counters unless a line says wall time; wall times are from Linux on a loaded box and are provisional.

Method: the release build of the backward screen on 2,000-word samples of three lane grammars and on Sena, Indonesian, Aweti and Amharic; then a throwaway measurement build with counters (layers, tables, unchanged pre-images, parallel arcs, a time split) and a switch that composes layer runs. Neither the counters nor the switch are landed. Grammars: T is the Tamil lane grammar, S the Northern Sami one, W the Swahili one.

What the screen does per word today (measured, release build, 2,000 words each except Indonesian 70, Aweti 206, Amharic 30):

| grammar | layers / distinct tables | alphabet | pre-images per word | steps per word | peak states | table bytes | verdicts |
|---|---|---|---|---|---|---|---|
| T | 30 / 24 | 51 | 28.0 | 82,159 | 324 | 232,199 | all decided |
| S | 38 / 37 | 81 | 36.0 | 86,057 | 133 | 1,337,040 | all decided |
| W | 12 / 12 | 34 | 10.7 | 4,691 | 45 | 225,907 | all decided |
| Sena | 5 / 5 | 43 | 3.3 | 1,572 | 21 | 115,013 | all decided |
| Indonesian | 12 / 10 | 68 | 10.5 | 107,003 | 105 | 51,489 | all decided |
| Aweti | 105 / 23 | 130 | 29.1 | 525,416 | 134 | 162,518 | all decided |
| Amharic | 28 / 13 | 547 | 16.4 | about 52,000,000 | 1,559 | 2,000,521 | 23 of 30 `undecided` at the step cap |

Three facts decide the ranking. (1) On T and S the chain has a fixed length: every word, yes or no, runs all 28 or 36 pre-images and every `no` other than an invalid shape is decided at the top layer (105 of 105 on T, 272 of 272 on S, 500 words each), so cost is layers x automaton size. (2) Half to three quarters of those pre-images return the automaton they were given. (3) The costly grammars per pre-image (Indonesian, Aweti, Amharic) are the ones with large alphabets, and their automata carry 13 to 27 parallel arcs per state pair.

### Ranked opportunities

**1. Compose layer runs for the backward screen.** Owner approval needed: it restores three cap constants that #997 removed and adds a rule for when a composition is kept. Entry: [screen-run-composition](screen-run-composition.md).
- Mechanism: at build, compose each maximal run of adjacent reduced layers below the top layer into one table (product with an epsilon filter, then determinise and minimise), under state, arc and work caps; leave repeated blocks and any composition larger than its parts as they are.
- Evidence (measured on a prototype, rows byte-identical on 2,182 sampled words): steps per word fall 3.4x on T, 8.2x on S, 2.1x on W, 4.1x on Indonesian, 1.2x on Sena and Aweti. Composing tag-writing layers too gives 4.4x, 12.5x, 3.7x and 5.7x. Amharic gets worse (0.93x, build 0.56 s to 5.48 s), and composing Aweti's 41-copy block did not finish in 150 s.
- Helps: T, S, W and Indonesian now; every grammar with many phonology rules. Not Aweti or Amharic.
- Soundness (ADR 0017): composition is relation-exact, so no verdict moves. A cap hit during composition leaves the layers separate; it cannot produce `no`.
- Build cost and memory: untagged runs add 0.1 s of build on T and S and at most 2x the table bytes (232 KB to 474 KB on T). Tag-writing layers add about 1 s of build on T and 0.7 s on S, which pays back only after about 8,500 and 3,500 words. Per-word memory falls (peak states 264 to 171 on T).
- Interactions: #957 and #941 change the phonology layers this composes, so its numbers must be re-measured after they land, and the keep rule covers a run that stops paying. #1000 is unaffected (tables are per grammar). A query carrier inside a composed run needs the per-layer tables of that run.
- First slice (one PR): restore `compose` and its tests from the commit before #997, compose untagged runs outside repeated blocks, keep a composition only when it is no larger than a set multiple of what it replaces. Gate: rows byte-identical on seven grammars, the agreement gate and the four planted mutations of the old code, and `preimages`, `steps` and `buildSeconds` before and after in the PR.

**2. One chain per query.** Owner approval needed: the reason code `budget.query-carriers` stops being produced and the per-query counters change meaning. Entry: [screen-query-one-chain](screen-query-one-chain.md).
- Mechanism: carry two automata up one chain, the plain pre-image `U` and a marked one `M`, with `M' = pre(M) ∪ pre_marked(U)` at each carrier layer, in place of one whole screen per carrier.
- Evidence (measured): on T, 11 single-affix queries over 40 words run the 28-pre-image chain 11 more times (1.9 s against 0.05 s for the plain pass); on Aweti 8 of 8 single-rule queries are refused with `budget.query-carriers` for all 27 plain-yes words, after 0.2 to 1.1 s of build each.
- Helps: every grammar for query cost (estimate: Q queries cost about one plain chain plus Q small ones); Aweti and Amharic for the refusal; the aggregate query of #739, which has many carriers.
- Soundness: pre-image distributes over union, so the pair chain computes exactly the OR over carriers that the per-carrier screens compute. A cap hit on either automaton is `undecided`.
- Build cost and memory: lower. One marked table per distinct carrier table in place of up to 16 table sets; `U` and `M` live for one word.
- Interactions: #1009 moves the query runner (do this after it); #1000 shares tables by `Arc` (compatible); #941 and #957 do not touch the chain.
- First slice (one PR, no behaviour change): share the reduced unmarked layers across carriers ([screen-distinct-layer-build](screen-distinct-layer-build.md)). Gate: rows and counters byte-identical, per-query `buildSeconds` before and after on T, S and W. Second slice: the pair chain, gated by `cascade_query_gate`, `screen_affected_mutation` and a new comparison with the per-carrier screens on random stacks.

**3. Set-labelled arcs.** No owner approval needed. Entry: [screen-set-labelled-arcs](screen-set-labelled-arcs.md).
- Mechanism: an automaton arc carries a token set; the table keeps identity-over-a-set and epsilon-output-over-a-set arcs apart from explicit ones; the quotient compares the union of sets per target block.
- Evidence (measured): reduced automata carry 13.4 arcs per state pair on Indonesian, 22.8 on Aweti and 27.2 on one Amharic word, against 2.1 to 2.3 on T, S, W and Sena. One Amharic layer is 2 states and 143,936 explicit arcs.
- Helps: Indonesian and Aweti (estimate 5x to 10x fewer steps), Amharic (fewer arcs, but its automata are also wide in states). Nothing on the lane grammars today.
- Soundness: a set label stands for exactly its expansion, and the per-target union keeps the quotient equal to today's. A label that is too wide only over-accepts; a label that is too narrow would lose a reading, so the gate is expansion equality.
- Build cost and memory: tables and per-word automata shrink by the measured ratio; a set intersection costs alphabet / 64 word operations, so single-token labels must stay plain tokens.
- Interactions: #957 enlarges exactly these automata (restored environments), so this is what keeps it affordable; #941 adds class arcs; #1000 unaffected.
- First slice (one PR): set labels in the automaton and its quotient only, tables unchanged. Gate: rows byte-identical on seven grammars, expansion-equality property test, one planted mutation that drops a member, steps before and after on Indonesian and Aweti.

**4. Build each distinct layer once.** No owner approval needed. Entry: [screen-distinct-layer-build](screen-distinct-layer-build.md).
- Mechanism: reduce and read each distinct layer once, convert a minimal layer to a screen table directly, and let a query reuse the plain screen's layers.
- Evidence (measured): Aweti has 105 layers and 23 distinct tables, Amharic 28 and 13; a query rebuilds every layer once per carrier (0.06 to 0.13 s per query on T, 0.2 to 1.1 s on Aweti, 6 to 9 s for a root query on S).
- Helps: session build on Aweti (4.6x less reduction work) and Amharic (2.2x); query build on every grammar. Nothing per word.
- Soundness: the same tables result; the screen already treats equal tables as one.
- Build cost and memory: lower on both.
- Interactions: #1000 puts tables behind `Arc` (same files); #965's serialised stack removes the plain half of this cost, not the query half.
- First slice (one PR): time layer build, reduction and table read apart, then dedupe the part that dominates. Gate: rows and `tableBytes` byte-identical.

**5. Flat scratch storage for the pre-image and its reduction.** No owner approval needed. Entry: [screen-flat-scratch](screen-flat-scratch.md).
- Mechanism: offset-plus-value arrays for the automaton, one scratch arena per screen reused by every pre-image, a stamped dense index, epsilon removal fused into the product.
- Evidence (measured): the reduction is 58% to 77% of per-word time on six grammars; about 20% of instructions are in the allocator on T; clearing the dense index is 6.7% on S today and 30% of what is left after composition.
- Helps: every grammar (estimate 1.2x to 1.5x fewer instructions per word).
- Soundness: the same automaton is computed; nothing in the arena survives a word.
- Build cost and memory: one arena per thread, bounded by the existing byte cap and charged to it.
- Interactions: conflicts with #1000 (each thread's fork needs its own arena) and #1009 (same file): do it after both.
- First slice (one PR): the arena and flat arrays alone. Gate: rows byte-identical, callgrind instructions down at least 10% on T and Aweti.

**6. Skip layers that cannot touch the word.** No owner approval needed. Entry: [screen-inert-layer-skip](screen-inert-layer-skip.md).
- Mechanism: per layer, a per-grammar token set outside which the layer is the identity; per word, skip the pre-image when the automaton has none of those tokens.
- Evidence (measured ceiling): 47% to 74% of pre-images return their input on T, S, W, Sena and Aweti. How many of those the token test finds is not measured.
- Helps: the layers item 1 leaves uncomposed; all of T, S and W if item 1 is not approved (at most 2x to 4x).
- Soundness: a skip is exact only if the layer is a total identity on the remaining tokens; the gate is equality with the computed step.
- Build cost and memory: one bitset per layer.
- Interactions: #957 adds layers that touch few words, which raises its value.
- First slice: count what the token test finds in a measurement build; build only above half of the ceiling.

Not ranked because they are defects, not speedups: three loops run outside the step and byte caps (the refinement, the top test and the raw pre-image), and the summary reports `built` and `followed` when the screen or a query was refused. Both are written up as issue drafts for the lead.

### rejected-2026-12-08-screen (do not re-propose)

Counts are from the measurement build of 2026-12-08 unless a bullet names another source.

- **minimal-dfa-pre-image:** rejected: determinising and minimising the pre-image automaton, in place of the bisimulation quotient, gives 15% fewer states on T, 0% on S and W, 2% on Sena and Aweti and 42% on Indonesian, and the subset construction visits up to 1.4x the quotient's states first (`canonMinStates` against `redStates` counters).
- **language-canonical-repeat-detection:** rejected: comparing languages in place of automata finds a block repeat earlier in 0 of 1,497 blocks on T and 0 of 500 on S; it saves 4.9% of pre-images on Indonesian and 9.4% on Aweti and needs a determinisation per step (`langEarlier` counter).
- **k-gram-prefilter:** rejected: on T at most 102 of 2,000 words (5.1%) contain a bigram that no accepted word of the sample contains, and 16% of held-out accepted words contain such a bigram too, so a bigram table derived from the grammar would reject fewer than that before the chain runs (a script over the screen's rows; the table itself was not built).
- **block-powers:** rejected: composing the copies of a repeated block did not build in 150 s on Aweti (41 copies; prototype switch with tag-writing layers), and an earlier attempt on the forward screen failed in determinise and minimise at 40x the compose caps (the investigation behind #949).
- **flat-triples-in-refinement:** rejected: +4% instructions on T (callgrind, recorded with PR #997); the wider change is [screen-flat-scratch](screen-flat-scratch.md).
- **lower-step-cap:** rejected: the 6 accepted words of a 30-word Amharic sample cost 45,000,000 steps on average against the cap of 50,000,000, so a lower cap makes capped words cheaper only by turning decided words into `undecided` (release build counters).

Parked, needs an owner ruling before any work: **batch-trie** (PanGloss #648), screening a word list as one trie. It keeps word-dependent state across words, which the 2026-12-08 ruling on the backward screen excludes. Measured sharing, for scale: a prefix trie holds 0.32 to 0.36 nodes per character on full type lists of 90,000 to 280,000 types (about 3x), but only 1.3x to 1.4x at 1,000 words and 1.7x to 1.9x at 10,000.

## 2026-12-31 synthesis census

PanGloss #2108, at `4a03c1c0f`: release `batch`, one thread, callgrind instruction counts and throwaway counters (not committed), no word capped or timed out. Every prototype gave the same signatures and statuses as the unchanged build; their work columns were not compared.

Synthesis share and where expanded variants end:

| grammar | words parsed | parse instructions | synthesis share | synthesis work steps / all steps | variants | matched | refused before synthesis | no word | invalid | surface mismatch | synthesis steps on dead variants |
|---|---|---|---|---|---|---|---|---|---|---|---|
| tam | 400 | 212 M | 2.4% | 2.4% | 31 | 26 | 0 | 4 | 1 | 0 | 10% |
| swh | 273 | 437 M | 37.8% | 35.9% | 533 | 342 | 90 | 80 | 21 | 0 | 14% |
| sme | 200 | 1,146 M | 9.5% | 11.4% | 704 | 82 | 406 | 79 | 127 | 10 | 69% |
| sena | 170 | 472 M | 23.6% | 19.0% | 265 | 193 | 0 | 44 | 28 | 0 | 25% |
| mbugwe | 100 | 27,105 M | 66.1% | 81.3% | 30,125 | 227 | 32 | 25,210 | 505 | 4,151 | 99% |

Measured ceilings, as a share of parse instructions:

| candidate | tam | swh | sme | sena | mbugwe | verdict at the 10% gate |
|---|---|---|---|---|---|---|
| recorded-allomorph-replay (PanGloss #550) | 0.0% | 0.0% | 0.7% | 0.0% | 5.8% | park |
| pending-rule-once-per-word, one call-scoped cell (PanGloss #573) | 0.1% | 12.2% | -0.6% | 4.5% | 6.9% | build |
| the same, keyed by the whole word within one call | 0.1% | 12.6% | -0.7% | 9.5% | 19.2% | not built: the key must hold every field synthesis reads |
| synthesis-template-walk-index (all walk self time) | 0.1% | 3.3% | 0.6% | 1.5% | 6.0% | park |

synthesis-input-dedup: no identical synthesis input on four grammars; 3,204 of 30,125 variants (10.6%) on mbugwe, so the ceiling there is about 7% of parse instructions. Park. synthesis-prefix-table: not measured apart; rule applications repeated per word are 80% on mbugwe, of which 77% already repeat inside one template call. Park.

one-pass-wildcard-synthesis (PanGloss #1271): on `stems` for 30 unknown tam words, limit 5, synthesis is 137 M of 232 M parse instructions (59%), 93 M of it phonological. The share is over 25%; the entry's gate is a 25% gain, which is not measured.

The built form of pending-rule-once-per-word (main `754915a38` against the branch) creates the cell only when two templates of the stratum list the pending rule. Without that check sme cost 0.69% more instructions and isl 0.21% more. All ten grammars below gave byte-identical signatures and statuses (`parse_compare.py --multiset`) and the same work steps for every word; `conformance-test -Scope all` passed. The sme list is a 4,968-word sample. The Tamil and main5 grammars of `fst-production-20261103` were not run: their files are gone from the machine.

| grammar | words compared | words counted | parse instructions, after against before |
|---|---|---|---|
| swh | 6,346 | 300 | -13.88% |
| mbugwe | 1,645 | 100 | -8.55% |
| sena | 6,146 | 300 | -4.48% |
| aweti | 206 | 194 | -0.30% |
| tam | 6,959 | 300 | -0.14% |
| amharic | 673 | 300 | -0.08% |
| ceb | 10,318 | 300 | -0.27% |
| indonesian | 70 | 70 | +0.01% |
| sme | 4,968 | 200 | +0.11% |
| isl | 15,627 | 300 | +0.13% |

## Entries

Fields: Status; Blowup; Mechanism; Where; Gain; Parity; Memo/cache; Prior art; Issues; Next. Where a field is unknown it says so.

### query-surface-dfa
- **Status:** rejected: build over 2 s per object against a 2 ms gate, 0 of 55 objects built within 100,000 layer-state tuples (2026-12-31, measured for #2114; this entry). History: 2026-12-31 measured, gate missed.
- **Blowup it targets:** a query over one root or affix runs the marked chain on every word, although most words cannot be spelled by any derivation that uses the object (#2114, the #2118 redesign).
- **Mechanism:** per object, the surface necessity DFA `D_obj`: the marked carrier layer read with a free input, composed forward through the plain layers below it, determinized over the surface tokens, trimmed and minimized. A word outside it is a certain `no`, so it could be ANDed into the needs bitset before the marked screen. Optional 2/3-gram cut sets and a corpus bitset index were to follow the gate.
- **Where in PanGloss:** would sit beside `QueryBase` in `rust/crates/pg-cascade/src/query/` and be read by `rust/crates/pg-service/src/screen/query_run.rs`. In C#: nothing to match.
- **Expected gain:** the gate was a median build under 2 ms (or under 5 ms and repaid on 10,000 types) with at least 85% of types rejected at under 100 ns per word and no false negative. Not reached, so rejection, walk time and false negatives were not measured.
- **Measured:** the prototype built each `D_obj` by lazy subset construction over tuples of layer states with a 100,000-tuple cap (400,000 for the first 18 tam roots). Release build, one thread, Linux on a loaded box (provisional); 10,000 types per grammar, objects every k-th from the grammar's root and affix ids. Every object hit the cap: tam 30 of 30 affixes after 2.0 to 7.7 s, 5 of 5 roots after 0.7 to 1.2 s, and 18 of 18 roots at 400,000 tuples; swh 8 of 8 affixes after 2.5 to 22 s; sme 8 of 8 affixes after 1.8 to 7.0 s and 4 of 4 roots after 4.2 to 16.7 s. The cascades are 39 layers (tam, Zone 0.0 has 310,285 states), 13 (swh) and 137 (sme, Lex 64,503 and Zone 0.0 53,969 states).
- **Why it fails:** an affix carrier reads a free input, so the layers above it are not there to narrow it and the product of its states with the composed phonology below is close to the whole grammar's surface language. A root carrier is small but the zone net below it is the full affix paradigm (310k states on tam), so the language is the root with every affix combination under every rule. Neither is cheap to determinize per object, so the cost is the grammar, not the object. Phonology queries (`changed_layers`) are ineligible by construction.
- **Parity risk:** none while unbuilt. The construction is a superset of the marked screen's `maybe` language (exact for a layer-0 carrier), so a reject would be a certain `no`; a unit test checked this against the marked screen on every word up to length 4.
- **Memo/cache?** borderline (a retained `D_obj` per prepared query would be a retained per-request structure; it would need the 1 MiB cap and an entry in `docs/development/memoization-exceptions.md`).
- **Prior art:** none found beyond the screen's own marked chain (`rust/crates/pg-cascade/src/query.rs`).
- **Issues:** sillsdev/PanGloss#2114, #2118.
- **Next step:** do not retry per-object determinization over the whole net. A cheaper sound cut would have to come from the tagged arcs themselves (for example the morphotactic positions a tag can occupy) and must be shown sound under the phonology layers first.

### screen-first-batch
- **Status:** landed (PR #1568, merged 2026-12-22: `batch --screen-first skip|check`; #1553 closed). History: 2026-12-21 measured (ceiling only).
- **Blowup it targets:** in a corpus run HermitCrab searches in full for words the grammar cannot parse. The screen already answers `no` for many of them at 0.05 ms or less per word.
- **Mechanism:** an opt-in `batch` flag builds the plain screen first and writes the ordinary no-parse row for a word whose verdict is `no`. A `yes`, an `undecided` or a refused screen build goes to HermitCrab as today.
- **Where in PanGloss:** `rust/crates/pg-cli/src/batch.rs` and the screen session in `rust/crates/pg-service/src/screen/`. In C#: nothing to match.
- **Expected gain:** measured, 5,000 random words per grammar: words with a `no` hold 42% of parse time on sme, 22% on tam (43% with `--template-stage on`) and 9% on swh. The times are wall times from a loaded box, so only the shares are usable. The screen build must be paid back: about 2.5 s of CPU on sme, under 0.5 s on tam and swh.
- **Measured with the flag:** 5,000 words per grammar, `--threads 1`, user CPU with start-up: sme 262 s to 151 s, tam 21.6 s to 17.6 s, swh 7.6 s to 7.0 s, `pangloss batch` off against `skip`, two runs each, Linux (provisional). Break-even on sme is about 150 words with no layer cache and about 100 with a warm `--cache-dir`. Peak memory on sme rises from 160 MB to 255 MB. Analyses were identical and `check` found no wrong `no`.
- **With the template stage (#1663):** used for 800 words or more. tam, 3,000 random words, one thread, instructions with load and build: 319.1 G without a screen, 271.1 G with the plain screen, 224.8 G with the stage; parse steps saved 18.1% and 38.3%; the stage's extra build is repaid after 799 words. No wrong `no` in 1,235 words with a reading. A stored stage in `--cache-dir` saves only 1.6 G of its 17.6 G, because the reduced layers are not stored. No change on sme, swh or ceb, which build no stage.
- **Parity risk:** a wrong `no` would now lose a parse, so this rests on ADR 0017. None of the 14,756 words in the sample had an analysis and a `no`. Keep it opt-in, and keep a mode that parses the `no` words anyway and fails on a disagreement, for sweeps. Refuse the flag with `--partials`, since a word the screen rejects can still have partial analyses, and with a trace, statistics, `--work-columns` or `--cost-column`, since those rows describe the search. A stopped or incomplete screen run is not a `no`.
- **Memo/cache?** no.
- **Prior art:** a cheap filter before an exact parser is standard in wide-coverage parsing; see screen-guided-parse.
- **Issues:** sillsdev/PanGloss#1553.
- **Next step:** run `--screen-first check` in corpus sweeps, and measure on Windows.

### query-one-pass-marks
- **Status:** rejected (2026-12-31; #2116 measurement gate failed on `6ce43db8f`).
- **Blowup it targets:** `screen --query` runs one marked chain per distinct mark and word. On tam, 20 queries cost 2.4 to 4.9 ms per word, where the plain screen costs 0.05 ms or less.
- **Mechanism:** all queries ask the same kind of question: does some accepting path of this word cross a marked arc? One backward pass gives, at each layer, what can still reach acceptance. One forward pass over it gives what is reachable from the start. An arc between the two lies on an accepting path, so one walk per layer reads off every root and rule tag. The existing read-out drops the tags of non-head roots, which queries do mark, so the shared pass must collect those too. A phonological-rule mark becomes one local test at its own layer.
- **Where in PanGloss:** `rust/crates/pg-cascade/src/screen/pin_readout.rs` already does this for tags (#1437), called only by `CascadeAnalyzer` and tests. The caller to change is `rust/crates/pg-cascade/src/query/set.rs`.
- **Measured (#2116 gate, `6ce43db8f`, 500 words each, release, 1 thread):** `#2112` brought 20 marked tag chains down to `0.08–0.19 ms/word` on tam and `1.6–1.9 ms/word` on sme. Composed-tail `PinScreen` took `0.73 ms/word` on tam (4–9x slower than 20 chains, failing the `< 1/3` gate) and `34.0 ms/word` on sme (~20x slower); uncomposed `PinScreen` took `1.21 ms/word` on tam and `603 ms/word` on sme (400w, 240 incomplete). Surface-necessity DFA bank `D_p` rejected `43.2%` of `(word, rule)` pairs on tam (5/10 rules rejected 0%, failing the `>= 50%` gate) and `77.2%` on sme. For the two Part 1 changes landed under `#2116`: (1) running the plain screen first for `>= 4` queries had a query-only ceiling of `4.5–5x` on tam phonology and `2.5x` on sme phonology when comparing plain-`yes` words against all words (excluding the plain pass); end-to-end on 500-word frequency samples (`tam` 4.6% plain-`no`, `sme` 11.8% plain-`no`, `--threads 1`, warm screen cache), callgrind net-of-load Ir on `tam` was `0.999x` on `aff1`, `1.001x` on `aff20`, and `0.941x` on `phon20` (while a 1-phonology-query plain-first trial regressed `1.234x`, so `Q < 4` stays mark-first), and `sme-phon20` user CPU dropped `436.9s -> 299.2s` (`0.685x`); (2) sharing identical session `Screen` tables in `PreparedQuerySlot` cut accounted bytes from `480 KB -> 178 KB` (`63%` shared, retains under 1 MiB) on tam and `3.29 MB -> 2.28 MB` (`31%` shared) on the 31 MB sme grammar.
- **Expected gain:** a guess: about 3x at 20 queries on tam, and more with more queries, because the cost stops growing with the number of marks. It also replaces one table build per query (0.2 s each on sme in a 241-query run).
- **Parity risk:** none for parses. Answers must equal the per-query chains. A cap hit in the shared passes makes every query of that word `undecided`, so fall back to the chains there. Compound-rule queries run on a different root set and stay on their own stack. Gate: equality with the chains on random stacks and on the three lane grammars, plus one planted mutation.
- **Memo/cache?** no. Both passes belong to one word.
- **Prior art:** forward-backward computation of arc posteriors on lattices, with "possible or not" in place of a probability. No published measurement of it on a cascade of transducers was found.
- **Issues:** PanGloss #1555, #2116. It replaces the remaining ideas of PanGloss #739 (closed).
- **Next step:** `PinScreen` wiring is dropped; `D_p` is deferred unless phonology queries still need headroom after adaptive plain-first and `PreparedQuerySlot` table sharing (#2116).

### deletion-tail-filter
- **Status:** landed (#1725, merged 2026-12-29). Earlier: in-progress.
- **Blowup it targets:** undoing a deletion restores the segment as an optional node at every place its environment allows, and each one multiplies the forms the rest of the analysis works through.
- **Mechanism:** at load, read the suffixes that may follow each gap as a right-to-left automaton, and restore the segment only where some suffix sequence can come after it. A load-time condition switches the filter off for a grammar where a rule turns a segment into a filtered one or into one deleted with nothing required around it, a rule looks across a repeated part holding segments it changes, or a rule's sites can break each other (`deletion_shapes.rs`); `grammar.rule.deletion-tail-filter` reports which. Where it acts, one node per gap also holds the union of the sounds any rule can restore there, and every reader of such a node takes that set into account.
- **Where in PanGloss:** `rust/crates/pg-rules/src/rewrite/deletion/deletion_tail.rs` and `star_set.rs`. In C#: nothing to match.
- **Expected gain:** filter on against off on the grammars as they stood on 2026-12-28 (before the rebase onto main `ae8af217d`; `--threads=1`, readings equal as multisets of whole analyses with morpheme ids), work steps: North Sámi 500w, sampled evenly over the list, 0.213x (370.56M → 78.93M), 60w 0.346x (54.69M → 18.94M); Icelandic 40w 0.911x, where 28 of the 40 words get slightly dearer (at worst 1.15x the steps) and a few carry the gain. It acts on none of Tamil, Turkish, Swahili and Cebuano. Earlier, on copies of 2026-12-23: combined filter + star sets against main `3acecb360` (release, `--threads=1`, `parse_compare.py --multiset` and exact morpheme multisets identical on every list), work steps: North Sámi 500w 0.230x (196.58M → 45.25M), 60w 0.106x, 30w 0.136x; Icelandic 500w 0.669x, 40w 0.657x, 60w 0.478x; Tamil, Swahili, Cebuano and Turkish (500w each, filter off) 1.000x. Instruction counts were not re-measured on this base.
- **Parity risk:** it can lose readings that the search without it finds only by restoring a segment where nothing needs it. Three condition-2 synthetic seeds remain lost, of one shape: a simultaneous merge with overlapping inputs, which is declined (sillsdev/machine#742). A rule whose sites can break each other's environment switches the filter off: simultaneous changes and one-sound deletions whose sites wait for each other, insertions, and every rule that changes the number of sounds (1->2, 1->3, 2->1 and so on). An independent review built counterexamples for the last classes on paper, and the check was widened to them; they had not been run with the older check. No proof says there are no other shapes. The filter also finds generated readings that HermitCrab misses (`docs/divergences/gh-1556-deletion-filter-finds-more.md`). A set is wider in features than its members, and a reader that ignores it loses readings; `pg-repo-guards` fails on a new read of the iterative flag. 7,763 acting fuzz grammars (`mine` 4,055, `deep` 1,773, `sme` 1,935): 0 lost, 0 panic. Two deleted segments in one gap no longer switch the filter off, because the star of a gap stands for all of them: 40,532 further fuzz grammars where they can meet, 1 lost, by a simultaneous 1->2 rule, which now switches the filter off with or without such a gap. Neither the simultaneous 1->2 condition nor the wider check has been fuzzed. The compound head check (`compound_head_gate`) walks a head's shape with the root lookup's own matcher, so it reads a set star any number of times too. Gates: `rust/crates/pg-parse/tests/deletion_tails.rs` against forward generation, `deletion_star_sets.rs`, `compound_head_gate.rs` (`a_star_that_holds_several_deleted_segments_can_start_the_head`), and the conformance fixtures on against off.
- **Memo/cache?** no.
- **Prior art:** none found.
- **Issues:** PanGloss #1556, #1725.
- **Next step:** fuzz the widened check (1->2, 1->3, inputs of several sounds, insertions) with the filter forced on against off. The merge shape already gets a load warning (#1843).

### screen-guided-parse
- **Status:** rejected (2026-12-31; the by-deletion gain below was measured on 2026-12-21, then the filter was built and timed with the read-out included).
- **Blowup it targets:** HermitCrab tries every rule on every intermediate form, though most rules cannot take part in any reading of the word.
- **Mechanism:** read off, per word, the roots and rules that lie on an accepting path of the screen, and let the parser try only those. HermitCrab still does the whole search over them, so trails, order and duplicates stay its own.
- **Where in PanGloss:** the read-out in `pg-cascade`, the grouping in `rust/crates/pg-foma/src/pin_confirm.rs`, and the filters of `ParseRun::select` in `pg-parse` exist. Joining them for the main parse does not. In C#: nothing to match.
- **Expected gain:** measured on 36 `yes` words per grammar (24 random, 12 from the slowest 2%). For each word, every affix the screen ruled out was deleted with `--without`, one affix kept in a slot that would have become empty. The median word got 1.80x cheaper on sme, 1.54x on tam and 1.44x on swh; the totals, which the slow third dominates, fell 2.08x, 1.48x and 1.27x. On sme, also deleting the compounding rules the screen ruled out (each was impossible for most of the words) brings the median to 2.10x and the total to 2.45x. That second step needs new code: `rule_is_allowed` (`rust/crates/pg-parse/src/pins.rs`) admits every compounding rule, so the filter as it stands gives only the affix figures. Roots were not restricted, so more may be left. The read-out's own cost is not included and may use up the gain on swh and on short tam words.
- **Parity risk:** the readings were the same on all 108 words, and again on the 36 sme words with compounding rules removed. A rule may be dropped only if no reading can use it. ADR 0017 takes that as its premise for every root and rule, but its conformance gate compares morpheme sets, and a compounding rule is not a morpheme. #762 (open) records that the compound marks are checked together and not rule by rule, so the compounding part of the gain waits for a per-rule check against HermitCrab. Fallback: a word whose read-out is `undecided`, stopped, incomplete or holds a tag the grouping cannot resolve is parsed with no filter, and so is every word when the screen build is refused. Checks that read a rule without applying it (blocking, disjunctive allomorphs) must still see the full grammar; in a first trial, deleting every affix of a required slot added a reading for 3 words, so filter the rules and never edit the grammar.
- **Memo/cache?** no.
- **Prior art:** Matsuzaki, Miyao and Tsujii 2007 filter an HPSG parser with a context-free approximation and report about a six-fold gain; Kiefer, Krieger, Carroll and Malouf 1999 use exact rule filters. No published case of a finite-state approximation guiding a rule un-application search was found.
- **Issues:** PanGloss #1556.
- **Result of the build (2026-12-31, #1556):** a prototype asked the existing `PinScreen` (raw `layer_refs()`, forked per word) for each word's roots and rules and passed them to `ParseRun::select`; a word whose read-out was not complete parsed unfiltered. On sme with `--guess=false`, 20 words: read-out 28.0 s (1.4 s per word, dev profile with optimized deps; 1.1 s per word in a release build), every one of the 20 stopped at `StepCap`, so 0 guided and 20 unguided, and the parse itself is about 10 to 30 ms per word (sme, 600 words, release: 19.4 s). The read-out alone is 50 to 100 times the parse it would save, so the total is a loss of more than an order of magnitude, far under the 1.5x gate, and it could not be parity-checked because nothing was guided. With the project's own guess-roots setting (sme and tam both have it on) the filter is unsound, because guessed roots carry no tags, so those runs are unguided by design. Not done: swh was not timed, and the read-out was not tried on the reduced screen layers; a 10x cheaper read-out would still cost more than the parse. Revisit only with a read-out that is a by-product of the screen `yes` query (see query-one-pass-marks), not a second pass.
- **Next step:** none unless query-one-pass-marks lands and yields the roots and rules as a by-product.

### landed-screen-work-2026-12

Screen changes that landed after the 2026-12-08 pass without a row of their own. Numbers are from each PR.

- **screen-fused-last-layer:** #1184, merged 2026-12-11. The plain screen searches the last layer together with the top layer and does not build its pre-image: instructions down 17.5% on tam, 4.4% on swh, 8.3% on sme (Windows counters).
- **screen-identity-early-yes:** #1223, merged 2026-12-12. A `yes` is given as soon as every layer above contains the identity: Amharic 511.7 M to 21.8 M instructions per word; the lane grammars are unchanged.
- **query-shared-tables:** #1475, merged 2026-12-18. The queries of a run share plain tables and build in parallel, and a word with a plain `no` skips its marked chains.
- **query-two-phase-aggregate:** #1481, merged 2026-12-19. One union query runs before the separate ones. On tam it removes almost no words with 18 to 20 broad marks (98% to 100% go on to the separate queries; measured on 5,000 words for this pass, not in the PR), so there it is mostly a cost; query-one-pass-marks would replace it.
- **query-fused-marked-last:** #1547, merged 2026-12-21. The marked chain also searches the last layer with the top layer: 2x to 7x less CPU per phonological-rule mark on tam, about 1.8x on sme.
- **surface-nfa-tier1:** #2115, #2073. Compiles a bisimulation-reduced epsilon-free `SurfaceNfa` (up to 48 MiB, 128 layers, 32M eps-free arcs, 1.5M bisim states) for plain yes/no and edit-distance survivor screening on the base stack. Under #2115 (16 MiB cap, dev `[optimized]` gate), 4/5 core grammars were 0.09–0.41 MiB, yes/no 7.8–57x, edit-2 5.03–13.25x with 0 `ball_capped`, 0 FN/over across 73,168 queries. Under #2073, switching `refine_blocks` to worklist partition refinement (keeping the largest block per split, checking `interrupt`) and raising `max_eps_free_arcs` 4M->32M, `max_bisim_states` 200k->1.5M, and `SURFACE_NFA_MAX_BYTES` 16->48 MiB (with a 3x factor in `suggest_screen` and pack-time fallback if `SCRN` exceeds the 48 MiB WASM pack limit) brings `sme` onto Tier-1 (40,455,740 bytes / 38.58 MiB, built in 10.68 s vs 20.7–35.4 s before largest-block retention; `pangloss pack` `SCRN` 48,413,631 bytes / 46.17 MiB; 2,266 forms: 145,996 -> 288 steps/form, 2.872 -> 0.077 ms/form, 0 mismatches vs Tier-2+coreach). Uncontended `speller-bench` on `sme` (`--seed 42 --sample-size 60 --suggest-budget-ms 2000 --max-edits 2`): coverage identical (`5260/8344` types, `15808/20168` tokens, `incomplete: 55`); `d1_kbd` T1 48->54, T5 50->56, complete 26->43, p50 1422.8->322.0 ms, p95 2006.1->1625.6 ms; `d1_rand` T1 22->30, T5 34->45, complete 26->47, p50 1999.4->329.1 ms, p95 2015.1->2000.3 ms; `d2` T1 1->2, T5 2->10, complete 7->26, p50 2008.1->1003.0 ms, p95 2104.3->2003.0 ms; `tier0` complete 58->59, p50 3.52->1.80 ms, p95 359.49->15.80 ms; `fuzz` 16 cases, 0 crashes/timeouts, `maxMs` 5485.0->1944.0 ms. Tradeoff: `ceb` cold-build failed `add_surface_nfa` probe rises from 15.48 s to 34.01 s before falling back to Tier-2; `swh` stays flat (3.77->3.37 s); `tam` (8.70 MiB), `tur` (2.11 MiB), and `isl` (12.27 MiB) remain on Tier-1.

### shape-table
- **Status:** landed (PR #488, v0.35.0 sweep). The one other owner-approved memo besides the root trie (`CLAUDE.md`).
- **Blowup:** the same affix or realizational rule is matched against the same shape once per parent path.
- **Mechanism:** a bounded per-word table keyed by interned shape and rule; first application stores the ordered edges, later ones read them.
- **Where:** `rust/crates/pg-rules/src/shape_graph.rs`; C# `CombinationRuleCascade.ApplyRules`, `AnalysisAffixProcessRule.Apply`.
- **Gain:** measured across the sweep: instructions down 13% to 85% on the heaviest Tamil grammars, about 3% to 85% elsewhere; Mbugwe's capped word ends 17.6x fewer steps. Regression of +0.78% on one light grammar (see shape-table-lazy-rows). v0.35.0 sweep, work steps: Tamil heaviest-24 variant 750M to 114M (0.152x), its core list 20.2G to 13.2G, the base core 11.7G to 9.9G, Mbugwe 7.79G to 4.95G (28 memory-capped and 9 timed-out words remain). The graph moved the point where the heaviest Mbugwe words give out (one word that needed 16.4G steps before now ends in a memory cap at 100 MiB after 0.93G), it did not remove their growth: see unordered-stratum-order-explosion and optional-run-enumeration. Compounding is excluded from the graph (idea compounding-rows-with-filter-key); other row kinds are ideas (phonological-analysis-rows, template-slot-dominance-rows).
- **Parity:** results identical on every swept grammar; key is the full shape plus rule and `prune_disagreeing_copies`.
- **Memo/cache?** yes, approved. **Prior art:** none external. **Issues:** PanGloss #481; machine#653 (C# shares it). **Next:** machine port by the `conformance` lead.

### match-memo
- **Status:** landed (PR #480, issue #477); the structural fix behind it is shape-table.
- **Blowup:** a derivational affix restricted by a From category pushes unrelated words to the work limit.
- **Mechanism:** memoise rule matches per parse. **Where:** analysis rule matching in `pg-rules`. **Gain:** see PR #480. **Parity:** landed without full breakage analysis, which is why `land-an-optimization` exists.
- **Memo/cache?** yes. **Issues:** PanGloss #477. **Next:** none.

### root-trie-cache
- **Status:** landed. Per-word, keyed by exact stratum and shape, 1 MiB of accounted allocation, immutable index results only (`CLAUDE.md`). **Issues:** PanGloss #92.
- **Blowup:** repeated root-trie searches. **Parity:** overlay suppression, filtering, dedup and materialisation run on every lookup. **Memo/cache?** yes, approved.

### analysis-memo-bounds
- **Status:** landed then removed with the memo (divergence 045). **Source:** `docs/research/analysis-memo-explosion.md`, `docs/research/2026-09-10-analysis-memo-fixes-for-machine.md`.
- **Blowup:** the analysis memo exhausted memory on explosive words; three independent causes found (order-invariant key retained full counts, and others; see the note).
- **Parity:** efficiency-only without a cap; under a cap, step counts decide which words finish (divergence 045). **Issues:** none open. **Next:** none; read the note before proposing any memo.

### analysis-memo-net-cost
- **Status:** rejected: each step about 3x dearer and memory 363 MB against 43 MB (44 words, 200k cap; memo-is-a-net-cost.md), as a general speedup. **Sources:** `memo-is-a-net-cost.md`, `memo-sena-bisect.md`, `memo-entry-work-value.md`, `memo-eviction-tuning.md`.
- **Finding:** on one heavy grammar, memo-on was 21,262 ms against 9,683 ms off on 44 words at a 200k cap (each step about 3x dearer), memory 363 MB against 43 MB; on another, memo-on was 2.6% faster at identical memory. The Sena bisect found the memo's value collapsed (1.47x to 1.00x) at the upstream analysis port. Step-cap rescue is the memo's only measurable benefit.
- **Lesson:** a general memo keyed on analysis state costs more than it saves once the algorithm merges states. A new memo needs owner approval and a bisect like this one.

### live-frontier-streaming
- **Status:** landed (Fix B, streaming `apply_mrules`/`apply_templates`). **Source:** `live-frontier-memory-bound.md`, `word-memory-trace.md`.
- **Blowup:** peak memory (about 5.4 GB on one word) is the in-flight frontier, not the memo. **Issues:** none; the C# analogue is machine#639 and #640.

### work-cap
- **Status:** the containment mechanism has landed: a per-word work cap (default `--work-cap` 5,000,000,000; a capped word is a typed `CAP` row; divergence 052). PanGloss #144 is still OPEN and no longer asks for the cap: it asks for the language bounds to be explicit and configurable and shared by HermitCrab and the FST (a bounds block for `max_stem_count`, deletion reapplications and a per-rule maximum, printed by `grammar-health` and stored in the FST artifact; the FST either unrolls each bound exactly or refuses naming it). None of that has landed. The cap is containment, not a language bound, and does not substitute for them. Resource containment, not a speedup. **Source:** `per-word-search-work-cap.md`, `step-cap-default-measurements.md`. **Issues:** PanGloss #144 (open).

### shape-table-lazy-rows
- **Status:** idea; needs an owner decision because it departs from the approved "store on first sight" design. **Source:** v0.35.0 Tamil analysis in the lane's sweep record.
- **Blowup:** the shape table costs about 21k instructions per word (about 1.2% of a light grammar) on words with no repeats. **Mechanism:** intern on the second sighting with an allocation-free seen-set; the smaller safe variant computes `accounted()` incrementally (about 10M of 55M).
- **Parity:** row creation timing only; results identical. **Memo/cache?** yes (changes an approved one). **Issues:** follow-up PanGloss issue filed after v0.35.0 (search "accounted"). **Next:** measure the incremental `accounted()` first; confirm with instruction-compare on the same list.

### fst-dedupe-instances
- **Status:** rejected: 112 of 20,000 fuzz cases differ (machine#594). Deduplicating traversal instances by (State, AnnotationIndex) is unsound in general form. FST-side; no FST work without the owner.

### fst-two-pass-traversal
- **Status:** rejected: arc checks down only 1.6% for 2.3x traversal instances (machine#596). Two-pass nondeterministic traversal.

### partial-aware-final-template-refusal
- **Status:** landed (#1155, part of #1036). In a stratum whose only partial rules cannot be undone from a word's part of speech, analysis keeps refusing a final template after an ordinary rule, as synthesis does. The reach set of partial rules is computed once per parser (`partial_rule_pos_reach`); `EngineSwitches.search.final_template_pruning` turns it off.
- **Result:** Mbugwe 1,500 words 2,925.6M to 842.9M work (0.29x), the 6 words main memory-capped finish with the readings an uncapped run gives, every other word identical in readings and order; eight other grammars unchanged to the step (Amharic 727 steps fewer). Fixtures: `final-template-partial-pos-reachable`, `-unreachable`, `-colliding-templates` (fieldworks-parser-conformance 1992177). Windows instruction-compare (parse, same filtered word list both sides, 0 status/signature differences): Mbugwe 0.1893 of base instructions over 1637 words (8 excluded: 5 base memory-capped, 1 manual, 2 unsegmentable); Amharic 0.9966 over 669 words (neutral).
- **Assumed:** HermitCrab's analysis is complete per template (the premise the check already uses when no rule is partial). Upstream: the grammar-wide switch-off is reported on sillsdev/machine#643.

### final-template-prune
- **Status:** rejected: 0 prunes on three real grammars (machine#590). Final-template interleaving prune with a grammar-wide partiality guard.

### lexical-reachability-splits
- **Status:** rejected: ceiling about 2% of clones and 9% of traversals (machine#585).

### expand-alternatives-memo
- **Status:** rejected: word clones unchanged at 4,747,013 (machine#584).

### rule-reachability-prune
- **Status:** landed (PR #2045, merged 2026-12-31).
- **Mechanism:** `RuleReachabilityGate` drops an affix or compounding rule whose required features or non-head stems no reachable root or rule can supply.
- **Issues:** PanGloss #1842, #2045. Work steps -67.0% on the benchmark fixture (from the PR).

### far-side-env-merge
- **Status:** landed (PR #2063, merged 2026-12-31).
- **Mechanism:** at load, adjacent far-side synthesis passes of one affix allomorph that differ only in non-overlapping environments become one pass.
- **Issues:** PanGloss #1536, #2063. Corpus cost not measured.

### bare-compound-prefix-bitmask
- **Status:** landed (PR #2086, merged 2026-12-31).
- **Mechanism:** bare left-edge compounding rules share one 64-predicate trie walk per shape, and `AffixedMemo::ends` is keyed by non-head spec.
- **Issues:** PanGloss #1878, #2086. Corpus cost not measured.

### screen-coreach-and-warm-cache
- **Status:** landed (PR #2092, merged 2026-12-31).
- **Mechanism:** plain screens use `add_coreach` backward reach, and a warm `.pgsr` hit skips decoding `.pgcl`.
- **Issues:** PanGloss #1847, #1557, #2092. Not measured here.

### affix-edge-refusal
- **Status:** landed (PR #1891, merged 2026-12-29; #1842 closed).
- **Blowup:** each affix rule that cannot match a shape's edge was still attempted: charged, looked up in the shape graph, and given its own copy of the matcher segments. The per-grammar edge index decides few of these once a phonological rule widens edge features or leaves optional segments.
- **Mechanism:** at rule dispatch, in this order: the edge index, the syntactic gates, then the existing edge predicate on each allomorph, over segments built once for the dispatch set and handed to the attempt. The gates and each edge test run once. Off for tree traces and with `edge_index` off.
- **Parity:** the predicate, segments and shape are those the attempt itself would use, so a refused rule could produce nothing.
- **Rejected:** testing the edges before the syntactic gates cost isl +5.5% instructions, since most affix attempts there fail the gates.
- **Memo/cache?** no; the segments are dropped with the dispatch set.
- **Next:** the dead-affix step by letters. C# needs no port: `AnalysisAffixProcessRule.Apply` already tests each allomorph's edges before it builds or matches anything.

### edge-segment-prefilter
- **Status:** rejected: 0 work steps saved, time only (machine#564). (survey)

### root-substring-prune
- **Status:** rejected: +7.7% total work on one grammar (Sena; machine PR #572, closed unmerged; machine#601). Do not port it as ported. PanGloss #23 is still open (a port of #572 that depends on #24 and #66) and should be closed or rewritten as the gated variant; that is a lead decision. Machine#562 proposes a restoration-flag-gated variant, unmeasured here.
- **Blowup:** analysis candidates that can no longer contain a root as a contiguous run keep being unapplied through further rules, multiplying with optional template slots and free-fluctuating allomorphs. **Mechanism:** a root-trie feasibility prefilter (dynamic cousin of an Aho-Corasick prefilter): drop a rule output with no root substring when nothing can restore stem material (per-stratum flag from grammar facts). **Where:** the stratum rule-output sites in `rust/crates/pg-rules/src/stratum.rs` (`run_mrule_cascade`, `apply_mrules`) probing the per-word root trie (`docs/research/pg-parse-root-trie-design-notes.md`).
- **Evidence:** machine#572's own census: Sena -17.29% events and an early-lexicon fixture -67.72%, but unification calls +9% (probes); the total-work measurement is the one that decided. **Parity:** identical parses reported by the machine PR. **Memo/cache?** no beyond the root trie. **Prior art:** Aho and Corasick 1975. **Next:** none; read #601 and #103 before any new variant, and propose only a gated variant with a new total-work measurement.

### optional-run-enumeration
- **Status:** open on the Machine side (machine#635); the Rust side already collapses interchangeable optional runs to one canonical tiling per run (`rust/crates/pg-rules/src/morph/optional_runs.rs`, `Transduce::interchangeable_runs` in `rust/crates/pg-fst/src/traverse.rs`; proof in `docs/divergences/130-optional-run-canonical-tilings.md`) and has a feasibility prune under an end anchor (acyclic automata only; `rust/crates/pg-fst/tests/feasibility_prune.rs`). **Blowup:** deletion-rule unapplication restores deleted segments as optional nodes (2, 6, 14, 30 per run); affix-process matching enumerates every choice with no feasibility check or merging of equivalents. Hundreds of times the work for a handful of distinct outputs. **Parity:** efficiency only. **Remaining evidence (2026-11-27):** on one heavy Bantu word a one-segment suffix rule still makes 1.26M attempts, 1.09M of them `not_applied`, over 1,297 optional segment sequences; see also deletion-reinsertion (the upstream cause of the optional nodes) and co-accessibility-table-for-cyclic-patterns (cyclic patterns get no prune). It is also the sound alternative for the deletion-reinsertion blowup: share the tilings of an optional run inside one match and keep every output, with an estimated ceiling of 68% to 75% of work on one production grammar (estimate, not measured; it is the figure the rejected prune measured). **Next:** the measured Machine port waits on #635.

### copy-agreement-empty-copy
- **Status:** landed upstream (machine#645, which closed machine#634). Before it: The copy-agreement prune keeps matches with an empty copy, so every word gets a spurious whole-word candidate and the search reruns; parses unchanged. The Rust side refuses empty copies and aligns copies with a DP (`copy_agreement_refuses_match`, `copies_can_align` in `rust/crates/pg-rules/src/morph.rs`; `docs/divergences/049-copy-agreement-prune.md`). Remaining: all n-1 splits of `X => X X` are enumerated before the check (quadratic in word length): idea online-copy-length-guard. **Next:** Machine fix.

### share-frozen-shapes
- **Status:** open (machine#593, related #592). `Word.CloneForEngine` shares a frozen Shape; clone 36% to 9% of a heavy profile, peak memory 11 GB to 6 GB (survey). **Memo/cache?** no, but retained shared state: check with the owner before a port.

### share-frozen-featstructs
- **Status:** open (machine#595; micro-variants #587, #588, #589 have no isolated measurement). About 15% of a heavy Sena profile, never isolated (survey).

### stratum-streaming
- **Status:** open (machine#639). Every stratum's words stay alive until synthesis; per-word memory grows with distinct states. Bound is alternatives, not bytes.

### alternatives-as-diffs
- **Status:** open (machine#640). Folded equivalent analyses are stored as whole Words; store differences instead.

### required-slot-lookahead-costs
- **Status:** landed (#1934, merged 2026-12-29; C1 interned required-slot summaries and call-local bitmask lookahead for #1884). Earlier: 2026-12-21 measured (ceiling only; machine#598). On 80 random tam words the look-ahead takes 17% of parse instructions with what it calls (callgrind on Linux, provisional): 1.7 million work units over 1,423 shape reads, and each live template at a trie node tests its own slots on the same shape. Four earlier review points (repeated shape scans on the unordered path, narrowing, shadow diagnostics) to measure in steps. PanGloss #65 landed the port; #66 tracks remaining follow-ups, and [required-slots-past-impure](#required-slots-past-impure) extends the look-ahead past impure slots.

### shared-template-slot-batches
- **Status:** open, port waits (machine#546 is merged; #566 and PanGloss #66 open). Share trailing analysis slot batches across templates, with per-template look-ahead. Depends on machine#575. The shared slot walk exists (`shared_slot_battery` and `walk_slot_trie` in `rust/crates/pg-rules/src/stratum.rs`); the per-template look-ahead on it is not ported, and whether the existing code is the whole port is unverified. Heavy-word evidence (2026-11-27): a family of six slot rules each with 100,266 attempts and identical counts on one heavy Bantu word; the 17th-slot case is real ambiguity (deep-template-optional-slot).

### restriction-driven-pruning
- **Status:** parked (PanGloss #90, comment of 2026-11-03). Environment and class restrictions on affixes and clitics filter results but do not reduce parse work; two items cost far more parse work than their coverage gain. **Parity:** must keep identical parses. **Next:** find a restriction-indexed prefilter and test against C#.

### ordered-matches-rescan
- **Status:** open (PanGloss #15). `OrderedMatches` rescans from the start for each next candidate, k traversals for the k-th. Not a C# issue (divergence 106 introduced it).

### template-clone-deferral
- **Status:** open (machine#586). 1.054x wall-clock, not a step count.

### fst-flat-registers
- **Status:** open (machine#591). `CreateInstanceMDArray` 11.5% to 0.2% of profile, wall-clock only. FST-side.

### tracing-keeps-merging
- **Status:** open (machine#565). Keep equivalent-analysis merging on while tracing, so traced and untraced runs agree.

### emission-lexical-cull
- **Status:** open (machine#512). Cull analysis candidates at emission by stratum and shape lexical lookup; memory on truncation-heavy grammars.

### measurement-noise
- **Status:** open (PanGloss #260). Not an idea: instruction counts of one binary spread about 0.6% per round on Windows, so wins under about 1% need the control and repeats (`land-an-optimization/sweep.md`, "Verdicts").

### null-derivation-hypotheses
- **Status:** measured (2026-11-27), exposure zero, folded into machine#653 (2026-11-27). 1.87x reproduces on a controlled edit (55.30M to 103.20M work on the 24 heaviest words, all 24 byte-exact; 1.65x on a 593-word sample, where 6 words gain a real reading). Attribution: 31 noun inflectional rules carry +43.27M of the +47.23M added (92%); the battery of derivational rules that never fire adds +2.4M and the null rule itself 1.58M. The gate already runs before the match in both engines, and no static prune is sound (a non-final noun template may precede the derivation). The only exact lever is a root-reachability look-ahead, ceiling about 1.08x (estimated, sketch only). Exposure: no real grammar has a null derivational affix (0 of 6 FieldWorks projects, 0 of 5 XML grammars, 0 of 16 calibration grammars). No code planned.
- **Blowup:** a null (empty-form) derivational affix, the standard way FieldWorks writes a zero derivation, always unapplies, so every shape of a verb is duplicated as a noun hypothesis that re-runs the whole derivational battery: the same family as machine#653 (same rule, same shape, different parent path).
- **Measured (release 0.35.0, Tamil base grammar, 24 heaviest words, base 55.30M work):** a null noun-to-verb suffix 103.2M (1.87x); a null verb-to-noun 1.014x; a null noun-to-adjective 1.007x. Attempts of the always-failing derivational rules rise from 1,860 to 7,460 each (4x) with no new uses; noun roots appear as root candidates. The affix form must be a true null (an empty or "0" form is dropped or taken literally, so those runs are not null affixes).
- **Mechanism:** (a) check required category and features before the pattern match; (b) share work across hypotheses that differ only in category or features (machine#653 scope).
- **Where:** `pg-rules/src/morph.rs` (affix analysis), `pg-rules/src/stratum.rs` (the morphological rule cascade). C#: `AnalysisAffixProcessRule.Apply`.
- **Gain:** measured ceiling 1.87x on verbal words for this construct; (a) and (b) recover part of it. **Parity:** same in C#; both fixes keep results if the gate reads only what the match would have rejected on. **Memo/cache?** (a) no; (b) yes if it spans rules, needs approval.
- **Prior art:** none external. **Issues:** machine#653, #635, PanGloss #66. **Next:** none in PanGloss; the finding is in machine#653. Reopen if a real grammar with a null derivational affix appears.

### env-split-allomorph-fanout
- **Status:** measured 2026-11-27; rejected: 0.6% to 2.2% collapse ceiling on three grammars (controlled edit), because packable groups are rare in real grammars (mean 1.00 to 1.02 per analysis pattern, max 3). Collapse ceilings by controlled edit: 0.6% to 2.2% on three grammars (Tamil 1.6% to 2.2%, Sena 0.7%, an ordinary Mbugwe word set 0.6%) and 6.8% on one grammar with 7 authored duplicate subrule pairs; about 8% analysis-only on one heavy Mbugwe word. The x2 and x4 edit below does not occur in real grammars, and the parity cost is high (lazy fold-sink expansion, arrival counting). Only worth reopening for a grammar with authored duplicate subrules.
- **Blowup:** one source allomorph with N environments is loaded as N HermitCrab allomorphs (one per (MSA, environment) pass; `pg-grammar/src/compile/affixes.rs`). The left environment is part of the input pattern, so each copy is matched in full, although environments are checked only at synthesis.
- **Measured (release 0.35.0, Tamil base grammar, 24 heaviest words, 55.3M):** every suffix allomorph's environments repeated x2 / x4 (identical): 1.83x / 3.55x. One extra mutually exclusive never-matching environment on all of them: x2 1.69x, x4 3.08x. One affix at a time (101 suffix entries, one extra environment each): median +0.4%, max +4.0% (a verbal suffix with 8 allomorphs), none over 5%. Identical environments are not merged. A third MSA on a stem entry adds +0.3% to words using that stem, so N MSAs are cheap.
- **Mechanism (idea):** while building one rule's row, group allomorphs with identical analysis patterns (compiled `(fst, lhs)` plus `rhs`); transduce and generate once per group and emit one Word per member, differing only in the allomorph id. Common-subexpression sharing inside one rule application, discarded afterwards. Merging identical passes at load would change duplicate-analysis counts (parity risk low to medium), so share the match, not the pass.
- **Where:** `pg-rules/src/morph.rs` (`ana_affix_cached` loop, allomorph match builder), `pg-rules/src/cache.rs`, `pg-grammar/src/load.rs`. C#: `AnalysisAffixProcessRule.Apply`, per-allomorph loop; `HCLoader` for the split.
- **Gain:** estimate: up to Nx on the match cost for N-way environment splits; per construct small (median +0.4%). Census first. **Parity:** none expected (output = f(shape, lhs, rhs) plus the carried allomorph id; `push_remove_duplicates` scope stays per allomorph; check order). **Memo/cache?** no, while confined to one loop iteration; widening across rules makes it a memo.
- **Prior art:** common-subexpression elimination; Cox's merging of identical NFA branches (https://research.swtch.com/regexp2). **Issues:** none yet. **Next:** none (the census ran: mean group size 1.00 to 1.02, below the 1.1 kill line).

### deep-template-optional-slot
- **Status:** rejected: 1.6x to 3.3x per word is real ambiguity, no fix (`pangloss batch` on cal-deep-template-16). Measured on the `cal-deep-template-16` calibration grammar: a 17th optional slot reusing slot 16's six syllables costs 1.6x to 3.3x per word (2,410 to 4,019; 22,260 to 73,060; 203,340 to 589,848 work steps), genuine extra readings; a 17th slot with one rule costs 1.0x to 1.1x on 5 of 6 words. Nothing beyond the open look-ahead and slot-batch work (PanGloss #66, machine#598) applies.

### online-copy-length-guard
- **Status:** idea.
- **Blowup:** reduplication `X => X X` with `X` zero-or-more: the traversal reaches all n-1 split points (each with its own registers, so the visited set cannot merge them) and the equal-length test runs only after acceptance. Quadratic in word length.
- **Mechanism:** a registered-automaton constraint (finite registers give bounded copying). For a repeated unmodified part on a shape with no optional node, the second copy must have exactly the first copy's length: guard the arc that opens the second copy so splits that `copies_can_align` would refuse on length are never explored.
- **Where:** `pg-fst/src/traverse.rs` (the guard argument of `advance`, beside prune A), plan built in `pg-rules/src/morph.rs` next to `optional_runs::plan`, enabled only when no node is optional and the part is unmodified. C#: `AnalysisMorphologicalTransform.HasDisagreeingCopies` plus the traversal.
- **Gain:** estimate: quadratic to linear per reduplication allomorph per shape; measure `work_steps` on the toy reduplication grammars and the 4,279-word Cebuano sample used for divergence 049.
- **Parity:** removes only matches `copy_agreement_refuses_match` already refuses, so PanGloss results are unchanged; shapes with optional nodes keep the current path. **Memo/cache?** no.
- **Prior art:** Cohen-Sygal and Wintner 2006, finite-state registered automata (https://aclanthology.org/J06-1004/): registers give bounded copy. **Issues:** PanGloss #235, machine#634. **Next:** a fuzz test like `pg-fst/tests/feasibility_prune.rs`, guarded against unguarded match sets, on random copy patterns.

### co-accessibility-table-for-cyclic-patterns
- **Status:** idea (low to moderate gain; census first). Sharpened 2026-11-27 by [affix-acceptance-prefilter](#affix-acceptance-prefilter): a register-free live-state pass is argued to be an exact emptiness test, so the backward table below is the heavier alternative.
- **Blowup:** prune A (feasibility under an end anchor) is disabled for cyclic automata, so dead instances wander to the end of the input, each with distinct registers.
- **Mechanism:** one backward pass per (allomorph, shape): a bitset `can_finish[state][pos]` of O(states x n) bits from the accepting states under the end anchor; the forward traversal refuses any instance whose (state, pos) is not co-accessible (meet-in-the-middle: cheap backward reachability, output-sensitive forward enumeration). A per-call scratch table, freed on return.
- **Where:** `pg-fst/src/traverse.rs` (extends the `max_hops` guard; table built per transduction in `all_matches`). C#: `Fst.Transduce`, `TraversalMethodBase.Advance`.
- **Gain:** estimate, low to moderate: a different two-pass design cut arc checks only 1.6% (machine#596) because most live instances are not dead. Gain concentrates on `X+`-heavy reduplication and long optional runs. **Parity:** refuses only instances with no accepting continuation; guards depending on registers or alpha variables must be treated as satisfiable in the backward pass (over-approximate). **Memo/cache?** no.
- **Prior art:** Cox, Pike VM and Thompson simulation (https://research.swtch.com/regexp2); Davis, Servant and Lee 2021, selective memoisation (https://www3.cs.stonybrook.edu/~dongyoon/papers/SP-21-Memoization.pdf). **Issues:** machine#596 (closed, different design), divergence 130. **Next:** count instances that never reach acceptance on the heavy Tamil and Mbugwe grammars; proceed only if over 30%.

### template-slot-dominance-rows
- **Status:** idea (needs owner approval).
- **Blowup:** k optional template slots give 2^k slot subsets; paths that reach the same (template, slot index, shape, syntactic features, rule counts) are interchangeable for the rest of the walk.
- **Mechanism:** extend the shape graph from (rule, shape) rows to (template, next slot, shape) rows, folding equal-key slot-walk states into one walk (Johnson-style tabling of the walk): 2^k subsets become at most k x distinct shapes.
- **Where:** `pg-rules/src/shape_graph.rs` (new row kind), `pg-rules/src/stratum.rs` (`template_unapply_slots`, `walk_slot_trie`). C#: `AnalysisAffixTemplateRule`.
- **Gain:** estimate, grammar dependent (Amharic and Sena slot grammars); the rule-level rows already remove the matching cost, so the residual is path bookkeeping and per-path Word clones. **Parity:** high care: the key must include every per-path field the walk reads (trail, rule counts, template state, syntactic features), and the multiset of final Words, duplicates and order must be replayed.
- **Memo/cache?** yes: a new row kind inside the approved per-word graph; ask the owner.
- **Prior art:** Johnson 1995, memoization in top-down parsing (not re-read); Aycock and Horspool 2002, practical Earley parsing (https://webhome.cs.uvic.ca/~nigelh/Publications/PracticalEarleyParsing.pdf). **Issues:** PanGloss #495, machine#653. **Next:** a census of repeated (template, slot, shape, key) tuples per word on Mbugwe and Sena; proceed only if repeats exceed 2x.

### unread-register-projection
- **Status:** idea (speculative).
- **Blowup:** the visited key includes every capture register, so threads differing only in a register nothing reads never merge; machine#594 found 99.7% of collapsible pushes had differing registers.
- **Mechanism:** register liveness (tagged-NFA work): drop registers of parts no reader (`generate_shape`, `copy_agreement_refuses_match`) consults from the key and the commands. Truncating allomorphs (parts deleted by the rule) are the case. Restrict to registers whose group start and end are both unread.
- **Where:** `pg-fst/src/traverse.rs` (key and `Seen`), `pg-rules/src/morph.rs` (`build_analysis_lhs`).
- **Gain:** estimate, small to moderate, only for rules with discarded parts; a census of key collisions with dead registers masked is the measurement. **Parity:** unsound if a dropped register is a boundary shared with a read neighbour; `push_remove_duplicates` already dedups equal outputs but which duplicate survives could change order, so check order. **Memo/cache?** no.
- **Prior art:** Laurikari 2000 (tagged NFA); Trofimovich (https://arxiv.org/abs/2206.01398); machine#594/#596 for why the key cannot drop read registers. **Issues:** none yet. **Next:** an offline script over a traversal trace that masks unread registers and counts merges.

### one-build-identity
- **Status:** idea 2026-11-27; rejected: 0.2% to 0.3% of instructions self and 1.3% to 2.5% inclusive (callgrind, three grammars). Callgrind on the v0.35.0 binary shows `WordKey::of` at 0.2% to 0.3% of instructions self and key hashing at 1.3% to 2.5% inclusive on three grammars (below the top 150 symbols on one), so removing two of three builds per edge is worth under about 1%, inside the 0.6% per-round instruction noise. The 10% to 30% estimate below is refuted for these grammars.
- **Blowup:** a constant factor on every cascade edge: three `WordKey` builds per result (input key, result key, the key passed to `acc.add`), each cloning Shape, two feature structures, the morph vector and a trail view; plus an `AnalysisStateKey` clone per fold.
- **Mechanism:** hash-cons identity once per Word: a lazily set exact handle (interned shape id, feature-structure ids, morph-vector id, trail handle) computed once and reused; compare ids, fall back to field compare only on a hash match (the pattern already in `fold`). Per-word intern tables, like #249.
- **Where:** `pg-rules/src/word.rs` (`WordKey`, `dedup_key`), `pg-rules/src/cascade.rs` (the key calls in `combination_rec`, `linear_rec`, `permutation_rec`), `pg-rules/src/analysis_state_key.rs`, `pg-rules/src/word_set.rs`, `pg-rules/src/shared_values.rs`. C#: `Word.ValueEquals`, `AnalysisStateKey`.
- **Gain:** estimate: key construction made each step about 3x dearer in the removed memo on Aweti (`docs/research/memo-is-a-net-cost.md`), so saving two of three key builds plus the state-key clone is plausibly 10% to 30% of cascade time on blow-up words. Confirm with instruction-compare and a per-call counter.
- **Parity:** none if equality stays exact (ids only accelerate); first-seen order unchanged. **Memo/cache?** no new memo (a per-word interner of the kind #249 has); policy rank 1 or 3, but name it to the owner.
- **Prior art:** Filliatre and Conchon, type-safe modular hash-consing (ML Workshop 2006, cited from memory); Bryant 1986, the unique table (https://apps.dtic.mil/sti/pdfs/ADA470446.pdf). **Issues:** none yet. **Next:** none; the profile killed it. Do not re-propose without a profile showing key work above about 5% of instructions.

### phonological-analysis-rows
- **Status:** idea (needs owner approval).
- **Blowup:** `analyze` re-runs every reversed phonological rule on its input shape for each incoming canonical; canonicals from the previous stratum that share a shape but differ in trail or features each pay it.
- **Mechanism:** rows keyed (phonological rule id, shape node) holding the ordered outputs of `rewrite::analyze_*` and `metathesis::analyze_*`, which read only the shape (the argument that justifies the morphological-rule rows). First arrival computes, later arrivals read, charged like a graph row (never above recompute cost).
- **Where:** `pg-rules/src/stratum.rs` (the phonological rule loop in `analyze`), `pg-rules/src/shape_graph.rs`, `pg-rules/src/rewrite.rs`, `pg-rules/src/metathesis.rs`. C#: `AnalysisStratumRule.Apply` phonological loop.
- **Gain:** unknown; zero when each stratum receives few same-shape inputs. Census: `analyze` inputs against distinct (stratum, shape) per word; `pg-rules/src/branch_census.rs` is the template. **Parity:** low (only the first result is used, the rule is a function of shape); trace events must be replayed; capped partial runs must not store rows.
- **Memo/cache?** yes: extends the approved shape graph, which `CLAUDE.md` approves for affix and realizational rules only. **Prior art:** Kaplan and Kay 1994, rules as functions of the input string (https://aclanthology.org/J94-3001/). **Issues:** none yet (relates #481). **Next:** the census on the Tamil, Swahili and Cebuano samples; build only if distinct shapes are under 50% of inputs.

### synthesis-input-dedup
- **Status:** idea (measurement first).
- **Blowup:** `docs/research/alt-yield.md`: on a completing control word 370 expanded alternatives collapse to 6 distinct identities (98.4%); each is synthesised forward and then dropped by the match dedup.
- **Mechanism:** group expanded candidates by an exact synthesis-input key (root allomorph, ordered trail, syntactic features and every field `synthesize_*` reads), synthesise one per class and multiply the outcome. Use the exact key, not a commutation guess.
- **Where:** `pg-parse/src/morpher.rs` (the two `expand_alternatives` loops), `pg-rules/src/stratum.rs` (`synthesize_stratum*`), `pg-rules/src/word.rs`. C#: `Morpher.Synthesize` loop.
- **Gain:** estimate: up to the collapse ratio of synthesis time on completing words, but only for classes with identical inputs; if expanded alternatives are already exact-key distinct (the push-time prune ensures it for `WordKey` plus syntactic features) the gain is near zero. **Parity:** low with an exact key; synthesis order, trace, counters and work units change; duplicate counts need the class multiplicity carried through.
- **Memo/cache?** borderline (a per-word table of synthesis outcomes by key); treat as needing owner approval. **Prior art:** Oepen and Carroll 2000 (unpack once per equivalence class). **Issues:** none yet. **Next:** extend `HC_ALT_YIELD` to count distinct exact synthesis-input keys among expanded candidates; stop if distinct is about equal to expanded. At variant level the idea is dead on the heavy Bantu grammar: see [synthesis-whole-variant-dedup](#synthesis-whole-variant-dedup). 2026-12-14: on the `stems` guess path the duplication is across inflection classes, not alternatives (720 words produced for 95 distinct, 7.6x, PanGloss #1271); [one-pass-wildcard-synthesis](#one-pass-wildcard-synthesis) removes that without a keyed table.

### compounding-rows-with-filter-key
- **Status:** idea (needs owner approval).
- **Blowup:** the shape graph skips compounding because its match also reads the non-head root filter, so compound grammars keep the machine#653 repeat.
- **Mechanism:** add the filter's identity (an interned id of the root-filter state) to the row key, so a row is valid for one (rule, shape, filter) triple.
- **Where:** `pg-rules/src/shape_graph.rs` (`RowKey`, `consult`), `pg-rules/src/morph.rs` (`analyze_cached_with_root_filter_traced`, `ana_compound`), `pg-rules/src/stratum.rs` (the compounding arm). C#: `AnalysisCompoundingRule.Apply`.
- **Gain:** estimate; only compound-heavy grammars, and only if the filter takes few distinct values per word. **Parity:** medium: the filter must be a pure value, and non-head lookups must not be skipped in a way that changes root-search cache statistics or work charges.
- **Memo/cache?** yes (extends the approved graph). **Prior art:** the local shape graph only. **Issues:** none yet. **Next:** a census of compounding applications against distinct (rule, shape, filter) on the compounding fixtures.

### static-commutation-sleep-sets
- **Status:** idea 2026-11-27; rejected: 1.0x to 1.1x estimated (19 of 22 free rules on one edge; rule census). Of 22 free rules in the heavy Bantu stratum 19 are prefixes and 2 are suffixes, same-edge pairs never commute, and at most 38 of 231 pairs are candidates at all; estimated gain 1.0x to 1.1x. The dynamic diamond variant is subsumed by the shape graph, which already computes both orders.
- **Blowup:** sequence-order multiplicity in `combination_rec` when rules i and j act on disjoint parts of the shape.
- **Mechanism:** compute from the grammar, once, pairs of unapplication rules that provably commute (for example a prefix-only and a suffix-only rule with disjoint feature reads and writes and no shared count gate). After exploring i then j, put i in the sleep set when exploring j then i. Because trail order is in `WordKey`, the skipped order's outputs must still be emitted by permuting the trail of the explored order, never dropped.
- **Where:** `pg-rules/src/cascade.rs` (`combination_rec`, `permutation_rec`), a grammar pass beside the rule-cache build in `pg-rules/src/cache.rs`. C#: `CombinationRuleCascade.ApplyRules`.
- **Gain:** estimate: removes the match and gate work of the swapped order but not its emitted words; smaller than state-tabled-continuations. **Parity:** high: a missed read dependency (feature, MPR, stem name, rule counts, template state) changes outputs; the independence test is where machine#594-style bugs would hide.
- **Memo/cache?** no table if done statically (a precomputed relation); the emission-by-permutation part is the graft of state-tabled-continuations. **Prior art:** Godefroid 1996, sleep sets (cited from memory); Flanagan and Godefroid, DPOR, POPL 2005 (https://www.cs.columbia.edu/~junfeng/17sp-e6121/papers/dpor.pdf), the better fit because dependence here depends on the shape. **Issues:** none yet. **Next:** none; killed by the commutation count.

### synthesis-rewrite-preparation-hoist
- **Status:** parked (2026-11-27 in progress; PR #566 since closed unmerged; PanGloss #535). Provisional measurements of the first (keyed) version: output identical to the byte on ten grammar lists including capped runs, work columns included; callgrind total instructions on a small list, one heavy Bantu grammar 1,728,600,419 to 1,500,189,288 (-13.2%), one Tamil grammar -0.08%, Sena -0.03% (Linux, small lists, provisional). Windows instruction compare and the all-grammars sweep are owed. Callgrind on one heavy Bantu grammar: `synthesize_sites` is 26.5% of all instructions over 10,540 calls, of which 1,012 reach a site; about 15% of instructions is preparation that does not depend on the candidate.
- **Blowup it targets:** the synthesis site scan rebuilds, on every call and before any site is known, the segment vector of the shape, the rewrite view, the lane tables, the subrule preparation and the binding resolution (about 13 allocations per call for the segment vector alone).
- **Mechanism:** compute that preparation once per synthesis input and reuse it across the candidate sites. Work steps are unchanged by construction, so identity is checkable to the byte including the work columns.
- **Where in PanGloss:** `rust/crates/pg-rules/src/rewrite.rs` (`synthesize_sites`, `apply_synthesis_site`). In C#: matching works directly on the shape, so no Machine issue is expected.
- **Expected gain:** measured share of instructions that is candidate-independent preparation, about 15% on mid-weight words; the achieved gain is the before and after instruction count of the PR (not yet measured).
- **Parity risk:** none expected: same work steps and same outputs by construction; byte identity and conformance are the gate.
- **Memo/cache?** no, by design: the keyless design is a value the stratum rule loop passes from one rule call to the next (one slot, valid by control flow, reset when a rule applies, dropped at stratum end), not a cache keyed on the shape. Whether the owner counts it as a memo is the coordinator's call. The keyless build is not measured; the numbers below are for the keyed first version and are provisional.
- **Prior art:** loop-invariant code motion. **Issues:** sillsdev/PanGloss#535, PR #566. **Next step:** byte identity plus callgrind before and after on the heavy grammar, then the Windows verdict.

### allocator-share
- **Status:** in-progress (PanGloss #548; owner approved resuming 2026-12-03). S3 (#791) and S2a (#797) are merged. Linux callgrind numbers (Windows counters pending, so no speed claim; 60 uniform words per corpus, parse only): S3 swh -4.4%, tam -2.6%, sme -5.4%; S2a swh -1.2%, tam -5.1%, sme -2.4% of parse instructions. Retune-parser-work after both landed (2026-12-03, callgrind, 40 words): KEEP 200 / 1.25 / 0 / 150, recorded in `docs/design/parse-cost.md`. Still pending before any speed claim: the Windows instruction-compare. Allocator share measured on main (inclusive malloc, free, realloc, calloc): swh 19.8%, tam 20.5%, sme 10.1%; the largest remaining sites are `writable` (register-block copy on write, tam 3.2%), `segs_of` per-segment lane rows (swh 1.4%, tam 2.4%) and the visited set. S1 and S4 measured under 1% on swh and tam and are dropped for now.
- **Blowup it targets:** a constant factor: allocator instructions (malloc, free, realloc self) are 29.3% (377.4M of 1,288.3M), 22.0% (129.9M of 589.5M) and 10.6% (79.0M of 743.8M) of parse instructions on a heavy Bantu grammar, a second Bantu grammar and a Dravidian grammar (callgrind on v0.35.0, small word lists of 4 to 6 words, grammar load excluded), plus 44M, 17M and 7M instructions of memcpy from growth. Mallocs per parse: 2.03M, 0.85M, 0.35M.
- **Mechanism:** short-lived lane rows built by `to_vec()` plus `push` (which reallocates) and `Vec::new()` growth; refcounted FST register blocks copied on write; a fresh hash set and vectors per FST start position; shapes built before a filter that discards them. Each cut is a separate scratch-reuse, capacity or borrow change; none is a memo, cache or retained table.
- **Where in PanGloss and expected gain** (estimated parse-instruction gain per slice; the slice files are disjoint):
  - S1 literal unify without allocation (`pg-parse/src/surface.rs`, `pg-grammar-model` membership and chardef lanes): Mbugwe -6.3%, others under 0.2%; easy.
  - S3 `pg-rules/src/morph.rs` output-node and shape building: Sena -8.5% to -10%, Mbugwe -2% to -2.7%, Tamil -1.3%; medium.
  - S2a `pg-fst/src/traverse.rs` per-run scratch reuse: -1.7% to -2.0% on all three; medium.
  - S4 `pg-parse/src/root_trie.rs` search scratch: Sena -1.4%, others about -0.1%; easy.
  - S2b `traverse.rs` per-traversal register arena (on top of S2a): Tamil -4%, Sena -3%, Mbugwe -1%; hard. It is the Rust counterpart of [fst-flat-registers](#fst-flat-registers) (machine#591).
  - S5 residual in `pg-rules/src/rewrite.rs`, only after #535: Mbugwe -1% to -2%, re-measure first.
  - Sum S1 to S4 plus S2b (estimate): Mbugwe 11% to 12%, Sena 15% to 17%, Tamil about 7% of parse instructions. Related: [segment-bundle-interning](#segment-bundle-interning), [match-before-copy](#match-before-copy).
- **Mimalloc as the global allocator (owner decision 2026-12-03, PROVISIONAL Linux numbers):** `pg-cli` installs `mimalloc` 0.1.52 as the `pangloss` binary's global allocator (`OomExit<CountingAllocator<MiMalloc>>`, not on wasm32). Callgrind, `batch --threads 1`, 100 words: swh -15.4%, tam -12.9%, sme -13.9% instructions. Sweep identity: 11 lists byte-identical at `--threads=1` and default threads. Each worker thread has its own heap (fewer threads, less memory): tam peak RSS 38 to 63 MiB at the default thread count (40 to 112 MiB at 8 threads on 2000 words), sme 308 to 304 MiB. Windows reading pending. The preloaded-allocator line below is superseded.
- **Global options (measured):** a preloaded alternative allocator (jemalloc by `LD_PRELOAD`) gives -3.1% (Mbugwe), -6.7% (Sena), -5.2% (Tamil) of parse instructions with identical output; deferred (the Windows gain is unknown and the host library owns its allocator, a host decision); it removes allocator cost per call and leaves the calls, so it is not a substitute for S1 to S3. A per-word bump arena as a global is rejected: shapes outlive the step that builds them, lane rows are better removed than moved, and a word-scope arena would hold memory to the end of the word and raise peak bytes. Its one sound part is the register arena of S2b.
- **Parity risk:** none: analyses, statuses and work columns are byte-identical by construction; no `consume()` moves; the memory charge numbers do not move. Every slice moves the cost column: retune after landing. Allocation cuts are Rust-only (C# allocates differently), so no Machine issue; each PR says so under step 1.
- **Memo/cache?** no. **Prior art:** PanGloss #232, #244, #249, #243, #284, #286 (landed earlier); machine#591.
- **Issues:** sillsdev/PanGloss#548 (excludes #535). **Next step:** (S3 first needs the #437 compound fix to land: one of its cuts is in the compound-split function both edit, and that cut skips work conditionally, so it needs an independent review) land S1, S3 and S2a with the instruction-compare gate and the conformance run; then S4 and S2b; re-measure the preloaded allocator after S3.

### synthesis-of-dying-variants
- **Status:** measured (2026-11-27). Split into four design rows: [recorded-allomorph-replay](#recorded-allomorph-replay) (in-progress, PanGloss #550), [synthesis-template-walk-index](#synthesis-template-walk-index), [pending-rule-once-per-word](#pending-rule-once-per-word) (both measured) and [synthesis-prefix-table](#synthesis-prefix-table) (idea, owner decision). Ruled-out designs are rows of their own: [synthesis-trail-replay-of-syntactic-state](#synthesis-trail-replay-of-syntactic-state), [synthesis-whole-variant-dedup](#synthesis-whole-variant-dedup), [synthesis-length-bound](#synthesis-length-bound), [allomorph-validity-before-phonology](#allomorph-validity-before-phonology), [synthesis-factored-alternative-product](#synthesis-factored-alternative-product).
- **Blowup it targets:** the analysis search hands synthesis every order variant of every root hit: 592,128 analysis nodes, 31,733 canonical analyses, 147,053 alternatives and 191,716 variants for 2 readings on the heaviest word (99.9% of synthesis work is on variants that die; the product is materialised before any pruning). Synthesis is 53% to 80% of parse instructions on mid-weight words of that grammar. Measured death census on two heavy words: 81.6% (9,896 of 12,127) and at least 75% (3,686 of 4,914) of variants die on the first re-applied rule because the allomorph analysis recorded fails its MPR gate; only 5.1% and 5.9% reach phonology. On other grammars synthesis is 0% to 2.5% of work (Sena) and 0.1% to 0.7% (Tamil): no gain and no loss there.
- **Mechanism:** see the four design rows; the order of work is: replay the recorded allomorph (exact, no memo), then the load-time index, then the once-per-word pending rule, then the owner decision on a prefix table.
- **Where in PanGloss:** `rust/crates/pg-rules/src/rewrite.rs`, `rust/crates/pg-rules/src/stratum.rs`, `rust/crates/pg-parse/src/lookup_replay.rs`, `rust/crates/pg-parse/src/morpher.rs`. C#: `Word.ExpandAlternatives` and the synthesis rules.
- **Expected gain:** estimates are on the design rows (7% to 13% of whole-parse work for the first on heavy words); the analysis-only ceiling of [unordered-stratum-order-explosion](unordered-stratum-order-explosion.md) is 1.29x to 1.71x, so synthesis is the larger lever on the heavy Bantu grammar.
- **Parity risk:** medium to high overall; per design row. **Memo/cache?** no, except synthesis-prefix-table (yes, owner decision). **Prior art:** machine PR #570, PanGloss #21, machine#601. **Issues:** sillsdev/PanGloss#550 (the first design). **Next step:** slice 1 of recorded-allomorph-replay, then repeat the death census.

### compound-head-gate
- **Status:** landed (#1812, #1874, #1835; hardened in PR #2100, merged 2026-12-31). #1812 stays open for the remaining gaps.
- **Blowup it targets:** a compounding rule's head restriction is checked in synthesis only, so every split with an impossible head is analysed further.
- **Mechanism:** at load, the trie nodes under which a root with one of the rule's head features lies; per split, one walk of the head shape along the stratum tries, then along the tries of a session's added stems when the grammar's answer is no, charged as work. Beside a head-last rule in the same or an earlier stratum (the rule itself only when it applies more than once), the nodes also admit the roots that fit that rule's left member (part of speech, features, exception features), since a compound's head then starts with them. Off for any grammar, rule or parse where the head could gain the feature otherwise or its root could leave the left edge, and where such a left member is changed, has material before it, is affixed first, or is not restricted at all (the last is a cost choice: every root would be admitted).
- **Where in PanGloss:** `pg-rules/src/morph/compound_head_gate.rs`, `pg-rules/src/morph/analysis_compound.rs`, `pg-parse/src/morpher/head_gate.rs`. In C#: `AnalysisCompoundingRule`.
- **Expected gain:** measured with `batch --work-columns` on 18 words of one compounding grammar at the 100 MiB per-word cap: 18 capped without, 1 with. With head-last rules in the grammar (#1874), 18 words at 200M work: 14 capped before, 1 after; 1.47x fewer steps on the 4 that finish on both; 40 ordinary words: 10.5% fewer instructions; 93 words of another grammar of the same language: no change, their cost is not in compounding.
- **Parity risk:** none intended; the dropped split fails the synthesis head gate. Same readings on the conformance fixtures and 500 words of each of three grammars.
- **Memo/cache?** no (a table built once per parser, at most 1 MiB; 14 KiB on the grammar above).
- **Prior art:** compound-first-member-search.
- **Issues:** sillsdev/PanGloss#1812, #1874; sillsdev/machine#743; added stems keep the gate on since sillsdev/PanGloss#1835.
- **Next step:** the conformance fixture and instruction counts of `land-an-optimization`.

### required-root-gate
- **Status:** landed (#1907, #1913, merged 2026-12-29; #1820). Earlier: in-progress.
- **Blowup it targets:** a variant type that fills an obligatory slot becomes a null affix that requires the type's exception feature; analysis takes it off every word, and the branch dies only at synthesis.
- **Mechanism:** at load, the root-trie nodes under which a root that passes each required feature set lies. Per stratum analysis of a word, one walk from each segment of the word as the stratum's phonology leaves it gives the sets some root in it has; a null affix whose sets are all missing is not unapplied. Only for affixes no rule can give the features, in a stratum where undoing any rule up to it only takes material off the edges. Off for a trace, a recorder asking for every split or lookup MPR observations (including diagnostic rejection traces), guessed roots and the census; kept on for ordinary observers and partials (matching `compound-head-gate`) so they preserve `work_steps`.
- **Where in PanGloss:** `pg-rules/src/morph/required_root_gate.rs`, `pg-rules/src/stratum/analyzer.rs`, `pg-parse/src/morpher/required_root_gate.rs`. In C#: `AnalysisAffixTemplateRule`.
- **Expected gain:** measured on 400 words of one grammar with irregular form types: 21.0% fewer work steps and 25.7% fewer instructions (Linux callgrind). A second grammar: 13.3% fewer steps on 4,421 words. A grammar without such types: instructions +0.03%. Readings identical on nine grammars.
- **Parity risk:** none intended; a refused affix fails the synthesis required-feature gate. Work steps drop.
- **Memo/cache?** no (a table built once per parser under `HeadGate`'s 1 MiB).
- **Prior art:** compound-head-gate.
- **Issues:** sillsdev/PanGloss#1820.
- **Next step:** instruction counts on Windows.

### compound-first-member-search
- **Status:** landed (#572 and #631, the latter merged 2026-12-01; PanGloss #437, sillsdev/machine#657). Follow-up for restored optional segments (shared prefix walk per first-member start, D1): [restored-segment-compound-splits](restored-segment-compound-splits.md). Fix 1 landed in #572; Fix 2 (per-split skip) landed in #631; Fix 4 (`group_end_mask`: drop the instance on the arc that closes the first member) landed in #673, merged 2026-12-02. 2026-11-27 idea; 2026-11-27 measured.
- **Blowup it targets:** each analysis that reaches a head-last compounding rule enumerates about 130 splits of the phonologically unapplied shape per rule (optional segments from deletion rules give about 7 matches per surface letter), and for each split searches the stratum root trie from the root for the first member; the first-member category gate runs only afterwards. Work = analyses x rules x splits x prefix-walk length, and the last factor depends on the lexicon, not on word length, which is why a 17-letter word can cost 2.5x a 20-letter word (664 against 220 work steps per search because the prefix stays alive in the trie for 10 letters). The 28x work growth from 7 to 30 characters on the issue's word is the symptom (918,808 to 25,815,154 steps, reproduced on v0.35.0).
- **Mechanism (Fix 1 and Fix 2):** at load, per (stratum trie node, compounding rule), store a bit "an entry eligible for this rule's first member ends here or below". Per rule application, one walk along the input shape (the same step as the root search) yields the set E of segment indices with an eligible accept. Fix 1: if E is empty, return no output before the traversal (whole-application skip). Fix 2: drop each match whose first member ends outside E before building its shape and searching. Exact because the trie search is a left-to-right fold over a verbatim-copied prefix. Fix 3 (a memo, owner decision, not proposed): resize the per-word root cache, which hits 1% because its entries exceed 4 KB and it clears at 128 slots.
- **Where in PanGloss:** `rust/crates/pg-parse/src/root_trie.rs` (bits at build, a prefix walk), `rust/crates/pg-rules/src/stratum.rs` (a probe beside `NonHeadRootFilter`), `rust/crates/pg-rules/src/morph.rs` (`ana_compound`, `ana_compound_cached`, `ana_compound_cached_traced`, `ana_compound_subrule`). In C#: `AnalysisCompoundingRule.cs`, `RootAllomorphTrie.cs` (the same cost; no cache at the pin).
- **Expected gain:** measured ceilings on a heavy real grammar (32 words, v0.35.0, work steps, `pangloss batch ... --work-columns`): all compound rules off 162.2M to 19.5M (8.3x, 2.9x to 16.1x per word); first-member category emptied with the rules on 161.2M, so 99.4% of the compound work produces nothing, and the cost is doomed searches, not the 2,000 first members; the adjective-first rule alone is 38% (49 eligible entries, 0 outputs). On the 17-character word: root search is 61% and split matching 30% of work (12,228 searches over 135 distinct shapes; root cache hits 1%); compound subrule code is 89% of parse instructions. Estimate after Fix 1 and Fix 2: about 5.8x fewer work steps and 3.5x fewer instructions on that word, about 8x on a word with no eligible prefix (not built).
- **Parity risk:** low. A dropped split has no root that passes the syntactic gate: no output, no duplicate-removal interaction, and no first-member MPR trace (MPR is not in the bits, so MPR-rejected roots still take the full path). Applies only to plain-copy left-edge first members; off when a supplied-root overlay adds roots. Work steps and root-index counters drop; parses, duplicates and order do not change. Words that capped may now complete.
- **Memo/cache?** no for Fix 1 and Fix 2 (load-time bits on the existing trie, per-call walk state); yes for Fix 3, not proposed.
- **Prior art:** machine#585 (rejected at a 2% ceiling on Sena; its reopen condition is met here by a dominant bucket); Aho and Corasick 1975 (one dictionary pass reporting every match ending at each position; cited from memory); root-substring prune machine#562 and #572 (a different site: rule outputs, not splits).
- **Issues:** sillsdev/PanGloss#437 (root cause posted); sillsdev/machine#657. Note for compounding grammars: no maximum root count is set, so three-member compounds cannot parse yet cost 2.5M to 7.1M steps each.
- **Next step:** slice 1 (Fix 1 only), with a shadow assertion that every kept match's first member equals the input span; fixture from the pinned C# oracle (a synthetic compounding grammar with an optional-segment deletion rule, a cross-category shared prefix, an MPR-restricted first member and a head-first rule); measure the 32-word list and the sweep.

### reject-path-may-accept-first
- **Status:** landed (#1290, merged 2026-12-15). Lever 1 of the suggest-verify reject-path research.
- **Blowup it targets:** 96.7% of analysis allomorph calls are rejected by `may_accept`, yet each first copied the segments to clear stars (`star_segs`, about 12% of a verify) and planned optional runs (`optional_runs::plan`, about 4%).
- **Mechanism:** run the pass first on the raw segments, reading each optional iterative segment as `star_segs` would have cleared it (since `check-star-borrow`, through `Transduce::clearing_stars`); copy and plan only on accept. Verdict and `pass_work` charge are identical, so analyses, order and work counters are unchanged.
- **Measured (Linux callgrind, provisional):** tam prose rejects -15.37%, tam sweep words -1.39%, Swahili -0.89%; work identical per word on the seven manifest grammars and sme 2000. Windows verdict pending.
- **Machine:** `AnalysisAffixProcessRule.cs:80-99` applies the rule without a recogniser prefilter pass or star copy; `sillsdev/machine#662` tracks adding the register-free recogniser pass.
- **Issues:** sillsdev/PanGloss#1290; sillsdev/machine#662.

### check-star-borrow
- **Status:** landed (#1302, merged 2026-12-19). Follow-up to #1108, whose parser-step gate cannot see this cost: `star_segs` and `star_repeats` run outside the step counter.
- **Blowup it targets:** on vern's tam prose check (2,842 types, 500 per request, `--guess=false`) #1108 raised instructions 45.53G to 55.20G (+21%); `Segment::clone` through `star_segs` and `star_repeats_in` held about 9.7G. #1290 skips both on rejected calls and returns 6.5G; the accepted calls still cloned.
- **Mechanism:** `Transduce::clearing_stars` takes a `StarMask` (inline for 256 segments) naming the stars to read as plain optional segments, so the traversal borrows the word's segments. `cleared_stars` computes the mask once per call, runs `star_repeats` only for a segment that carries a star, and reuses the answer across equal lanes. The acceptance pass and the traversal share the mask, so `star_repeats` runs once per star, not twice. Compound rules keep `star_segs`.
- **Measured (Linux callgrind, provisional):** see the row; answers, order and work identical on the seven manifest grammars and sme 2000.
- **Machine:** no counterpart.

### reject-path-edge-run
- **Status:** landed (#1305, merged 2026-12-19). Lever 2 of the suggest-verify reject-path research.
- **Blowup it targets:** an optional word-edge segment disables the mandatory-edge affix prefilter (`edge_prefilter.rs`), letting unreachable allomorphs proceed to `may_accept` and pattern traversal.
- **Mechanism:** an optional edge segment no longer disables the edge prefilter. The matcher can skip optional segments, so the last (first) consumed segment is one of the optional run at the word edge or the first mandatory segment after it; when the pattern's mandatory edge constraint unifies with none of them, no match exists. The per-grammar edge index keeps the single-segment test. A unit test checks the run test against a brute-force enumeration of every optional/mandatory choice.
- **Where in PanGloss:** `rust/crates/pg-rules/src/morph/edge_prefilter.rs`.
- **Measured (Linux callgrind, provisional):** see the row; check-replay verdicts equal. Work steps fall on rejected words (the skipped acceptance pass was charged before), so this row is exact in answers and order, not in work charge.
- **Parity risk:** low: rejects only when no option along the word-edge run can satisfy the pattern's mandatory edge.
- **Memo/cache?** no. **Prior art:** [affix-acceptance-prefilter](#affix-acceptance-prefilter).
- **Machine:** `AnalysisAffixProcessRule.cs:61-65` `EdgePasses` has the same optional-edge gap.
- **Issues:** sillsdev/PanGloss#1305 (PR); sillsdev/machine#698.

### reject-path-constraint-table
- **Status:** rejected (2026-12-15). Lever 3 of the suggest-verify reject-path research, built stacked on #1290 and measured.
- **Idea:** intern arc constraints grammar-wide at cache build; keep a bit pair per (constraint, segment) in scratch dropped with one rule invocation's segments; `may_accept` asks it before `flat_unifiable`. Same verdict and charge by construction; a unit test pinned table against direct evaluation (the built code is reverted, the figures below are from it).
- **Killing numbers (Linux callgrind, provisional):** Before (#1290 head 60ef35292) against After: 110 tam prose rejects (every fifth of the 547 survivors, vern tam grammar) +0.73%; first 500 tam sweep words +0.85%; answers identical, no words skipped. Swahili not measured after the first two were negative (its first-500 list held 95 skipped words, which the tool refuses).
- **Why:** over the 110 prose words, 6,137 rule invocations made 2,519,463 lookups and 1,256,276 hit (50%), mean table 34 u64 words. Within one rule invocation a constraint repeats about 2x, not the 33x the research census counted per word state; at 2x the lookup costs about what the comparison it replaces costs, plus the table allocation.
- **Not tried, and why it is unlikely:** a table spanning every rule of one word state would hit about 97%, but needs per-state scratch threaded through the stratum, and its ceiling is the comparison share of `may_accept` (13.9% of a verify including the pass loop itself), roughly 2% to 4% at best. Reopen only with a callgrind figure for `flat_unifiable` self cost inside `may_accept` above 8% of a verify.

### affix-acceptance-prefilter
- **Status:** landed in PR #585 (2026-11-27), see Landed result below. Earlier: gate passed (measurement branch, draft PR #578, not for merge): continue rule met. Idea argued earlier the same day. Sharpens [co-accessibility-table-for-cyclic-patterns](#co-accessibility-table-for-cyclic-patterns), whose next step asked for this census.
- **Blowup it targets:** affix un-application runs a backtracking traversal keyed on (state, position, registers) for every allomorph on every new shape, and almost all of them return nothing. On a shape such as `bak(a)ti` (one optional segment), the suffix allomorphs `-ni`, `-nu`, `-ne` each walk the stem loop to the end before failing. The edge prefilter and the edge index reject only on one concrete edge segment; an optional or under-specified edge disables them.
- **Mechanism:** before the real traversal, run the same automaton as a recogniser: a set of live states per position, no registers, no results. The set at position i+1 is the image of the set at i under the arcs whose constraint accepts segment i, plus the set at i itself when segment i is optional. If no accepting state is live at the end (both anchors holding), the traversal is skipped; otherwise the unchanged traversal runs. Design summary (argued, nothing built):
  - **Exact emptiness test.** No arc is blocked by a register (registers only record captures); variables are already lowered to all-ones lanes before the automaton is built; every prune the traversal makes (hop bounds, the visited set, the canonical-tiling guard) depends on (state, position) alone or keeps one representative per result. So an empty pass proves an empty match set, and a non-empty pass predicts a match apart from caps and the guard. The pass must evaluate the traversal's own predicate on the traversal's own lanes (a pass using subsumption would wrongly reject under-specified nodes).
  - **Width.** One machine word (u64) of live states per position when the automaton has 64 states or fewer and its constraint pool 64 or fewer; otherwise the pass answers "maybe" and the call is counted. Two rolling words, no allocation.
  - **Sharing.** Per-node constraint masks are filled lazily and shared by every rule tried on one word arrival, inside the scratch the stratum's prepare hook already builds per arrival; they are dropped when that arrival's rule loop ends. Masks hung on shape-graph nodes would be retained state and are not proposed.
  - **Work steps.** Work steps may fall (instructions are the verdict on an algorithm change, `docs/design/parse-cost.md`; the edge prefilter and shape-graph rows already cut work). The pass is charged one unit per position and one per constraint evaluation, so `--work-cap` still bounds it; a rejected call never costs more units than the traversal it replaces, a passing call at most about twice (argued). Goldens that move are updated in the gate-on slice, then the newly-finishing-words sweep and the retune.
  - **Kill rules.** Kill if the pass costs over 50% of the work of the empty traversals it replaces, or if it ever rejects a call whose traversal returns a result.
- **Where in PanGloss:** `rust/crates/pg-fst/src/traverse.rs` (new `may_accept` beside `accepts`), `rust/crates/pg-rules/src/morph.rs` (`ana_allomorph_matches`, the allomorph loop in `ana_affix_cached`); a union automaton per rule beside `RuleCache::build` in `cache.rs` is a later slice. In C#: `Fst.Transduce`, `AnalysisAffixProcessRule.Apply`.
- **Expected gain:** a measured bound, not a gain. If failed attempts cost nothing: 2.45x to 7.1x work on six mid-weight words of a grammar with a deletion rule (Tamil p145), 1.31x to 1.67x on a compounding Bantu grammar, 1.06x to 1.08x on a synthesis-bound one (`pangloss batch --stats`, then `pangloss stats --group object --wide --json`; low end = rules that never match, high end = pro-rata). Estimate after the pass's own cost: 2x to 4x on the first class (59 visited keys and about 9 arc checks per key per traversal, measured with `HC_FST_PROFILE=1`, against one table lookup per position). Caveat: those failure counts were taken under `--stats`, which over-counts skippable traversals, so the census below must count real `Transduce` calls with work not suspended.
- **Parity risk:** analyses unchanged, work changes a lot. An empty projection proves an empty result and the unchanged traversal runs whenever the pass says yes; multiplicity and order are never decided by the pass. But work steps fall about 80% to 86% on the Tamil grammar (measured cell, minus the pass's own charge), so words that hit the cap today will finish: recalibration, golden updates and a newly-finishing-words list are needed. This is not the rejected family: machine#594 deduplicates enumeration by (state, position), and machine#596 merges instances and rebuilds captures. Side effects of a skipped traversal (the no-match recorder, the stats reach record, the trace event) must fire exactly as for an empty traversal.
- **Memo/cache?** no. Load-time constraint numbering and a character table are precomputation; the masks and live-state words live for one call.
- **Prior art:** Malouf, Carroll and Copestake 2000 (over 90% of attempted unifications fail; a cheap pre-unification filter cut parse time from 1.99 s to 1.30 s). Kiefer et al. 1999 (a precompiled rule filter removes 50% to 60% of failing unifications, 45% of parse time). Navarro and Raffinot 2003 (Shift-And with class masks, O(mn/w)). Wang et al. 2019 (Hyperscan: a cheap necessary condition gates the expensive automaton). The C# edge prefilter (machine PR #490) is the one-segment special case and removed 87% of traversals.
- **Issues:** PanGloss #579, draft PR #578 (measurement branch `prefilter-census`); relates machine#596, machine#564.
- **Census (measured; Aweti round one, then a second round on the same binary without --stats):** empty traversals the shadow rejects, share of total work: tamcap24 (24 heaviest-tail words, one Tamil grammar) 90.4% of 114,072,130; tam20 (1,185 words, same grammar) 85.7% of 661,074,768; Sena 0.4% of 11,207,856; Aweti 1.3% of 33,506,111. Dangerous cell (real nonempty, shadow rejects): 0 on all four runs, and 0 real-empty calls where the shadow accepts. The audit run tam200 (119 words) adds a fifth run: 86.2% win share and 0 in both off-diagonal cells (0 disagreements on 5 runs). All traversals are on FSTs of 64 states or fewer. Output identical with the census on and off, work column included (Aweti, Tamil cap24).
  - Shadow cost as a share of the win-cell work (arc checks): Tamil 3.9% (tamcap24) and 8.7% (tam20); Sena 49.9% (win only 0.4% of work); Aweti 64.8% (win 1.3%). Estimated multiplier from the measured cells, free / with shadow cost: tamcap24 10.45x / 7.66x, tam20 6.99x / 4.59x, Sena 1.004x / 1.002x, Aweti 1.013x / 1.004x. These are work-step multipliers, not wall time.
  - Steps per empty traversal (measured): tam20 2,213; tamcap24 6,941; Aweti 12.9; Sena 8.2. Shadow arc checks per empty traversal: 268 on Tamil against 8.4 on Aweti.
  - Cause (argued from the code and these ratios, not counted; the binary has no optional-node counter): on Tamil the nondeterministic loop revisits each (state, position) pair once per distinct register content, and each optional segment doubles the variants; the edge prefilter switches off exactly when the word edge is optional, so shapes with optional nodes from deletion un-application lose the one existing cheap reject.
  - Auditor's wall-time estimate (ESTIMATE, not measured; at --threads=1 on the one Tamil grammar): 3.5x to 5x on a systematic word sample, 5x to 7x on the cap-word list; at most 1.01x on Sena and Aweti. Measured basis: about 98 ns per step on tamcap24, Transduce::run 93.2% and 85.8% of elapsed on two audit runs.
  - Main has no equivalent: it has the syntactic gate, the rule edge index, the one-segment allomorph edge prefilter (off when the edge is optional), look-ahead, `rule_admitted`, shape-graph replay (repeated shapes only) and length-only hop prunes. The foma word-level prefilter (`--prefilter auto|on`, off by default) is a different mechanism; whether it already removes some of these calls is unmeasured (the census binary lacks the foma tools).
  - The rule column is empty in the census binary (no per-rule top list).
- **Gate result (measured, 2026-11-27, release build of the branch at 38faf6d0d plus a comment fix, `pangloss batch --threads=1 --work-columns`, switch off against `HC_ACCEPT_GATE=1`; check mode `HC_ACCEPT_GATE=check`):** Tamil 119-word sample work 67,854,424 to 14,683,779 (4.6x), CPU user 4.03 s and 4.09 s to 1.29 s and 1.45 s (3.1x and 2.8x raw; 4.3x and 3.6x net of the 0.45 s grammar load), wall 3.2x; Tamil 24 heaviest words work 114,072,130 to 15,153,988 (7.5x), CPU 5.81 s and 6.58 s to 1.35 s and 1.56 s (4.3x and 4.2x raw; 6.0x and 5.5x net), wall 4.1x; Sena 615 words work 11,207,856 to 11,253,962 (+0.4%), Aweti 206 words 33,506,111 to 33,610,992 (+0.3%), no CPU change. Analyses identical on every finished word in both modes (119, 24, 519 and 194 words; `parse_compare.py --multiset`). Check mode over 28,013, 15,736, 14,042 and 48,023 calls: 0 rejects of a matching call, 0 accepts of an empty call. No word hit the cap, so capped-and-now-finishing words are untested. Logs: fable-pass r2 prefilter-census gate directory (lane files).
- **Landed result (PR #585, head after the u64 state-mask pass; 2026-11-27).** Windows counters are the verdict (`instruction-compare.ps1`, instructions retired, 5 repeats, 100 words per grammar, before = merge-base 0ccdcf730): Swahili -4.03% [-4.60, -3.46]; Sena -0.30% [-0.57, -0.02]; Mbugwe -0.24% [-0.35, -0.12]; Tamil p145 cap24 (heaviest 24 words) -84.94% [-86.82, -83.05]. The per-arc first version measured on Windows (lane file combo-655-prefilter.md): Tamil p145 -69.4% and Tamil base -67.9% (random words), Swahili +3.1%; the per-arc pass cost time where it rarely rejects, the mask pass does not. Linux work steps (deterministic counts, not time; the pass charges one step per constraint evaluated): Tamil 3.9x to 7.5x fewer, Swahili +1.56%, Sena +0.6%, Mbugwe 0%. Work steps rise slightly on Swahili and Sena while instructions fall, so the parser-work weights were checked by `retune-parser-work` (outcome in the PR body). Limit: an automaton with more than 64 states or more than 64 pooled constraints is not tested (the pass answers true, a free pass for the traversal), so such grammars see neither gain nor loss. Fallback counts (instrumented build, calls to the pass; 0 fell back in every list): Indonesian 70 words 2,316 calls; Aweti 206 words 48,023; Amharic 300 words 16,026; Mbugwe 300 words 486,784; Sena 300 words 7,061; Swahili 300 words 20,437; Tamil p145 heaviest 24 words 15,736 and 297-word sample 66,582; Tamil base 297 words 60,154.
- **Rejected variants (Machine #655 dominated-gap filter, combined with this prefilter; Direct worker, 2026-11-27, lane file combo-655-prefilter.md; branches `origin/parked/combo-655` and `origin/parked/combo-655-main`; filter switched by env `HC_DEL_DOMGAP`):** raw (a line-for-line port of #655) is inexact: it loses analyses on 68 of 300 synthetic deletion grammars (the same class as C#'s 7 of 46). Per-rule (applied only to alpha-free, run-free deletion rules) is inexact: 10 of 300 seeds lose analyses, because another deletion rule can need the dropped copy. Grammar-wide (every deletion rule alpha-free and run-free) is exact on 1,000 fuzz seeds but switches off on the target Tamil grammar (a deletion rule there has no right environment), so work is 1.000x and Windows Tamil p145 is -2.0% [-7.6, +3.5], no gain; it also adds +0.8% on Swahili. Only #585 lands; if Machine merges #655, a raw port with a pin bump stacks on #585 (Linux work 0.03x to 0.08x on Tamil against 0.13x to 0.25x for #585 alone; the Windows stack was not measured).
- **Next step (after the gate):** owner decision whether to build the landed version (no switch; union automaton per rule; pass kept to one word of live states), with a Machine issue, a fixture, a fuzz proof, the newly-finishing-words sweep and the retune. Earlier plan, now done: one measurement build with the gate behind an env switch (measuring only; the landed version has no switch). When the shadow says no: record the no-match event under the existing not-capped guard, charge one unit per shadow arc check, return empty without the traversal. Run off and on on the 119-word Tamil sample (tam200) and the cap24 list, plus Sena and Aweti for identity. Kill on any analysis difference on an uncapped word; compare the full multiset on capped words that finish under both settings; continue at 3x or more on the 200-word sample. Landing then needs a Machine issue, a fixture and a fuzz proof of the bitset pass, then retune and the newly-finishing list.

### target-occurrence-rule-dispatch
- **Status:** rejected: 0 of 21,727 no-site calls lack a target on one production grammar (fable-pass r2 prefilter-census). 2026-11-27 idea; 2026-11-27 measured; 2026-11-27 rejected. Kept only where target-less calls dominate (Aweti: 76% of no-site calls, win 0.65% of work). Sits on #535.
- **Blowup it targets:** forward synthesis applies every phonological rule of a stratum to every candidate; each call builds a mutable shape and scans every start position for the target, and nine in ten find no site. With rules `t -> d / n _` and `k -> g / n _`, a candidate `pa-lomi` with no `t`, `k` or `n` still pays both scans.
- **Mechanism:** at load, derive for each rewrite rule the arc constraints that lie on every start-to-accept path of its target (required constraints: one reachability test per pooled constraint). At call time, if some required constraint matches no segment of the candidate, no target span exists and every eligible subrule returns not-applied exactly as today. Presence is a lazily filled bitset that lives with the scratch segment list and is dropped with it (so it follows the lifetime #535 gives the segment list). The gate goes after the subrule gate loop and before the site loop. Epenthesis rules (no target) are never gated; a variable-only target always passes (exact, no gain). Presence is read once on entry; any application changes the shape and drops it. The gain is cross-rule: a stratum's rules draw targets from fewer distinct constraints than it has rules. A later slice can replace presence by an unanchored recogniser (the acceptance pass over masks) when presence passes without a span.
- **Where in PanGloss:** `rust/crates/pg-rules/src/rewrite.rs` (`synthesize_sites`, `ordered_spans`, `all_spans`), the stratum loop in `stratum.rs`, required constraints beside `build_prule_cache`. In C#: `SynthesisRewriteRule.Apply`, `PhonologicalPatternRule`.
- **Expected gain:** a measured bound, not a gain: if every no-site call were free, 1.31x to 1.62x work on four mid-weight words of a synthesis-bound grammar (10,540 attempts, 9,580 apply nowhere, 44.4% of work in these rules; `pangloss stats --group object --wide`). Callgrind on the same words: `synthesize_sites` is 26.5% of instructions and `all_spans` 9.7%. The real gain is smaller because a target may occur without its environment. Unmeasured: the share of no-site calls with no required constraint present. Charge: one unit per (segment, constraint) test with early exit.
- **Parity risk:** low. The predicate used is weaker than the subsumption C# uses, so the gate is a superset of C#'s match; the outcome for a gated call is the one returned today. The presence test must read the same lanes as the matcher, and gates that run before the scan keep their order so failure reasons stay the same.
- **Memo/cache?** no (load-time constraints, per-call presence bitset).
- **Prior art:** Aho and Corasick 1975 (multi-pattern pass; idea as used by Hyperscan, not re-read this round). Wang et al. 2019. Kiefer et al. 1999 rule filter. Kaplan and Kay 1994 on why a cascade pays per rule.
- **Issues:** PanGloss #535 (prepares less per call; this skips the call).
- **Census (measured, one small grammar, Aweti, same run as affix-acceptance-prefilter):** 9,360 synthesis calls with an eligible subrule. No site and no target anywhere in the shape (the win): 6,356 calls, 217,178 steps, 0.65% of total work. No site but a target present: 2,008 calls, 142,101 steps. Site found: 996 calls, 136,929 steps. Site found with no shadow target (the dangerous cell): 0. Of the no-site calls, 76% (6,356 of 8,364) have no target anywhere, so the kill rule (under half) is not triggered here. Estimated multiplier from the measured cells: 1.007 if free, about 1.004 with the node tests counted as steps. Empty-left-side and fully gated calls: 0.
- **Tamil census (measured, same round as affix-acceptance-prefilter):** no-site calls with an eligible subrule on tam20: 21,727 (16,556 with a target, 5,171 empty-left-side); target-less no-site calls: 0, so the win share is 0%. On tamcap24: 510 no-site calls (390 with a target, 120 empty-left-side), 0 target-less. Dangerous cell (site found, no target): 0 on tamcap24, tam20 and Aweti. Sena recorded no synthesis calls. The kill rule (under half of no-site calls lack a required target) fires on Tamil.
- **Next step:** none on Tamil. Reopen only for a grammar where target-less no-site calls dominate, with the Aweti-sized gain (about 0.65% of work) in view.

### machine-655-redundant-deletion-matches
- **Status:** landed (PanGloss #875, Fixes #874, merged 2026-12-05, flag on by default; sillsdev/machine#655 merged 2026-12-07; the rest of this line is the 2026-11-27 state of the head ca20ebe9). Earlier: open-upstream (2026-11-27). sillsdev/machine#655 (open PR, head ca20ebe9) is the C# version of the deletion prune in [deletion-reinsertion](deletion-reinsertion.md) and it changes results. Evidence: the comment https://github.com/sillsdev/machine/pull/655#issuecomment-7228075743, plus a replay on the PR itself (measured): a test in the PR's style passes 2 of 2 on the PR base f9294f96 and fails 2 of 2 on the PR head ca20ebe9 (the smallest case loses its doubled-segment root, case A loses one root). Earlier replays used the pinned tree ba6dfa10 plus the PR's src hunks. Port only with a pin bump after a Machine merge.
- **Blowup it targets:** each deletion unapplication re-inserts its segment at every gap where both environments hold. Matching skips optional nodes, so later deletions insert before every earlier optional copy, up to 2^N copies per gap (the PR's cascaded-deletion test).
- **Mechanism:** after the environment matches at a gap, drop the match if the left (or right) environment fails at the neighbouring optional node once that node is made mandatory; the right-side test yields to the left-side one so one of two mutually redundant gaps survives. It drops next to any optional node, whatever made it optional.
- **Where in PanGloss:** `rust/crates/pg-rules/src/rewrite/deletion/deletion_unapply.rs` `unapply_deletion`; the exact #655 condition is built and measured in closed evidence PR [#589](https://github.com/sillsdev/PanGloss/pull/589) (branch `parked/combo-655-main`, env `HC_DEL_DOMGAP` = `m655` / `m655rule` / `m655global`); not landed. In C#: `PhonologicalRules/RewriteRuleSpec.cs` (`MatchSubrule`), `NarrowAnalysisRewriteRuleSpec.cs`.
- **Expected gain:** measured (#589). Raw `m655` loses analyses on 68 of 300 synthetic deletion grammars; per-rule `m655rule` on 10 of 300; grammar-wide `m655global` is exact on 1,000 seeds but switches off on the target Tamil grammar, so no gain (Windows Tamil p145 -2.0% [-7.6, +3.5]). Stacked on #585, a raw port gives Linux work 0.03x to 0.08x on Tamil against 0.13x to 0.25x for #585 alone (Windows stack not measured). See the `affix-acceptance-prefilter` entry; comments https://github.com/sillsdev/machine/pull/655#issuecomment-7234037168 and https://github.com/sillsdev/machine/pull/655#issuecomment-7239105025.
- **Parity risk:** high, measured. Replayed against the pinned hc.dll: it never adds an analysis and sometimes drops one. Counterexamples: an alpha-variable left context (one root lost), a right-to-left deletion pair with no left environment (one root lost), a left-to-right iterative plus simultaneous pair where one optional copy cannot spell a doubled segment (smallest case), and a case where the guard keeps one parse but the left-side test drops another. Over 46 fuzz seeds (340 words each), 7 seeds lose 52 analyses in total and none gain; the one-sided prune differed on the same 7. A chain of deletions with 2^N copies gives identical results, the case the PR targets. The rest of the fuzz run was stopped under a capacity hold.
- **Memo/cache?** no.
- **Prior art:** sillsdev/machine#655 (its premise that the matches are redundant as string sets holds only if analysis were complete and every gap gave the same bindings; neither holds, because one copy is restored per gap).
- **Issues:** sillsdev/machine#655 (evidence posted as a PR comment).
- **Next step:** Machine merged #655 on 2026-12-07: when the pin moves past it, delete divergence 140 and keep the flag. (Earlier: land the PanGloss port, #874, done.) Open: the Windows instruction-compare verdict and the Machine hand-off comment (the `conformance` lead).
- **History:** 2026-11-27 open-upstream; 2026-12-04 in-progress: the head a7ee83fd narrowed the condition, owner approved a default-on port with a flag; 2026-12-05 landed (#875); 2026-12-07 Machine merged #655.
- **Update 2026-12-04:** the narrowed condition (one subrule, one-node target, no bindings) matches the rows C# gives on the two fixtures that carried quirk readings (R6 `kana`, R313 `t`); divergence [140](../../divergences/140-redundant-deletion-unapplications.md).

### machine-670-deletion-star
- **Status:** landed (PanGloss #882, merged 2026-12-07; sillsdev/machine#670 is still an open PR). Ports sillsdev/machine#670, stacked on #655: a one-segment deletion is unapplied once with a Kleene star, and `DeletionReapplications` no longer decides its readings.
- **Cost it targets:** a star repeated inside morphological rules lets a root and an affix share deleted copies, about 7.6x more analysis nodes on one Mbugwe word and 100x on Aweti in C#. Morphological rules match a star at most once (`pg-rules/src/morph.rs` `segs_of`); phonological rules and lexical lookup repeat it.
- **Measured (release, one thread, words finished in both builds, against main):** Mbugwe +3.4% work (CPU 469 s against 487 s on a loaded machine; +12.9% before the at-most-once rule), Northern Sami -4.0%, Swahili +0.7%, Aweti +1.0%, Tamil, Indonesian, Amharic and Cebuano 0.0%. 0 readings lost or gained on every lane; the same 5 Mbugwe words reach the memory cap as on main. Fuzz: 240 seeds, 14,400 words, 0 lost.
- **Parity:** finds readings hc.dll misses (tuki, bu, kana, t, RIPTT); drops the wrong metathesis `PRE+R0` and `PRE+R2` readings, as C# does. Divergence 141, [docs/deletion-unapplication.md](../../deletion-unapplication.md).
### root-answers-table
- **Status:** landed (#262). PR #1981 (merged 2026-12-30) moved the table into the shared 1 MiB optional-memo pool (256 KiB share) and listed it in `memoization-exceptions.md`, which settles #559. History: a table-free replacement was designed (phase A) and parked on 2026-11-27; the with/without measurements (phase B) were not run.
- **Blowup it targets:** in the last analysed stratum an explosive word folds tens of thousands of arrivals into canonicals, and every canonical with no root still stores its alternatives until lookup. The rootless check drops them, and the table stops the check repeating one trie search per canonical that shares a shape.
- **Mechanism:** a per-word map (stratum, shape) to has-root, stratum 0 only, read once a stratum call holds 1,024 words, held in an `OptionalGenCache` that rolls over on overflow and sets `memo_capped`, dropped at word end. A table-free candidate, never built: load-time per-node accept depths plus an allocation-free existence walk.
- **Where in PanGloss:** `pg-parse` `root_answers.rs`, `morpher.rs` `has_root`; `pg-rules` `stratum.rs` `keeps_alternatives`. In C#: none (analysis keeps all alternatives at the pin).
- **Expected gain:** measured in #262 on the heaviest word of one heavy Bantu grammar at a 5M cap: without the table +3.80% instructions, with it +0.36% (not re-measured here). Up to 40,621 canonicals per pass (measured, 5M cap; 58,215 at the memory cap) against at most about 135 held shapes (estimated), so a repeat factor of up to about 300 per held shape (estimated; the real factor needs the phase B counter). No effect where no stratum call reaches 1,024 words.
- **Parity risk:** none, argued. A pure function of (stratum, shape) within one parse; the answer only drops alternatives of a canonical that lookup cannot root; work is unmetered and identical.
- **Memo/cache?** yes, listed in `memoization-exceptions.md` under the standing approval for 1 MiB or less.
- **Prior art:** PanGloss #262 (adds the table, 4.5% figure).
- **Issues:** sillsdev/PanGloss#559, #262.
- **Next step:** none. Measure with and without it only if memo cost becomes a question.

### rewrite-site-filter
- **Status:** landed (PR #1694, merged 2026-12-24).
- **Blowup it targets:** most applications of a phonological rule change nothing, yet each builds a mutable shape and runs the matchers, in analysis and in synthesis.
- **Mechanism:** walk the rule's compiled pattern nodes over the shape as sets of gaps (left context, then target, then right context), asking only whether lanes unify. No site means the rule would return the shape unchanged. Unlike target-occurrence-rule-dispatch, which was rejected for looking at the target alone, this one reads both contexts.
- **Where in PanGloss:** `rust/crates/pg-rules/src/rewrite/site_filter.rs`; the module comment holds the soundness argument. A rule with joint deletion pairs, a synthesis target that is not a row of single segments, a shape over 63 nodes and metathesis are never skipped; traced or observed parses run the rule with work suspended when the filter would skip, so events match and steps match an ordinary parse.
- **Parity risk:** a lost reading if the filter refuses a site a matcher accepts. `EngineSwitches.cache.site_filter` has a checking mode that runs every skipped rule and panics on a change.
- **Memo/cache?** no: nothing is kept between calls.
- **Work charge:** one step per call and one per node tested against a constraint, as the matcher charges; a word's step count can rise, and a word near the work cap can stop or finish differently.
- **Prior art:** bit-parallel pattern search over character classes (Baeza-Yates and Gonnet 1992); quick checks before unification (Munteanu and Penn 2004).
- **Issues:** sillsdev/PanGloss#535, sillsdev/machine#737.

### match-before-copy
- **Status:** idea (2026-11-27); extends #535.
- **Blowup it targets:** `synthesize_sites` and `analyze_cached` build a mutable shape (one lane vector per node, about 13 allocations per call) before knowing whether any subrule has a site. Nine in ten calls then discard it.
- **Mechanism:** Tomabechi's rule: copy nothing until the operation is known to succeed. Match targets against segments borrowed from the frozen shape; build the mutable shape on the first confirmed site.
- **Where in PanGloss:** `rust/crates/pg-rules/src/rewrite.rs` (`MutShape::for_rewrite`, `MutShape::segs`, `synthesize_with_mpr_cached`, `analyze_cached`). In C#: not needed (matching works on the shape in place).
- **Expected gain:** estimate: `MutShape::segs` 7.8%, `for_rewrite` 2.2%, `from_shape` 1.8%, `prepare_synthesis_subrule` 1.1% of instructions on the synthesis-bound grammar (measured shares, callgrind); the saving is the 90% of calls with no site, so about 10% to 15% of instructions, less whatever #535 already takes.
- **Parity risk:** none if the borrowed segments equal what `segs` would produce for an unmodified shape; work steps unchanged by construction.
- **Memo/cache?** no.
- **Prior art:** Tomabechi 1991 (copy only successful unifications, about twice as fast as Wroblewski's algorithm); Malouf et al. 2000 (copying before a 90%-failing operation discards 90% of what is built).
- **Issues:** sillsdev/PanGloss#535.
- **Next step:** after #535 lands, count mutable-shape builds per applied site; if still above 2, do this.

### per-node-class-masks
- **Status:** idea (constant factor), 2026-11-27.
- **Blowup it targets:** every arc check compares a constraint's lanes with a segment's lanes, and the same (constraint, node) pair is tested again by every allomorph of the rule and every traversal instance at that position.
- **Mechanism:** the class-mask table of Shift-And, generalised to feature bundles: number the distinct arc constraints of one rule's automata; compute once per shape node a bit mask of the constraints it satisfies; an arc check becomes one bit test. The acceptance pass above is the first user of the masks (slice P1.4 feeds them to the traversal).
- **Where in PanGloss:** `rust/crates/pg-fst/src/traverse.rs` (`check_input_match`), `rust/crates/pg-rules/src/morph.rs` (`segs_of`); a load-time table beside `EdgeIndex::build`.
- **Expected gain:** estimate only. `Transduce::run` is 30.4%, 24.7% and 17.5% of instructions on three grammars (measured, callgrind); the mask removes the lane compare, not the instance bookkeeping.
- **Parity risk:** none: the same predicate, tabulated. Features marked explicit-full must be part of the tabulated predicate.
- **Memo/cache?** no when scoped to one rule application (per-arrival scratch); a mask stored on a shape-graph node would be retained state and needs approval.
- **Prior art:** Navarro and Raffinot 2003 (class masks); Wang et al. 2019 (bit-based Glushkov automaton).
- **Issues:** none yet.
- **Next step:** count distinct constraints per grammar and arc checks per (constraint, node) pair on the three profile lists; kill under 3 checks per pair.

### trail-prefix-synthesis-sharing
- **Status:** idea (2026-11-27); the synthesis-variants rows own the design, this records the technique.
- **Blowup it targets:** expanded alternatives of one canonical are synthesised one by one although many share a root and a trail prefix, and almost all die.
- **Mechanism:** the sound core of backjumping. A failure is charged to the decisions it read; if synthesis of trail entry j fails and the check read only the root and entries 1..j, every variant with that prefix fails. Arrange variants as a trie of trails and synthesise along it: a dead node removes its subtree and a live node's shape is computed once. Result order must follow the original variant order, not trie order.
- **Where in PanGloss:** `rust/crates/pg-parse/src/morpher.rs` (`synthesis_pipeline_selected_with_policy`), `rust/crates/pg-rules/src/word.rs` (`expand_alternatives_impl`), `rust/crates/pg-parse/src/lookup_replay.rs` (already a static nogood on the trail).
- **Expected gain:** not measured as such. Context: 191,716 variants are synthesised for 2 readings on the heaviest word of the heavy Bantu grammar (measured). See [synthesis-prefix-table](#synthesis-prefix-table) for the measured sharing factors.
- **Parity risk:** medium: exact only if step j is a function of the prefix alone; checks that read later entries (remaining rules, template completion) stay per variant.
- **Memo/cache?** no: the trie lives for one canonical's expansion. (The word-scoped variant is synthesis-prefix-table.)
- **Prior art:** Prosser 1993 (conflict sets: jump to the deepest variable in conflict).
- **Issues:** none yet.
- **Next step:** census of distinct trail prefixes against variants per canonical.

### segment-bundle-interning
- **Status:** idea (allocation constant factor), 2026-11-27; belongs with [allocator-share](#allocator-share).
- **Blowup it targets:** a mutable shape node owns a heap lane vector; each rewrite call clones one per node, and each `Segment` built for matching clones it again.
- **Mechanism:** hash-consing: give each distinct (lanes, identity, flags) bundle one id. Bundles of the character table get ids at load; bundles created by rewrites go in a per-word table. A shape is then a vector of ids and equality is integer equality.
- **Where in PanGloss:** `rust/crates/pg-rules/src/rewrite.rs` (`MutNode`, `MutShape::segs`); `pg-shape` already interns whole shapes per parse.
- **Expected gain:** estimate: a part of the allocator share (29.3%, 22.0% and 10.6% of parse instructions on three grammars, measured); the part removing per-node vectors is not separated.
- **Parity risk:** none (representation only) provided equality stays full-value on a hash hit.
- **Memo/cache?** a per-word interner like the existing shape interner; name it to the owner.
- **Prior art:** Filliatre and Conchon 2006 (unique integer tags; equality by tag).
- **Issues:** none yet.
- **Next step:** count lane-vector allocations per rewrite call; decide after allocator slices S1 to S3 land.

### analysis-shape-conformance-in-synthesis
- **Status:** idea (speculative; not exact as stated), 2026-11-27.
- **Blowup it targets:** a candidate is synthesised through every stratum before the final comparison with the surface form rejects it.
- **Mechanism:** analysis already computed, for each un-application step, an under-specified shape meant to cover every form that can reach the surface from there. Forward synthesis could compare its intermediate form with that shape and stop at the first mismatch.
- **Where in PanGloss:** `rust/crates/pg-rules/src/stratum.rs` (synthesis functions); the trail would need a shape id per entry.
- **Expected gain:** unknown.
- **Parity risk:** high. Exact only if un-application is a complete inverse of every rule, which the generate-and-test design does not promise (Maxwell 1994: over-generation is expected and filtered). The Machine record has one unsound member of this family (a synthesis length bound that rejected valid parses).
- **Memo/cache?** no table, but retained shape ids per trail entry.
- **Prior art:** Maxwell 1994; Kaplan and Kay 1994.
- **Issues:** none yet.
- **Next step:** a census: for every candidate that matches the surface, test conformance at each step. One violation on any conformance grammar kills it.

### lexicon-tandem-analysis
- **Status:** rejected: 23.5% dead steps against a 30% gate (tandem intersection, machine record).
- **Finding:** stepping the lexicon in tandem with rule un-application (Koskenniemi 1984, KIMMO) prunes only lexically dead branches. Other measured ceilings from the record: dead-internal bucket 0% to 5% on 6 of 8 lists; root-substring prune +7.7% total work; compounding-split reachability 2% of clones and 9% of traversals (machine#585). It works in two-level systems because rules are parallel constraints over one pairing; here rules are ordered and un-applied shapes are under-specified, so a tree walk over them is the existing root lookup.
- **Next step:** none. Reopen only for a grammar whose dead-internal bucket is large (one was 39.8%). **Memo/cache?** no.

### rule-inversion-by-transducer
- **Status:** rejected: phonological rules are 2.1% of analysis work (callgrind, deletion-rule grammar). Already on the dead-end list (FST backend).
- **Finding:** spurious ambiguity from inverting one rule is removed only by later rules, and the effect multiplies. This engine avoids the branching by encoding the ambiguity in the shape (Maxwell 1994), so the remaining cost is in morphological search and synthesis. **Next step:** none. **Memo/cache?** no.

### subsumption-packing-of-analysis-shapes
- **Status:** rejected: 0 subsumable pairs among 16,176 and 12,595 expansions (nogood-lattice census, machine record).
- **Finding:** also unsound for order (retroactive packing moves results first seen under the earlier state, and first-seen order is parity) and unpacking must re-check each item against the specific structure, which is the synthesis already run per alternative. Oepen and Carroll 2000 have no multiplicity or order contract. Forward-only packing of equal states is the fold that exists. **Next step:** none. **Memo/cache?** yes (a chart).

### quick-check-path-vectors
- **Status:** rejected: no isolated measurement (the idea is present: lane bundles are already flat bit lanes, and gate-before-match plus the edge index are the precompiled rule filter).
- **Finding:** the missing part is a filter in front of the pattern traversal: [affix-acceptance-prefilter](#affix-acceptance-prefilter). Prior art: Kiefer et al. 1999 (13 to 22 failure paths checked first; rule filter saves 45%). **Next step:** none. **Memo/cache?** no.

### call-subsumption-tabling
- **Status:** rejected: 1.12x collapse against a 1.3 gate (narrow state key, machine record).
- **Finding:** answering a specific call from a more general call's table needs the answers re-filtered, and the general call's answer order is not the order the specific call would produce. XSB manual: subsumption "is not a panacea". **Next step:** none. **Memo/cache?** yes.

### generalised-nogood-learning
- **Status:** rejected: 0 subsumable nogoods in the machine record; 112 of 20,000 fuzz cases differ for the unsound form (machine#594).
- **Finding:** a learned nogood is sound only if its conflict set lists every input the failed check read; the traversal-dedup rejection is that failure mode. The prefix form is kept as [trail-prefix-synthesis-sharing](#trail-prefix-synthesis-sharing). Prior art: Prosser 1993. **Next step:** none. **Memo/cache?** yes.

### dynamic-partial-order-reduction
- **Status:** rejected: at most 1.14x of stratum work (state-repeat census, order-class repeats 21.0M plus 11.5M of 262.0M).
- **Finding:** about 1.05x of total on heavy words (estimate: synthesis is 53% to 74% there). Partial-order reduction keeps one interleaving per class, but this engine must emit every interleaving as its own word because trail order is in the result key, so skipped orders would be rebuilt by permuting trails, which is the replay table. Dynamic detection does not rescue the static kill: two prefixes on one edge are never both enabled in both orders (`pa-ti-bak`: after `pa-` is stripped `ti-` matches; `ti-` first does not), so there is no diamond to detect. Prior art: Flanagan and Godefroid 2005; Godefroid, Holzmann and Pirottin 1995. **Next step:** none. **Memo/cache?** no.

### symmetry-breaking
- **Status:** rejected: no isolated measurement (the symmetric copies are the output).
- **Finding:** equal readings reached by different orders are distinct results or counted duplicates. The one sound instance, copies indistinguishable inside one match, has landed (canonical tilings of optional runs, divergence 130). **Next step:** none. **Memo/cache?** no.

### persistent-vectors-for-shapes
- **Status:** rejected: no isolated measurement (shapes are tens of nodes; no source read: the RRB-tree report could not be fetched).
- **Finding:** shapes are short and already flat columns interned per word; a wide-node tree degenerates to one leaf and a path copy costs more than copying the columns. **Next step:** none. **Memo/cache?** no.

### recorded-allomorph-replay
- **Status:** parked (2026-11-27 owner stop on optimization exploration; PanGloss #550). Slice 1 is written and committed locally (branch `replay-recorded-allomorph-550` on origin, 5a372197b, no PR) with a unit test and a C#-oracle fixture; nothing is built, tested or measured. Best number: the death census, 81.6% (9,896 of 12,127) of one heavy word's variants die on the recorded allomorph's MPR gate; the 7% to 13% whole-parse gain is an estimate.
- **Blowup it targets:** synthesis variants whose recorded allomorph can never pass its MPR gate. Measured on the heavy Bantu grammar: 81.6% (9,896 of 12,127) of one word's variants and at least 75% (3,686 of 4,914) of another's die on the first re-applied rule; each such variant still walks 17 templates and applies the doomed rule 4.76 times.
- **Mechanism:** the pre-synthesis trail replay (`lookup_replay`, PanGloss #21) asks "can any allomorph of the rule pass", while synthesis emits output only from the allomorph that analysis recorded. Example: rule `-ti` has allomorphs `-ti` (needs class A), `-ta` (needs class B) and `-t` (no gate); root `bak` has neither class; analysis of `bakti` records the first allomorph; synthesis can only emit from it and fails, yet the replay passes because the third allomorph has no gate. Test the recorded allomorph instead (attempt counts are identical with the replay on and off today).
- **Where in PanGloss:** `rust/crates/pg-parse/src/lookup_replay.rs` (`trail_is_feasible`). In C#: `SynthesisAffixProcessRule.Apply`, `Word.IsAllomorphApplicable`.
- **Expected gain:** estimate: 7% to 13% of whole-parse work on heavy words, more in instructions; work steps fall (labelled estimate; the exact work of the dead variants is not attributed by the stats).
- **Parity risk:** low: same invariant as the existing replay; fixtures for multiple application and free fluctuation.
- **Memo/cache?** no. **Prior art:** machine PR #570 (the any-allomorph form), PanGloss #21.
- **Issues:** sillsdev/PanGloss#550. **Next step:** build the local commit, run the unit test and the fixture against hc.dll, byte-identity runs and callgrind on the heavy grammar (before binary: a release build of main), then open the PR with `Ledger: recorded-allomorph-replay`, then the Machine issue. 2026-12-14: the same fact is used at a different site, inside synthesis on the `stems` guess path, by [stems-recorded-allomorph-gate](#stems-recorded-allomorph-gate).

### wildcard-parser-per-revision
- **Status:** landed (PanGloss #1269, merged 2026-12-14).
- **Blowup it targets:** `stems` built the wildcard roots and their parser again on every request, so a host that asks one word at a time paid the build each time.
- **Mechanism:** build one wildcard root per inflection class and the parser over them once per lexicon revision, and keep them on the lexicon runtime until the lexicon changes.
- **Where in PanGloss:** `rust/crates/pg-lexicon/src/runtime.rs` (`wildcard_morpher`), `rust/crates/pg-service/src/ops/stems.rs`. C#: none; HermitCrab has no such operation.
- **Expected gain:** measured: 20 one-word requests 5.6 s to 1.3 s, build count 1 per revision (Linux wall time, provisional; no instruction count was taken).
- **Parity risk:** none for parses; the artifact is a function of the grammar and the lexicon revision.
- **Memo/cache?** no: a compiled artifact per lexicon revision (see the memo policy above).
- **Prior art:** none needed. **Issues:** sillsdev/PanGloss#1256. **Next step:** none.

### stems-recorded-allomorph-gate
- **Status:** landed (#1286, merged 2026-12-15, and #1293, merged 2026-12-19; Windows count owed; 2026-12-14 prototype measured).
- **Blowup it targets:** on the guess path one wildcard root per inflection class is synthesised for each analysis word: 181 class syntheses per unknown word on tam, 16% of them productive. When the allomorph that analysis recorded is closed to a class by its MPR gate, nothing can be emitted for that class, yet every earlier allomorph still runs its pattern as a blocking check.
- **Mechanism:** before the allomorph loop of an affix rule, test the recorded allomorph's own MPR gate against the word; if it is closed, return no output. Example: rule `-ti` has allomorphs `-ti` (no gate) and `-ta` (needs class A); analysis of `bakta` recorded the second; for a wildcard root without class A the rule returns at once and never matches `-ti`. An unobserved parse returns at once; a parse with a trace, stats collector or partials still runs the skipped allomorphs so the observer sees them, under `WorkBudget::suspend`, so the work total is the same observed or not (an observer at exactly the work ceiling can latch the cap one reservation earlier: the shape-graph precedent).
- **Where in PanGloss:** `rust/crates/pg-rules/src/morph/synthesis_affix.rs` (`synth_affix_cached`). In C#: `SynthesisAffixProcessRule.Apply`, the loop over `_rule.Allomorphs`.
- **Expected gain:** measured on the prototype, tam, 30 unknown words as one-word requests (callgrind, Linux, provisional): guess parse 3.14 G to 2.24 G instructions (-29%), synthesis 2.46 G to 1.56 G (-37%), pattern matching 838 M to 250 M (-70%). Request wall time -10% to -14% on a loaded box (diagnostic).
- **Parity risk:** low: output is pushed only when the matching allomorph is the recorded one, so a closed gate on the recorded allomorph means an empty result whatever the earlier allomorphs do. Identity: 0 differences on tam (2,000 words) and swh (435 words), with and without a limit. Work units fall, so a word that is capped today may finish; every grammar must be swept.
- **Memo/cache?** no. **Prior art:** [recorded-allomorph-replay](#recorded-allomorph-replay) (the same fact before synthesis starts); sillsdev/machine already ends the loop after the recorded allomorph.
- **Issues:** sillsdev/PanGloss#1271, PR #1286; sillsdev/machine#697. **Next step:** the four landing steps, with a Windows instruction count on `stems` requests.

### one-pass-wildcard-synthesis
- **Status:** in-progress (plan r4 approved 2026-12-14; shared allomorph walk #1293 merged 2026-12-19; lane type #1291 open). Order: the test-only identity harness, L1 and the shared rule cache (#1280, merged) first, then S1, then the S0/S2a/S2b/S3 stack, which merges only after a tam gain of at least 25% and identity on every grammar swept. The gate reports the corpus set and vern's synthetic set (report 28, section 1).
- **Blowup it targets:** after stems-recorded-allomorph-gate, synthesis is still 1.56 G of a 2.24 G guess parse per 30 unknown tam words, and it repeats the same pattern matches and rewrites once per class on the same shape: 720 words produced for 95 distinct ones (7.6x).
- **Mechanism:** synthesise each analysis word once, carrying the ordered set of classes still alive on it (lanes). Work that reads no class feature (a pattern match on the shape, building a rule's output, a rewrite for a given set of eligible subrules) runs once per bundle. Every decision that reads a class feature (rule and allomorph MPR gates, syntactic-feature unification, template eligibility, the first-match choice, the validity check) is made per lane, and lanes separate only when their decisions lead to different work. Dedup subtracts lanes, so each lane keeps its own first-wins result. The invariant: each lane's words equal the per-class run's words, field by field and in order.
- **Where in PanGloss:** `rust/crates/pg-rules/src/word.rs`, `rust/crates/pg-rules/src/morph/` (the three synthesis rule loops), `rust/crates/pg-rules/src/stratum/synthesis.rs`, `rust/crates/pg-rules/src/rewrite/synthesis.rs`, `rust/crates/pg-rules/src/cascade.rs`, `rust/crates/pg-parse/src/morpher/parse.rs`. C#: none; the result must equal running `Morpher.Synthesize` once per class.
- **Expected gain:** estimate. A probe on the prototype counted 4,582 class syntheses for 308 distinct shared runs on tam (14.9x; pattern matches 36x, rewrites 8.2x) and 19,844 for 851 on swh (23.3x), with 18 of 60 swh words cut by the deadline. The plan expects synthesis at 0.45 G to 0.6 G and the guess parse at 1.05 G to 1.2 G per 30 tam words; the share of work that stays per lane (assumed 20% to 30%) is not measured. The guess is only part of a request, so the request-level gain is smaller.
- **Parity risk:** high. A class gate on an allomorph or subrule chooses which one wins, so it may never be relaxed or merged across lanes (see [stems-relaxed-dead-word-probe](#stems-relaxed-dead-word-probe)). Known traps from the review: a template's pass-through of an input with no output is per lane; a lane's fields must be written to every morph record that carries the root; lane-level work must add no budget charge that a per-class run does not make. Evidence must be a differential test against single-lane runs on real grammars, comparing ordered lists, and a check that no word goes from complete to cut.
- **Memo/cache?** no: shared results live inside one rule call on one bundle; nothing is keyed by word or request.
- **Prior art:** Maxwell and Kaplan 1989, contexted constraints: a step that applies to part of a context must keep the rest's prior fact (https://aclanthology.org/W89-0203.pdf). Wong et al. 2018, variational execution: split only where an alternative changes control or data, validate against brute force, and it beat brute force on 3 of 7 programs (https://arxiv.org/pdf/1809.04193). Oepen and Carroll 2000: a merge key must hold all that later steps read (https://aclanthology.org/A00-2022.pdf). No source treats exact first-match choice under sharing.
- **Issues:** sillsdev/PanGloss#1271. **Next step:** implement in the plan order; measure the per-lane share and the live bundles per rule on swh before the slices that cannot be used alone are merged. Full record: `docs/research/spellcheck/28-stems-guessing-and-shared-synthesis.md`.

### suggest-phonetic-tier-cost
- **Status:** measured, cause found (2026-12-14: Windows instruction counts on PR #1229 head f97bd3f7a; Linux diagnosis, status PARTIAL; the PR is held).
- **Blowup it targets:** `suggest` with phonetic tiers 0.5 and 1.5 on, at edit distance 2 on tam: +34.43% per request and +46.88% build and load, on 3 requests (4 typos). Candidates tried rose from 981,930 to 996,365 (+1.5%) and verified candidates from 2,290 to 2,868 (+25%); each verification is a parse.
- **Mechanism:** observation (Linux, diag-1229-e2): nothing is built eagerly. `Session::phonetic_pairs` is a OnceLock and the pair data is already lazy, so there is no load-time build to move; the +46.88% build and load is request 0 itself, which sits inside that window (tam edit 1 build and load is +0.0% to +0.9%). The cost is the tier 1.5 mixed list: every tier-0.5 parent times about 700 edit-1 neighbours on tam. Neither the 64 cap nor the 256 cap bounds it, and it goes through the per-candidate screen because `drop_ball()` runs first. Tier 1.5 ranks above edit 2, so an answer-identical search must try every mixed word before the first edit-2 word. On an early-stop request the tier adds +722 tried and +380 verified (3,573 and 1,652 against 2,851 and 1,272); a request that exhausts edit 2 pays about +1%. Not reproduced: the Windows split between screen and verify, and the Windows magnitude (the Linux request adds +9.4% of load plus request, callgrind).
- **Where in PanGloss:** `rust/crates/pg-service/src/candidates.rs`, `rust/crates/pg-service/src/ops/suggest.rs`. C#: none.
- **Expected gain:** unknown until measured on Windows. Context: edit 1 costs +0.79% (tam), +0.09% (sme) and +0.56% (swh), and with `phonetic: false` every run is within +0.12% with identical answers, so the cost is in the tiers.
- **Parity risk:** none for parses; `suggest` order is a contract, so any change must keep `(tier, cost, word)` order. A cap on the mixed list can drop a real suggestion and changes answers.
- **Memo/cache?** no. **Prior art:** none read.
- **Issues:** sillsdev/PanGloss#1188, PR #1229. **Do not re-propose:** lazy generation of the mixed list on the no-table path (already lazy; saves 0 on a request that stops in edit 2, design-1229-lazy) and build-on-first-use of the pair data (already lazy). Exact-lazy cannot remove the cost, because tier 1.5 ranks above edit 2; it only helps when `maxSuggestions` fills inside tier 1.5, and none was seen in the sample.
- **Next step:** (1) the answer-preserving lever: keep the edit-2 ball for the mixed tier when every pair side is one letter (such a word is within edit 2 of the typo, so the ball decides it cheaply); the predicate must be exact, since a multi-letter side or a deletion pair would lose real answers. (2) A lazy path for the cost-table mixed list (`mixed_costed` is eager), measured. Rerun the Windows tam edit-2 counts with a per-tier counter. If the cost is still over 10%, it goes to the owner as options, the cap (256, best by cost then parent rank, reported when cut) being one that changes answers.
### stems-class-groups
- **Status:** rejected (2026-12-14): 267 groups for 295 classes on one grammar, a saving under 10% (28/295 = 9.5%, derived; PanGloss #1271).
- **Blowup it targets:** one synthesis per inflection class per analysis word on the `stems` guess path.
- **Mechanism:** at load, project every class onto the MPR and syntactic features that any synthesis gate reads, group classes with equal projections, and synthesise once per group.
- **Where in PanGloss:** `rust/crates/pg-lexicon/src/runtime.rs` (the wildcard roots). C#: none.
- **Expected gain:** none: on the one grammar measured (a single data point, 267 groups for 295 classes, 90.5%, report-1271, 2026-12-14) the static projection separates nearly every class; the other grammars were not measured.
- **Parity risk:** none (exact), which is why it was tried first.
- **Memo/cache?** no. **Prior art:** none. **Issues:** sillsdev/PanGloss#1271.
- **Next step:** none. Classes that a static test tells apart often behave alike on one word; [one-pass-wildcard-synthesis](#one-pass-wildcard-synthesis) uses that.

### stems-relaxed-dead-word-probe
- **Status:** rejected (2026-12-14): unsound. Answers differ on 49 of 435 words on swh, where both runs are deterministic; 41 of 315 on tam and 420 of 500 on sme, which also include deadline-cut words (PanGloss #1271).
- **Blowup it targets:** 84% of class syntheses on the guess path produce nothing.
- **Mechanism:** synthesise each analysis word once with every class gate open, and skip the per-class runs when that probe yields nothing, on the claim that the probe's result is a superset of every class's.
- **Where in PanGloss:** `rust/crates/pg-parse/src/morpher/parse.rs` (the guess branch). C#: none.
- **Expected gain:** not measured; the identity sweep failed first.
- **Parity risk:** fatal. The superset claim is false: a gate chooses among disjunctive alternatives. With the gate open an earlier allomorph or subrule matches and ends the choice, where a class with the gate closed goes on to a later one. Example: rule R has allomorphs `-da` (needs class feature F) and `-ta` (no gate), both matching stem `mok`; analysis of `mokta` recorded the second; a class without F yields `mokta`, but the open-gate probe applies `-da`, stops, and reports the word dead. The same holds for the first eligible subrule of a rewrite rule and for the validity check's disjunctive re-test.
- **Memo/cache?** no. **Prior art:** none found that states the rule; it is the first-match commitment of ordered choice (Ford 2004, https://pdos.csail.mit.edu/~baford/packrat/thesis/thesis.pdf).
- **Issues:** sillsdev/PanGloss#1271. **Next step:** none. Do not relax, reorder or batch an allomorph-level or subrule-level gate; `docs/research/pg-rules-synth-gate-order-design-notes.md` carries the same warning.

### recorded-allomorph-first
- **Status:** rejected (2026-12-14): synthesis 1.56 G to 1.50 G instructions, while pattern matching rose from 250 M to 260 M (PanGloss #1271; callgrind, tam, 30 unknown words).
- **Blowup it targets:** pattern matches of the allomorphs that precede the recorded one.
- **Mechanism:** run the recorded allomorph's pattern first; if it does not match, nothing can be emitted, so skip the earlier ones.
- **Where in PanGloss:** `rust/crates/pg-rules/src/morph/synthesis_affix.rs`. C#: `SynthesisAffixProcessRule.Apply`.
- **Expected gain:** none worth the code: when the recorded allomorph does match it is run twice, which cancels the saving.
- **Parity risk:** low (same argument as stems-recorded-allomorph-gate). **Memo/cache?** no. **Prior art:** none.
- **Issues:** sillsdev/PanGloss#1271. **Next step:** none.

### stems-lazy-class-synthesis
- **Status:** rejected: no isolated measurement (the default request asks for every class, so trying classes later saves no work).
- **Blowup it targets:** one synthesis per inflection class per analysis word.
- **Mechanism:** order classes by prior likelihood and stop when enough stems are found or the deadline arrives.
- **Where in PanGloss:** `rust/crates/pg-parse/src/morpher/parse.rs`, `rust/crates/pg-service/src/ops/stems.rs`. C#: none.
- **Expected gain:** none on the default request. The owner's rule for `stems` is the complete ranked list; a limit is optional, and the early stop it allows never fired on tam, where a word has fewer than five stems. The deadline already ends work with an incomplete answer, which lowers latency and not total work.
- **Parity risk:** none as a reordering; dropping classes would break the complete-list rule. **Memo/cache?** no.
- **Prior art:** guessers rank a complete candidate set and never prune it by rank (Ahlberg, Forsberg and Hulden 2014, https://aclanthology.org/E14-1060/).
- **Issues:** sillsdev/PanGloss#1271. **Next step:** none unless the complete-list rule changes.

### synthesis-template-walk-index
- **Status:** parked, measured (2026-11-27 owner stop); design ready, not started.
- **Blowup it targets:** every synthesis candidate scans all templates to find a rule's stratum and visits every rule of every slot: synthesis work that no rule object owns (47% to 72% of synthesis work on the three heavier words measured, 36% on the lightest).
- **Mechanism:** a load-time rule-to-stratum table and per-template rule positions; steps charged as before.
- **Where in PanGloss:** `rust/crates/pg-rules/src/stratum.rs` (`owning_stratum`, `synth_slots_generic`). In C#: `SynthesisAffixTemplateRule.ApplySlots`.
- **Expected gain:** measured walk overhead up to 8% of run instructions on mid-weight words; work unchanged.
- **Parity risk:** low; compounding slots keep the old walk. **Memo/cache?** no. **Prior art:** PanGloss #66 (the analysis-side slot sharing). **Issues:** PanGloss #573.
- **Next step:** slice (a), a byte-identical work-column check, after the #535 PR is up (same file).

### pending-rule-once-per-word
- **Status:** in-progress (PanGloss #573). 2026-11-27 parked, measured; 2026-12-31 [census](#2026-12-31-synthesis-census) over the 10% gate.
- **Blowup it targets:** in an unordered stratum the pending rule is re-applied to the same word once per template (4.7 to 5.6 times inside one variant).
- **Mechanism:** a call-scoped cell holding the result of applying the pending rule to the input word; templates take clones. No key and no lifetime beyond the call.
- **Where in PanGloss:** `rust/crates/pg-rules/src/stratum/synthesis_slots.rs` (`PendingRuleCell`). In C#: `SynthesisAffixTemplatesRule.Apply`.
- **Gain:** -13.9% (swh), -8.6% (mbugwe), -4.5% (sena) parse instructions; at most +0.13% on the grammars with no gain ([census](#2026-12-31-synthesis-census)).
- **Parity risk:** medium: per-template final flags, trace and stats per attempt must be replayed per template.
- **Memo/cache?** no (scoped to one call). **Prior art:** machine#601 row 29 (a rule-level memo, rejected as a memo). **Issues:** PanGloss #573.
- **Next step:** file the Machine issue, then the PR. The cell holds one application on the unchanged template input, exists only when two templates list the pending rule, charges its steps again on reuse, and is off under a trace or a statistics run.

### synthesis-prefix-table
- **Status:** parked, idea (2026-11-27 owner stop); blocked on an owner decision and on recorded-allomorph-replay.
- **Blowup it targets:** variants of one word share rule prefixes (3x to 4.8x, measured) and pre-phonology shapes (3x to 5.3x, measured before recorded-allomorph-replay, so the factors will shrink).
- **Mechanism:** word-scoped keyed tables for rule prefixes and phonology results, a hard cap, drop-all on overflow.
- **Where in PanGloss:** `rust/crates/pg-parse/src/morpher.rs` (the synthesis loop). In C#: `Morpher.SynthesizeSequential`.
- **Expected gain:** unmeasured after recorded-allomorph-replay.
- **Parity risk:** high: the key must hold every field synthesis reads.
- **Memo/cache?** yes: needs owner approval (a capped, word-scoped table). **Prior art:** machine#584, machine#601 row 6. **Issues:** PanGloss #573.
- **Next step:** measure the remaining sharing after recorded-allomorph-replay with the death-census counter, then ask the owner only if it is still large.

### synthesis-trail-replay-of-syntactic-state
- **Status:** rejected: 0 of 17,489 censused heavy-grammar variants die on a syntactic-feature or template-order check (death census).
- **Finding:** a Sena-like grammar does (41 of 49 variants) but synthesis is 2.5% of that word's work (8,520 of 336,759). **Next step:** none. **Memo/cache?** no.

### synthesis-whole-variant-dedup
- **Status:** rejected: 12,127 of 12,127 variants distinct by (root shape, trail) on one heavy word (death census; machine#584 found 11% exact duplicates elsewhere).
- **Finding:** unlike the alternative-level duplicates behind [synthesis-input-dedup](#synthesis-input-dedup), nothing is left to merge at variant level. **Next step:** none. **Memo/cache?** yes.

### synthesis-length-bound
- **Status:** rejected: no isolated measurement (already unsound in machine#601 Gate A; no new evidence).
- **Finding:** a surface-length or segment-count bound before synthesis rejects valid parses. **Next step:** none. **Memo/cache?** no.

### allomorph-validity-before-phonology
- **Status:** rejected: only 5% to 6% of variants reach phonology on heavy words, so there is little to move (death census).
- **Finding:** `Allomorph.IsWordValid` reads the final shape, so the check cannot move before phonology. **Next step:** none. **Memo/cache?** no.

### synthesis-factored-alternative-product
- **Status:** rejected: no isolated measurement (needs the keyed table of synthesis-prefix-table; no call-scoped form found).
- **Finding:** keeping the alternative product factored through synthesis needs a keyed table, so it is the same owner decision. **Next step:** none. **Memo/cache?** yes.

### Rejected 2026-11-27 research (do not re-propose)
From the exponent-clamping and graph-sharing research drafts of 2026-11-27. Each died on reasoning from the code and the cited measurements; none was built. Restate one only with new evidence. Every bullet starts with its status in the form `rejected: <number> <unit> (<source>)`, or `rejected: no isolated measurement (<reason>)` where none exists.
- **Full Thompson / Pike VM / lazy DFA swap (RE2 line):** rejected: 2.3x more traversal instances and arc checks down only 1.6% for the capture rebuild (machine#596). The visited set already is memoised search; DFA and Pike drop captures or keep one thread, but HermitCrab needs every match with its captures.
- **Plain Earley or packrat for patterns with optionals:** rejected: no isolated measurement (the same table as the visited set plus a grammar conversion; no new pruning).
- **Interval or set representation of match choices replacing enumeration:** rejected: no isolated measurement (already realised as canonical tilings, divergence 130; a wider form changes the multiplicity C# enumerates).
- **(State, position) dedup ignoring registers:** rejected: 112 of 20,000 fuzz cases differ (machine#594).
- **Bidirectional search over rule unapplication:** rejected: no isolated measurement (needs synthesis-side states to meet; confirmation already does that, and enumeration-order parity is hard).
- **Constraint arc consistency over slot fillers:** rejected: no isolated measurement (the constraints are per-segment unary, so it is the existing required-slot look-ahead, machine#575).
- **Aho-Corasick prefilter on affix edges:** rejected: 0 work steps saved (edge-segment prefilter, machine#564); the root-substring form is [root-substring-prune](#root-substring-prune).
- **Iterative deepening or best-first under the work cap:** rejected: no isolated measurement (changes which partial result a capped word returns and its order; C# throws instead; a policy change, not an exact clamp).
- **Unbounded copy models (two-way transducers, finite-state bimachines):** rejected: no isolated measurement (no gain for a parser matching a given surface word; FST-backend territory).
- **HFST, foma, XFST, SFST, Kimmo, PC-PATR techniques (flag diacritics, compile-replace, two-level):** rejected: no isolated measurement (FST-backend, out of scope; the register-based form is [online-copy-length-guard](#online-copy-length-guard)).
- **Packed forest as the whole search (GLR, CYK, Earley chart):** rejected: no isolated measurement (those share by input span; our states are rewritten shapes with no span index; the useful part, OR/AND packing with graft on unpack, is kept in state-tabled-continuations).
- **E-graphs and equality saturation:** rejected: no isolated measurement (there are no rewrite equalities to saturate; parity needs every duplicate, which an e-class would erase).
- **BDDs or ZDDs for sets of feature structures:** rejected: no isolated measurement (the cost is not set algebra; the structures are small, interned and bit-laned; subsumption packing is separately rejected with a number, see [subsumption-packing-of-analysis-shapes](#subsumption-packing-of-analysis-shapes)).
- **XFST/foma/HFST composition of the cascade (Kaplan and Kay 1994):** rejected: no isolated measurement (loses per-rule provenance, trail order and duplicate counts; FST-backend work; lexicon minimisation is already the root trie; Grammatical Framework parses context-free grammars).
- **Generic (State, position) dedup of NFA traversal:** rejected: 112 of 20,000 fuzz cases differ and 2.3x more instances (machine#594, #596).
- **Reversible rewriting for meet-in-the-middle pruning:** rejected: no isolated measurement (an FST-style backend, out of scope; the branch census measures that ceiling). The other half of this bullet, a lexicon-derived viability automaton, was re-opened on 2026-12-21 as [screen-guided-parse](#screen-guided-parse): the automaton now ships as the screen.
- **LRU or eviction memos, adaptive disable, store-on-second-arrival:** rejected: peak memory identical to within 2 bytes across a 20x spread in eviction count (memo-eviction-tuning.md; analysis-memo-explosion.md).

Not a dead end, listed so nobody re-proposes it: shape graph, shape and feature-structure interning, difference-stored alternatives and streaming sinks are done.

## synthesis-rewrite-carry
- **Status:** parked, measured. 2026-11-27 measured; parked the same day: -4.28% instructions on one grammar and about 0 elsewhere does not justify new retained per-word state whose invalidation is untested.
- **Blowup it targets:** every phonological rewrite rule in the stratum loop re-copied the word's working shape and rebuilt its segment list, even when the previous rule left the form untouched.
- **Mechanism:** the loop owns one `RewriteCarry` (one working copy of one shape and optionally its segment list) and passes it to each rule call; a call that rewrites empties it, and the loop empties it after any applied rule and on a character-table change. An earlier revision also hoisted each rule's word-independent data into the compiled rule cache and keyed the carry by shape allocation; that gave -13.2% on Mbugwe but was dropped for the keyless design.
- **Where in PanGloss:** `pg-rules/src/rewrite.rs`, `pg-rules/src/stratum.rs`. Branch `synth-rewrite-prep-535`, closed draft PR #566.
- **Expected gain (measured):** Linux callgrind, total instructions, small lists, keyless build against origin/main b40704d28: Mbugwe 1,728,600,419 to 1,654,651,905 (-4.28%), Tamil base 2,224,929,522 to 2,224,097,801 (-0.04%), Sena 764,151,732 to 763,706,934 (-0.06%). `synthesize_sites` inclusive share on Mbugwe 26.26% to 16.33%.
- **Parity risk:** identity clean. Ten lists byte-identical with work columns (Aweti full and at `--work-cap 20000`, Indonesian, Tamil p145 cap24, Amharic, Mbugwe every 10th and at `--work-cap 200000`, Tamil base every 20th, Sena, Swahili every 20th); `parse_compare --multiset` every word byte-exact; conformance 3280 passed; preland 8 checks, 0 failed.
- **Memo/cache?** No cache, but retained state: one slot per word, one extra shape copy, carried across rule calls. It needs owner approval as a carry. The gap that parked it: the loop's clear after an applied rule (`stratum.rs`) can be removed with the pg-rules suite still green; only identity, conformance and `debug_assert`s cover it.
- **Prior art:** none needed.
- **Issues:** sillsdev/PanGloss#535, PR #566.
- **Next step (what would revive it):** a cheaper design with no retained state, or a grammar where `synthesize_sites` dominates total work (it is 26% on Mbugwe and inlined or small on Tamil base and Sena). Still owed had it gone on: Windows instruction-compare, retune-parser-work, the remaining all-grammars sweep.

## split-class-one-constraint
- **Status:** landed (#1889, merged 2026-12-29; #1873). Earlier: in-progress (#1873); measured 2026-12-27 on Linux, work steps and callgrind, provisional.
- **Blowup it targets:** identity is one 63-bit word per 63 character definitions, so a segment natural class with members in two words compiled to an alternation of two constraints. Each test ran twice, and a repeat over the class doubled the paths at each position.
- **Mechanism:** one nondeterministic arc (`ArcInput::AnyOf`) and one binding-walk node (`AgreementNode::AnyOf`) accept a segment that satisfies any of the rows. The determinized automata still get one branch per row.
- **Where in PanGloss:** `pg-fst` (`compile.rs`, `nfa.rs`, `fst.rs`), `pg-rules` (`bridge.rs`, `rewrite/agreement.rs`). C#: `SegmentNaturalClass.cs` builds one feature structure for the class, so there is nothing to change upstream.
- **Expected gain:** measured, Turkish grammar with characters added to push its table past 63: steps 4,935,667 to 3,738,543 on 481 words (3,478,969 unsplit); instructions 388.5 M to 343.8 M on 60 words (308.4 M before / 309.0 M after unsplit; digits+hyphen 464.5 M to 419.9 M). Gate grammars: Amharic steps -2.3%, instructions -1.24%; six others unchanged in steps, within +0.14% in instructions.
- **Parity risk:** the rows share feature lanes, variables and commands, so the second branch only repeated instances. The old alternation also tried one row over every position before the other, which by accident bound an alpha variable from a farther segment and kept readings that one constraint would lose. Analysis now tries each distinct left-environment binding (`docs/divergences/150-analysis-tries-the-next-environment-binding.md`, sillsdev/machine#745), so no reading is lost. That also finds words hc.dll parses that PanGloss missed on a table of any size, because its first match is not always the one PanGloss tried first.
- **Memo/cache?** no.
- **Prior art:** C# HermitCrab's one constraint per natural class.
- **Issues:** sillsdev/PanGloss#1873, #1842.
- **Next step:** whether the determinized affix automata can take the same single test.

## multi-msa-pair-gate
- **Status:** landed (PR #587, closes #584). Every-grammar sweep at head 84ef49237 against main 36dbfff2e: 369 grammars, 450,277 of 450,277 words IDENTICAL under `--multiset`, plus a lowered work-cap pass over 13 lists with all 9,172 capped words' partial signatures equal.
- **Blowup it targets:** an affix with several equal MSAs compiles to sibling rules; analysis carries each sibling through the search although synthesis rejects the outer rule at its required-feature gate for every root.
- **Mechanism:** a static per-grammar table of dead adjacent affix pairs (`pg-rules/src/pair_gate.rs`) drops the pair at the stratum before the next unapplication. Where no pair is dead the cost is one emptiness check per parse.
- **Where in PanGloss:** `pg-rules/src/pair_gate.rs`, `cache.rs`, `stratum.rs`.
- **Expected gain (measured, Linux work steps, provisional, not time):** Real grammars at default caps: Swahili 1,589,991,343 to 1,588,147,335 (-0.12%), Tamil p145 and p147 -0.02%, Tamil base -0.00%, Mbugwe +0.08% (TIMEOUT and MEMCAP rows make its total load-dependent), Indonesian, Amharic, Aweti, Sena, Cebuano, Tamil core unchanged. Conformance grammars 11,977,724 to 11,975,966 (-0.015%); largest mover `edge-cases/morphotactic-attribute-breadth` -7.5%.
- **Parity risk:** no analysis changed in the sweep. The pair is dropped only when a single group fails for every allomorph of the outer rule; anything undecidable leaves the pair alive.
- **Memo/cache?** No: a static table built from the grammar.
- **Prior art:** none needed.
- **Issues:** sillsdev/PanGloss#584, PR #587.
- **Next step:** Windows instruction-compare for the speed claim (this sweep gives work steps only).

## group-close-eager
- **Status:** landed (#831 for #824, merged 2026-12-04). sme-uni500 and swh-uni500, `batch --threads=1 --work-columns`, main against branch: every word's status and work identical (sme 74,143,899, swh 5,590,693).
- **Blowup it targets:** none. A cost-accounting fault: the capture-group close table (`Fst::group_close`) was a lazy `OnceLock`, so the first word to reach `group_end_mask` paid its allocations and a word's work count depended on word order.
- **Mechanism:** the table is built in `optimize()` with the tail-loop table, one entry per group, so no traversal builds anything (`pg-fst/tests/cost_order_independent.rs`). Name lookup is a linear scan of the group list, which is small.
- **Where in PanGloss:** `pg-fst/src/fst.rs`, `optimize.rs`.
- **Expected gain (measured):** no work change. Peak RSS on a 5-word sme run +0.6%, tam about -1%; wall time within noise.
- **Parity risk:** none: `compute_group_close` is unchanged and runs for the same groups.
- **Memo/cache?** No: a table built with the automaton, not on first use.
- **Prior art:** #808 did the same for `tail_loops`.
- **Issues:** sillsdev/PanGloss#824.
- **Next step:** none.

### compound-nonhead-productivity-walk
- **Status:** landed (#892, merged 2026-12-07; PanGloss #890). Not a memo or cache.
- **Blowup it targets:** a compound rule with a non-head exception feature (FieldWorks writes it from the non-head MSA's productivity restriction) is unapplied once per partly stripped form of the word. The first-member walk (compound-first-member-search) kept every noun root whose syntactic features fit, and the exception feature was tested only after the split had been traversed and the root searched. A grammar whose nouns mostly lack the feature pays the head traversal for every such noun, once per stacked affix.
- **Mechanism:** the root-trie eligibility bits are keyed by (stratum, syntactic requirement, productivity restriction) and an entry counts only if it unifies and shares a feature with the restriction (`MprSet::compound_match`, the test `resolve_found_non_head_roots` applies afterwards). A recorded parse (trace sink or observer) replays the subrule with the restriction left out, work suspended, so the refused roots and dropped splits are named as before and a recorded parse spends what an unrecorded one does.
- **Where in PanGloss:** `rust/crates/pg-parse/src/morpher.rs` (`build_non_head_eligible`, `MorpherLookup::eligible_prefix_ends`), `rust/crates/pg-rules/src/morph.rs` (`non_head_prefix_walk`, `ana_compound_subrule`), `rust/crates/pg-rules/src/stratum.rs` (`NonHeadLookup::eligible_prefix_ends`). In C#: `AnalysisCompoundingRule.cs`.
- **Expected gain:** measured with `pangloss batch --threads 1 --work-columns` on one tam grammar word, 11.04M to 9.84M steps (-10.9%); the word's first member passes the exception feature, so the rest of its cost is real splits (3,145 compound attempts, 2,746 outputs). On `compound-nonhead-prod-restriction` a refused first member costs 678 steps before and 310 after on a three-suffix word. Gain grows with the share of nouns that lack the feature.
- **Parity risk:** none by argument: a first member is dropped by the walk only when the search would return roots that all fail the same two gates (`is_unifiable` and `compound_match`) for the same entries. Gate statistics (`CompoundMpr`) are no longer recorded for roots the walk drops.
- **Memo/cache?** no. One more eligibility table per distinct restriction, built at load with the existing ones.
- **Sweep (2026-12-07):** `sweep.ps1` over the seven manifest grammars (indonesian, sena, amharic, aweti, mbugwe, tam, swh; 22,044 words): 0 lost, 0 gained, 0 reordered, 0 capped, and work steps equal word by word (none of them sets a non-head exception feature, so the walk is unchanged there). The gate in `compound_nonhead_prod_restriction_gate` covers head-last, head-first, a two-feature restriction and the traced replay; the Tamil lane grammar is the one measured above. `CompoundMpr` rows count only in `pangloss stats` diagnostics; keeping them for dropped roots would need a second recorded replay of the rule, so they are best-effort.
- **Prior art:** compound-first-member-search (#437, #631, #673, #691).
- **Issues:** sillsdev/PanGloss#890. No Machine port: `AnalysisCompoundingRule.Apply` already tests the non-head MPR features per split before head analysis (sillsdev/machine#675, closed as not planned); the late check was PanGloss-only.
- **Next step:** the remaining cost of a permitted first member is the head traversal (about 3.1k steps per attempt, 18 matches against 6 eligible ends on the tam word): stop expanding the first-member loop past the last eligible end.

### wildcard-shares-rule-cache
- **Status:** landed (PanGloss #1280, merged 2026-12-14; part of #1271, lever 2 of `design-1271`). Not a memo or cache of answers.
- **Blowup it targets:** `SuppliedLexiconRuntime::wildcard_morpher` built a second `Morpher`, and `Morpher::new` runs `RuleCache::build`, compiling every matcher FST again. Every lexicon revision paid it twice, so the first `stems` after each added stem carried the extra build.
- **Mechanism:** the wildcard parser is built from the revision's base parser (`EngineConfig::build_with_overlay_sharing`) and holds the same `Arc<RuleCache>`. The cache is a function of the grammar and the config's switches only, and both parsers get the same `Arc<Grammar>` and config. Nothing is keyed on a word or outlives the revision: a revision change builds a new base parser, so a new cache, and the old one drops with its parser.
- **Where in PanGloss:** `rust/crates/pg-lexicon/src/runtime.rs` (`wildcard_morpher`), `rust/crates/pg-parse/src/morpher.rs` (`new_with_overlay_sharing`), `rust/crates/pg-parse/src/engine_config.rs`.
- **Expected gain:** 1.11 G instructions (about 0.3 s native) per lexicon revision on tam; no per-word change.
- **Parity risk:** none by argument; identity run of `stems` on tam (2,000 words) and swh (435 unknown words) at limit 5 and unlimited: see the PR.
- **Memo/cache?** a build-once artifact per revision, shared; no cross-request memo.
- **Next step:** none; lever 3 is [one-pass-wildcard-synthesis](#one-pass-wildcard-synthesis), approved.

## compound-rows
- **Status:** landed (#1693).
- **Idea:** within one word, keep the splits a compounding rule found on a shape and read them when the same rule meets an equal shape.
- **Blowup it targets:** on North Sámi, most compound-rule attempts repeat a shape the rule has already split in that word.
- **Where in PanGloss:** `pg-rules/src/morph/split_memo.rs`, `analysis_compound.rs`. In C#: `AnalysisCompoundingRule.Apply` (sillsdev/machine#653).
- **Parity risk:** none intended; it drops no branch. Readings are compared with the switch off by `pg-parse/tests/compound_rows_gate.rs`.
- **Memo/cache?** yes, approved (standing approval 2026-12-21, exception 7 in `docs/development/memoization-exceptions.md`). The row for [compounding-rows-with-filter-key](#compounding-rows-with-filter-key) is the shape-graph form of this; here the lexicon filter is fixed for the parse that owns the memo, so it needs no key part.
- **Issues:** sillsdev/PanGloss#1685.
- **Open gap:** no conformance fixture makes two parent paths share a row. The three-stem compounds added to `fieldworks-compound-rules` in fpc a6daf2f, newer than the `conformance.commit` pin, read the same with rows on and off but reuse none. Seven of the 35 grammars with a compounding rule at the pin reuse rows by chance of their rules.
- **Next step:** measure the rule mask (affix and compound rules that found nothing on a shape) on top.

## affixed-non-head-filter
- **Status:** landed (PR #1678, merged 2026-12-24; #934 closed).
- **Blowup it targets:** a compound rule that sets `inflectBeforeCompounding` or `deriveBeforeCompounding` unapplies every allowed affix, up to two deep and a third time for the cap, on every split of every analysis state.
- **Mechanism:** one walk of the root trie and a trie of the affixes' segments say where a first member can end and which affix is outermost. Chains of affixes that cannot give the rule's part of speech are dropped. A member is synthesised alone before its head is analysed. One parse keeps its answers by first-member shape.
- **Where in PanGloss:** `pg-rules/src/morph/affixed_filter.rs`, `affixed_memo.rs`, `affixed_non_head.rs`; `pg-parse/src/root_trie.rs` (`root_ends`). In C#: none, hc.dll takes only a bare root.
- **Expected gain:** measured on 100 words of a large suffixing grammar with one rule flagged: inflect 34.21M to 27.88M work steps, derive 35.85M to 27.88M, against 28.39M with no option; on 582 words of a small fusional grammar with its noun template opened 658.8M to 8.04M, against 6.72M.
- **Parity risk:** none with the options off. With one on, readings are compared with the switch off by `pg-parse/tests/affixed_nonhead_filter_gate.rs`; the argument is in `docs/research/affixed-non-head-lexicon-filter.md`.
- **Memo/cache?** yes, approved (standing approval 2026-12-21, exception 6 in `docs/development/memoization-exceptions.md`).
- **Prior art:** the first-member walk of the root trie for bare non-heads, already in the engine.
- **Issues:** sillsdev/PanGloss#934, #905.
- **Next step:** replay head analyses that differ only in their affixed non-head once (`CascadeTwins::group`); a stress grammar still costs 1.31x there.

### merge-equivalent-allomorphs
- **Status:** Phase 1 landed (PR #2084, `cd384260b`, merged 2026-12-31; PanGloss #1951 — homophonous roots merged and expanded post-synthesis) and A/B measured 2026-12-31 on `ceb`. **Phase 2 rejected** (0/443 = 0.00% equivalent standalone non-template affix rules across all 13 grammars; 0/294 across the 6 live grammars). Audit summary: [2026-12-29-machine-maxwell-optimization-audit.md](../2026-12-29-machine-maxwell-optimization-audit.md).
- **Blowup it targets:** homophonous roots across distinct `LexEntry` objects (same stratum, shape, syntactic FS, MPR features, stem name, boundness and environments, with no family or co-occurrence participation) trigger separate `expand_alternatives`, synthesis, phonology, validity and surface-match passes, including on dead candidates. Identical standalone non-template affix rules across distinct rules multiply analysis ordering paths (up to k! for k rules).
- **Mechanism:** at load time, partition functionally equivalent allomorphs (ignoring ID, name and gloss) into canonical representatives plus compact `equivalents` lists, skipping non-canonical entries during search/lookup and expanding only surviving final parses via `ExpandEquivalentAllomorphs` (enforcing unmerged per-rule `MaxApplicationCount`). Split into two phases: **Phase 1** merges homophonous roots across distinct `LexEntry`s for head lookup only (avoiding `Linear` rule-ordering, `MergedMaxApplicationCount` and non-head compounding complexity); **Phase 2** merges standalone non-template affix rules (gated behind a census and restricted to `Unordered` strata or adjacent `Linear` rules). Excludes entries with `family.is_some()`, co-occurrence `Others` references, non-free-fluctuating disjunctive siblings, overlay-touched canonical groups, and traced/filtered/stats/partial runs.
- **Where in PanGloss:** `pg-rules/src/grammar_facts.rs` (built in `RuleCache::build`), `pg-parse/src/morpher/lookup.rs` (`lexical_lookup_filtered`), `pg-parse/src/morpher/parse.rs` (expand final `matches`). In C#: `Morpher.cs` (`MergeEquivalentAllomorphs`, `ExpandEquivalentAllomorphs`, `LexicalLookup`), `AllomorphFunctionalEqualityComparer.cs`, `AnalysisAffixProcessRule.cs`, `SynthesisAffixProcessRule.cs` on `sillsdev/machine` `origin/mergeEquivalentAllomorphs` (`35cffd4a`).
- **Expected gain:** measured 2026-12-31 on `ceb` (`switch-from-3979a5a355/project/ceb.fwdata`, `grammarDigest` `sha256:1dfaa33ab7bfe740733f430119e0284599a4f41c2123b0ddfd10919b22860fc9`, same-commit `03d24040d` fat-LTO release binaries with vs without temporary `PG_EQUIV_ROOT_AB_OFF=1`, `--threads 1 --work-cap 2000000`):
  - Full corpus (`all-words.txt`, 52,624 words: 52,617 parsed, 7 skipped digit tokens, 0 capped, 0 timed out): `work_steps` 397,962,467 -> 388,368,631 (**-2.41%**; 9,369 words = 17.81% improved, 43,255 unchanged, **0 worse**); on the 9,369 improved words, `work_steps` -7.33% (median -7.55%, p10 -22.63%, min -62.01%) and `cost` -9.56% (median -9.69%, p10 -25.51%, min -55.08%). `pangloss cost-compare`: **`probably better: -3.32% cost over 52617 of 52624 words`** (317,389,684,633 -> 306,843,214,603; parse changes: 0; status changes: 0).
  - Exact JSON reading multisets (`--analyses`): **0 diffs across all 89,755 readings** (1,673 words changed reading order only, expanded siblings appended).
  - Callgrind retired instructions (`rust/tools/instruction-count.ps1`, `parse_word_run` only, 500 uniformly spaced words, 97 improved, -2.10% work steps / -2.95% cost): `before` 2,736,979,394 | 2,736,986,135, `after` 2,670,835,089 | 2,670,839,925 (**-2.42%**).
  - Other live grammars (`tam`, `swh`, `sme`, `tur`, `isl`) were not A/B benchmarked because the Dec 31 census showed only 0.00%-0.04% static collapsed roots and 0.00%-0.02% surviving readings.
- **Parity risk:** low for Phase 1 when excluding `family`, co-occurrence participants, overlays, partials, filters and tracing; confirmed 0 status/sig/multiset diffs across all 52,624 `ceb` words (78 words with repeated form GUIDs in a reading included). Medium for Phase 2 because merging distinct rules across non-adjacent positions in a `Linear` stratum would allow forbidden orderings (must restrict to `Unordered` strata or adjacent `Linear` rules) and `MergedMaxApplicationCount` must be re-checked per original rule on expansion. Unlike [env-split-allomorph-fanout](#env-split-allomorph-fanout) (previously rejected at 0.6% to 2.2% collapse ceiling on within-rule environment splits plus duplicate-analysis count risk) and [state-tabled-continuations](#state-tabled-continuations) (why conditioned twins with different synthesis behaviour cannot be merged in the grammar; `twins.rs` only replays within one battery/step and still synthesises each homophonous root separately), Phase 1 targets functionally identical roots across distinct `LexEntry`s, avoiding affix-merge risks. Phase 2 stays rejected.
- **Memo/cache?** no (load-time equivalence table built once inside `RuleCache::build`; zero per-word memo state).
- **Prior art:** `sillsdev/machine` `origin/mergeEquivalentAllomorphs` (`35cffd4a`, 23 commits, F1-F19, 2026-12-29); contrasts with [env-split-allomorph-fanout](#env-split-allomorph-fanout) and [state-tabled-continuations](state-tabled-continuations.md).
- **Issues:** sillsdev/PanGloss#1951; `sillsdev/machine` `origin/mergeEquivalentAllomorphs` (`35cffd4a`).
- **Next step:** none for Phase 1 (measured and landed; close #1951). Do not revisit Phase 2 without a grammar containing equivalent standalone non-template affix rules.

### analysis-exclude-anywhere-cooccurrence
- **Status:** landed (PR #1960, merged 2026-12-29; PanGloss #1952; upstream parity item on `sillsdev/machine` `origin/master`). Audit summary: [2026-12-29-machine-maxwell-optimization-audit.md](../2026-12-29-machine-maxwell-optimization-audit.md).
- **Blowup it targets:** allomorph and morpheme `Exclude + Anywhere` co-occurrence rules are currently evaluated only at the end of synthesis (`pg-rules/src/validity.rs`), so prohibited affix/root combinations finish analysis, expand alternatives and run synthesis and phonology before being discarded.
- **Mechanism:** two-tier pruning gated on a `GrammarFacts` `has_exclude_anywhere: bool` fast path (zero cost when false) with a compact precomputed per-allomorph/morpheme index (avoiding C#'s per-check `List<>` allocations). **Tier A** checks `Exclude + Anywhere` inside `LookupReplay::is_feasible` on `(alt.root_allomorph, alt.trail)` right after `expand_alternatives`, catching both root-owned and affix-owned prohibitions with no interaction with `ShapeGraph`, `Twins` or `AnalysisStateKey`. **Tier B** checks before FST pattern matching in `analysis_affix.rs` (matching `machine#648` for `hc-whynot`/trace parity), guarded so `ShapeGraph` rows and `AnalysisStateKey`/`Twins` completeness remain sound.
- **Where in PanGloss:** `pg-rules/src/grammar_facts.rs`, `pg-parse/src/lookup_replay.rs` (Tier A), `pg-rules/src/morph/analysis_affix.rs` (Tier B); currently checked only in `pg-rules/src/validity.rs:684,1039,1141,1285`. In C#: `MorphCoOccurrenceRule.cs` (`IsAnalysisWordValid`), `Allomorph.cs` (`CheckCoOccurrenceRules`), `Word.cs` (`UnappliedAllomorphs`, `CheckAnalysisCoOccurrenceRules`), `AnalysisAffixProcessRule.cs`, `Morpher.cs` (`LexicalLookup`).
- **Expected gain:** unmeasured estimate; depends on density of `Exclude + Anywhere` rules (zero overhead when absent). Also brings `hc-whynot`, trace and work-cap behavior closer to `sillsdev/machine` `origin/master`.
- **Parity risk:** low for non-blocking grammars (once `Exclude + Anywhere` elements are both in the derivation, later unapplications cannot remove them); note two subtleties: (1) C#'s `#648` lookup check passes `newAllomorph = null`, omitting `word.RootAllomorph` from `morphList` and missing affix-owned rules naming the root (Tier A checks both directions); (2) C#'s `#648` does not guard `Blockable`/`Family`, where blocking could replace a prohibited derivation with an irregular entry. Tier B must not corrupt `ShapeGraph` rows or merge distinct co-occurrence-participating allomorphs under one `AnalysisStateKey`/`Twins` entry. No `docs/divergences/` entry is filed: this is an upcoming fix/parity port tracked in #1952 rather than a permanent difference.
- **Memo/cache?** no (load-time index in `GrammarFacts`).
- **Prior art:** `sillsdev/machine#648` (`6c86f7a3`, merged 2026-12-23).
- **Issues:** sillsdev/PanGloss#1952, #1960; sillsdev/machine#648.
- **Next step:** landed in PR #1960 (`pg-rules/src/exclude_anywhere.rs`, `pg-parse/src/lookup_replay.rs`, `pg-rules/src/morph/analysis_affix.rs`, with soundness guards for `ShapeGraph`, twins, cross-stratum `merge_equivalent`, tree traces, and family blocking).

### slot-trie-in-rule-cache
- **Status:** landed (PR #1958, merged 2026-12-29; PanGloss #1953). Audit summary: [2026-12-29-machine-maxwell-optimization-audit.md](../2026-12-29-machine-maxwell-optimization-audit.md).
- **Blowup it targets:** `StratumAnalyzer::slot_trie` is stored in a per-analyzer `OnceCell<SlotTrie>`, so every `analyze_last_stratum` call (per word per stratum, and per input candidate in multi-stratum grammars) rebuilds the stratum's `SlotTrie` instead of reusing one built at load time.
- **Mechanism:** build each stratum's `SlotTrie` once in `RuleCache::build` and borrow it from `StratumAnalyzer` during template analysis.
- **Where in PanGloss:** `pg-rules/src/stratum/analyzer.rs:112,168`, `pg-rules/src/stratum/analyzer/templates.rs:169`, `pg-rules/src/cache.rs` (`RuleCache::build`). In C#: no direct equivalent.
- **Expected gain:** unmeasured estimate (removes repeated per-call `SlotTrie` construction; constant factor).
- **Parity risk:** none: pure hoist of a grammar-only structure with identical contents and traversal order.
- **Memo/cache?** no (compiled grammar artifact built once in `RuleCache::build`).
- **Prior art:** none needed.
- **Issues:** sillsdev/PanGloss#1953, #1958.
- **Next step:** landed in PR #1958 (`RuleCache::build` constructs each stratum's `SlotTrie` once; `StratumAnalyzer` borrows it).

### required-slots-past-impure
- **Status:** landed (PR #1958, merged 2026-12-29; PanGloss #1953). Audit summary: [2026-12-29-machine-maxwell-optimization-audit.md](../2026-12-29-machine-maxwell-optimization-audit.md).
- **Blowup it targets:** the required-slot look-ahead stops unconditionally at the first impure slot (`if !tables.is_pure(slot_id) { break; }`), missing unfillable required slots located behind impure slots that cannot synthesize the needed material.
- **Mechanism:** during the backward walk in required-slot look-ahead, track a `Suppliers` bitmask of impure slots walked so far that could write or restore segments, and keep checking required slots behind an impure slot whenever no walked supplier slot can supply that required slot's inserted material. Builds directly on [required-slot-lookahead-costs](#required-slot-lookahead-costs) (`#1934`).
- **Where in PanGloss:** `pg-rules/src/required_slots.rs`, `pg-rules/src/stratum/analyzer/required_slots.rs:72`. In C#: `RequiredSlotMaterial.cs` on `sillsdev/machine` `origin/perf/hc-supply-set-lookahead` (`1afd0155`).
- **Expected gain:** unmeasured estimate; depends on how often live grammars encounter an impure slot ahead of an unfillable required slot.
- **Parity risk:** low if the supplier summary over-approximates every segment/material an impure slot can synthesize (soundness requires never skipping a required slot whose material an intervening impure slot could create).
- **Memo/cache?** no (load-time supplier summary plus a call-local bitmask).
- **Prior art:** `sillsdev/machine` `origin/perf/hc-supply-set-lookahead` (`1afd0155`); extends PanGloss `#1934` (C1).
- **Issues:** sillsdev/PanGloss#1953, #1958; `sillsdev/machine` `origin/perf/hc-supply-set-lookahead` (`1afd0155`).
- **Next step:** landed in PR #1958 (supply-set coverage and per-template budgets allow required-slot look-ahead to walk past bounded impure slots).

### owes-impossible-partial
- **Status:** landed (PR #2029, merged 2026-12-30; PanGloss #1953, #2029). Audit summary: [2026-12-29-machine-maxwell-optimization-audit.md](../2026-12-29-machine-maxwell-optimization-audit.md).
- **Blowup it targets:** in grammars with partial rules, stratum inputs that already owe a partial rule continue searching even when neither the current stratum nor any deeper stratum can supply a partial rule matching the word's shape or POS.
- **Mechanism:** PanGloss `#1155` (`partial_pos_reach` in `final_template_policy.rs`) keeps final-template refusal on when no partial rule is reachable from the current POS. Extend that with `PartialRuleLookAhead` (`OwesImpossiblePartial`) to prune an already-owing state when no remaining stratum/shape can satisfy the owed partial rule.
- **Where in PanGloss:** `pg-rules/src/partial_lookahead.rs`, `pg-rules/src/stratum/analyzer/final_template_policy.rs`, `pg-rules/src/stratum/analyzer.rs`. In C#: `PartialRuleLookAhead` on `sillsdev/machine` `origin/partials-prune` (`767c9d70`).
- **Expected gain:** unmeasured estimate; applies only to grammars with partial rules and final templates.
- **Parity risk:** low if reachability over-approximates every partial rule that any remaining stratum could unapply for the word's shape and syntactic features.
- **Memo/cache?** no (load-time reachability table).
- **Prior art:** `sillsdev/machine` `origin/partials-prune` (`767c9d70`); builds on [partial-aware-final-template-refusal](#partial-aware-final-template-refusal) (`#1155`).
- **Issues:** sillsdev/PanGloss#1953, #2029; `sillsdev/machine` `origin/partials-prune` (`767c9d70`).
- **Next step:** landed in PR #2029 (analysis tracks owed partial rules and prunes impossible partial branches).

### final-stratum-unmerged-ab
- **Status:** rejected: measured 2026-12-31 (PanGloss #1953), no speedup and reading order is not preserved; merging stays on at `s == 0`. Audit summary: [2026-12-29-machine-maxwell-optimization-audit.md](../2026-12-29-machine-maxwell-optimization-audit.md).
- **Blowup it targets:** on the final analyzed stratum (`s == 0`, which is the entire search for single-stratum grammars), `merge_equivalent_analyses` still builds `AnalysisStateKey`s, retains `Rc<Word>` chains in `Word::alternatives` (81% to 94% of live-frontier memory on one grammar per `docs/research/alt-yield.md`), runs `AltKey` dedup, clones `aw` into `nw.source`, and walks `expand_alternatives`, even though `s == 0` feeds no deeper stratum and `RootSearchCache` already caches root lookups.
- **Mechanism:** run an A/B benchmark setting `merge_equivalent = false` on the final stratum (`s == 0`) only while leaving `merge_equivalent = true` on `s > 0` (where merging avoids re-running deeper strata's phonology, templates and rules). In `sillsdev/machine#678`, upstream removed `MergeEquivalentAnalyses` entirely in favor of a `SearchRootAllomorphs` cache; PanGloss already has a bounded `RootSearchCache` (1 MiB, work-charged).
- **Where in PanGloss:** `pg-parse/src/morpher/parse.rs:165,386,713`, `pg-parse/src/root_search_cache.rs`, `pg-rules/src/stratum/analyzer.rs`. In C#: `Morpher.cs` (`SearchRootAllomorphs`), `AnalysisStratumRule.cs`, `Word.cs` (`sillsdev/machine#678`).
- **Measured:** release build, one thread, `--work-cap 2000000`, 1500 words sampled across each frequency list of a Tamil, a Swahili and a North Sami grammar, unmerged against merged at `s == 0`. Completed words: 4500 of 4500, no reading multiset, status or TSV signature differs; 5 words list the same readings in another order. Work steps +3.3%, +1.3%, +10.0%. Callgrind instructions less grammar load, 300 words each: +0.52%, -1.05%, +3.15%. Peak RSS 56-86 / 93-102 / 475-483 MiB merged and 61-70 / 93-105 / 469-493 MiB unmerged. `RootSearchCache` had no rollover or refusal in either (largest 17 KB). Wall time was too noisy on a shared machine to use. Not measured: an Aweti or Turkish grammar.
- **Parity risk:** low for completed parses if `merge_equivalent = false` preserves output order and duplicate counts; check work-cap and trace interactions carefully before changing any default.
- **Memo/cache?** no new memo (reuses the existing owner-approved `RootSearchCache` and turns off `Word::alternatives` merging on `s == 0`).
- **Prior art:** `sillsdev/machine#678` (`25582ca3`, merged 2026-12-11); `docs/research/alt-yield.md`.
- **Issues:** sillsdev/PanGloss#1953; sillsdev/machine#678.
- **Next step:** none; reopen only with a grammar whose peak memory is mostly `Word::alternatives` on `s == 0`.

### screen-noredup-split
- **Status:** rejected: the second step (copy-witness or peeler on `A_phon = pre_{Phon∘Repr}({w})`) rejects 0 of 654 `no` words on ceb, because `A_phon` is infinite for every one (PanGloss #2111, `redup_gate` harness; measured 2026-12-31). History: 2026-12-31 measured, gate failed.
- **Blowup it targets:** a reduplicating allomorph writes its copy as free emission (a `Piece::Free` loop in a zone), so the plain screen accepts any string there and says `yes` to words only the free copy lets through.
- **Mechanism:** screen first with `C_noredup`, the cascade with every reduplicating allomorph removed; on its `no`, run a sound 2-way copy-witness (`x B* x`) over `A_phon` and reject when no copy exists.
- **Where in PanGloss:** `pg-foma/src/cascade_intersect/{zone,recipe,mod}.rs`, `pg-cascade/src/screen/`. In C#: nothing to match.
- **Measured** (ceb, 426 allomorphs of which 91 reduplicate in 27 rules; main at c566b0c8b; release, one thread; the harness removes the 91 allomorphs and the 27 rules they empty, then builds the same plain screen). Words: 3,010 that HermitCrab parses, 6,231 that it rejects, 386 real typos, 300 distance-1 edits (the typos are not checked against HermitCrab).
  - Build and size: full 84 layers, 51 reduced, 1,667,923 table bytes, cascade 1.8 s plus screen 1.2 s; `C_noredup` 60 layers, 27 reduced, 1,418,750 table bytes, 1.1 s plus 0.6 s. Both decide every word (0 undecided in 9,927).
  - Per word: parsed 1.09 ms full and 0.46 ms `C_noredup`; rejected 0.62 and 0.24; real typos 0.84 and 0.68; d1 0.73 and 0.36. The bar of under 0.5 ms per word holds on all but the typos.
  - `no` counts, full against `C_noredup`: HermitCrab-parsed 1 of 3,010 against 58 (1.9%); HermitCrab-rejected 21 of 6,231 (0.3%) against 149 (2.4%); real typos 149 of 386 (39%) against 262 (68%); d1 69 of 300 (23%) against 185 (62%). `C_noredup` alone is unsound: its 58 parsed `no` words are reduplications and need rescue.
  - Copy-witness: for all 654 `C_noredup` `no` words (58 parsed, 149 rejected, 262 typos, 185 d1) `A_phon` is infinite, at four cuts (after the last stratum-0 zone, from the first Phon layer, from Zone 2.0, and `Repr` alone) and still after erasing the tokens `Repr` deletes. `A_phon` has 294 to 14,586 states. An infinite language with a cycle on a live path holds `u c c v`, so a square exists and the witness rejects 0 words. Cycle length was not measured; the claim holds for any `x` up to the cycle length.
- **Why the bar fails:** with a witness that accepts everything, a sound two-step screen equals the full screen, so the gain from `C_noredup` is not kept. The gain that looked real (typos 39% to 68%) comes from the unsound first step alone.
- **Stale premise of #2111:** `16/16 undecided at 1 to 3 s per word` no longer holds; the plain screen now decides (499 yes, 1 no, 0 undecided on 500 random ceb words, 0.94 ms per word), and it over-accepts instead.
- **Parity risk:** a wrong `no` loses a parse (ADR 0017); not reached, nothing was built.
- **Memo/cache?** no.
- **Prior art:** none found.
- **Issues:** sillsdev/PanGloss#2111, #2118.
- **Next step:** a witness needs a bound on the copy, for example from the `Piece::Free` length limits of the allomorph, so that insertion cycles in `A_phon` are cut before the square test; measure how many `no` words survive it. Separately, `pangloss screen` answers `no` to `kalibotan–ang` (en dash), which the batch data lists as parsed, while the hyphen form is `yes`; check it against HermitCrab first.

### dead-syn-speedups
- **Status:** measured (branch `feat-1878-dead-syn-speedups`, 2027-01-01; pending PR review).
- **Blowup it targets:** dead synthesis variants surviving into synthesis on compounding-heavy grammars: guided template synthesis scanning every rule in a slot instead of dispatching directly to the pending trail rule, `lookup_replay` bailing out coarsely on compounding and realizational rules, obligatory/stem-name validity running only after the phonological cascade, and parse candidates or bare compound non-heads provably longer than the surface word still entering synthesis.
- **Mechanism:** three slices with no new runtime memo or cache: (1) direct pending-trail-rule dispatch inside `synth_slots_generic` when guided; (2) narrow `lookup_replay` compounding/realizational bail-out to the MPR and syntactic features a rule can actually write, plus hoist `phonology_free_valid` (obligatory features and root stem-name gates) right before final-stratum phonology; (3) static build-time `MinSurfaceLen` lower-bound table (`RuleCache`) using a fixed-point substitution/deletion closure over the char-def table, applied pre-synthesis in `parse.rs` and for early bare non-head drop in `analysis_compound.rs` (disabled when any morph rule may delete or when multiple char tables exist).
- **Where in PanGloss:** `pg-rules/src/stratum/synthesis_slots.rs`, `pg-rules/src/grammar_facts.rs`, `pg-rules/src/validity.rs`, `pg-rules/src/stratum.rs`, `pg-rules/src/min_surface_len.rs`, `pg-rules/src/cache.rs`, `pg-rules/src/morph/analysis_compound.rs`, `pg-shape/src/lib.rs`, `pg-parse/src/lookup_replay.rs`, `pg-parse/src/morpher/non_head_lookup.rs`, `pg-parse/src/morpher/parse.rs`. In C#: `SynthesisAffixTemplateRule.cs`, `SynthesisStratumRule.cs`, `Morpher.cs` (no upstream length-bound port).
- **Expected gain:** measured (release `pangloss batch --threads 1 --work-columns`, base `215b27727` vs branch; 2,808 words across six grammars, 100.0% byte-identical via `parse_compare.py --multiset`):
  - Grammar A (132 rewrite rules, 9 compounding rules), 4 heavy words: MaxRoots=2 `6,276,123 -> 4,714,077` (`0.751x`, `-24.9%`); MaxRoots=3 `26,613,761 -> 19,453,637` (`0.731x`, `-26.9%`).
  - Grammar A, 500 words: MaxRoots=2 `29,452,625 -> 26,906,068` (`0.914x`, `-8.6%`); MaxRoots=3 `41,102,861 -> 35,665,390` (`0.868x`, `-13.2%`).
  - Grammar B (21 rewrite rules, 15 compounding rules), 500 words: MaxRoots=2 `8,248,634 -> 7,995,517` (`0.969x`, `-3.1%`); MaxRoots=3 `8,932,186 -> 8,608,318` (`0.964x`, `-3.6%`).
  - Four additional grammars (200 words each): `0.971x`, `0.922x`, `0.897x`, `0.964x`.
- **Parity risk:** low. Slice 1 skips only non-matching trail rules in guided synthesis; Slice 2 over-approximates written MPR/syn features and preserves family roots; Slice 3 is fail-closed on multi-table grammars, metathesis, unbounded patterns, non-segment context nodes, `Modify`/deleting trails with conditional deletions, and unknown characters. Verified 0 diffs across all 2,808 real-grammar words. (Follow-up: epenthesis rules currently populate a global neighbor pool, leaving additional headroom on grammars with many conditional deletions and zero unconditional deletions.)
- **Memo/cache?** no (static build-time tables on `RuleCache` only).
- **Prior art:** contrasts with `synthesis-length-bound` (rejected for unsoundness in `sillsdev/machine#601`); this bound closes over length-preserving substitutions, shortening outputs, expansions, epenthesis, infix insertions, and metathesis.
- **Issues:** sillsdev/PanGloss#1878, #2110.
- **Next step:** verify full CI and consider conditioning epenthesis neighbor contributions on rule environments in a follow-up.
