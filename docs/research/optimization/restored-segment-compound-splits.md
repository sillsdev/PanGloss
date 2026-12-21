# restored-segment-compound-splits

Ledger entry (format: `.claude/skills/optimization-research/references/ledger-format.md`). Back to the [ledger](README.md). Research of 2026-12-01 for PanGloss #626.

Tags: MEASURED for #673 and both forms of D1, which were run; PROPOSED for D2, which was not built.
- All counts are work steps from `pangloss batch --threads=1 --work-columns --work-cap unbounded`, run on Linux. They are provisional.
- The grammar is an applied copy of a six-rule variant of a North Sámi grammar. It reproduces the issue's 23.85M on the 27-letter target. The variant's own applied grammar was not yet available.

- **Status:** landed (#673 and #691, both merged 2026-12-02). Measurements:
  - #673 alone brings the variant far under the cap.
  - D1 was prototyped in two forms, both exact by argument, unit test and fuzz:
    - D1c, behind the per-word root cache: no word does more work; the variant's 491-word sample drops a further 13.3%. This is the form in PR #691 for #626.
    - D1r, eligibility-restricted: drops it 20.4%, but up to 13% more work on some short words, because it bypasses the cache. A path not taken; its code is not in the tree (see "Paths not taken").
  - D2 is proposed and needs a census first.
  - 2026-12-01 measured.
- **Blowup it targets:** the variant adds deletion and lengthening rules: the second member of a final geminate drops, and a consonant lengthens. Analysis un-applies them by inserting optional segments (Maxwell 1994).
  - The shape entering the last stratum's compounding rules on the 27-letter target grows from 93 nodes (66 optional) to 133 nodes (106 optional). Optional trigger nodes stay at 28, but the restored consonants after them go from 18 to 58.
  - A second subrule, whose left context is a consonant, re-matches the optional consonant the first subrule inserted. So restored consonants stack three deep.
  - Lengthening is epenthesis in synthesis, so analysis makes consonants optional. That creates real extra candidates: one 20-letter compound's noun-compound outputs go from 18 to 126.
  - Before #673, the target went from 8.52M to 23.85M work steps, over the 20M cap.
  - Every compound-rule consumer is linear in the shape length n and runs once per split. Each real root end followed by a run of r optional nodes gives up to r+1 first-member ends. Each end then pays:
    - (a) a root-trie search for the first member, from the start of the input;
    - (b) a walk of the head member's automaton over the rest of the input.
  - Across splits, (a) repeats one prefix walk, O(|E|·e) over the set E of first-member ends, and (b) repeats one suffix walk, O(|E|·(n−e)).
  - The splits themselves are distinct C# candidates and must all be kept. The three #632 fixtures pin why:
    - `deletion-later-insert-between`: a later insertion tells two gaps apart;
    - `deletion-dead-trigger-stack`: copies stack beside a dead trigger;
    - `deletion-prune-optional-sites`: an optional site that pruning loses.
  - Later morph matching also sees the exact first-member span. So only (a) and (b) are redundant, and they are work only.
- **Mechanism:**
  - **#673** (`group_end_mask`, measured here): drops a first-member instance on the arc that closes it when no eligible root can end there. That removes most splits before the head walk.
  - **D1, prefix-walk root answers** (prototyped):
    - Per rule application, and per first-member start s (only starts after optional segments), one lazy trie walk from s.
    - The walk is stepped only as far as the farthest end a split asks for, and reads accepts only at the ends asked for.
    - A split whose first member is segments s..k takes its roots from the walk at k instead of a new search. The walk is discarded with the rule application.
    - **D1c (the landed form).** The walk is the root search itself, unrestricted, stepped once for all ends. Each split still goes through the per-word root cache exactly as `search_roots` does:
      - it looks up its first-member shape;
      - on a miss it takes the walk's roots and search-equivalent work at k, and inserts them with that work.
    - **D1r (measured, not taken).** The walk keeps only nodes with an eligible accept at or below them, and does not touch the cache.
  - **D2, tabled head continuations** (proposed):
    - After the first member closes, no arc reads or rewrites its registers or the head's start register (a static check). Arc tests and the hop prunes depend only on (state, position).
    - So each split's head walk is the same automaton run over the same segments with relabelled registers. Splits do not meet in the visited set, because their first-member registers differ.
    - Table each (state, position) subtree's ordered results once per traversal as register templates (each final register is either an entry register or a position). Splice them, relabelled, when a later split pops an instance with the same (state, position).
- **Where in PanGloss:**
  - D1:
    - `rust/crates/pg-parse/src/root_trie.rs` (`PrefixRootWalk`);
    - `rust/crates/pg-rules/src/stratum.rs` (`NonHeadLookup::prefix_roots`, default `None`; `PrefixRoots`);
    - `rust/crates/pg-parse/src/morpher.rs` (`MorpherLookup::prefix_roots`, `CachedPrefixRoots`);
    - `rust/crates/pg-rules/src/morph.rs` (`NonHeadPrefix::roots_of_split`, `resolve_found_non_head_roots`).
  - D2: `rust/crates/pg-fst/src/traverse.rs` (`traverse_from` and the results list), plus a register-liveness check beside `build_analysis_lhs`.
  - In C#: `AnalysisCompoundingRule.cs`, `RootAllomorphTrie.cs`, `Fst.cs`.
- **Expected gain:**
  - **#673 against main plus #631 (MEASURED).** Analyses were identical on both grammars, comparing the analyses JSON with elapsed time removed.

    | Run | Grammar | main plus #631 | #673 |
    |---|---|---|---|
    | 12 longest words | variant | 49.04M | 10.50M |
    | 12 longest words | base | 16.89M | 4.45M |
    | 491-word sample | variant | 530.0M | 199.3M |
    | 491-word sample | base | 186.5M | 80.0M |

    - The target falls to 2.01M, 10% of the cap. The largest sample word is 3.99M.
  - **The target's remaining cost on #673 (MEASURED, temporary probe).**
    - Compound traversal: 1.07M (53%).
    - Non-head searches: 229k (11%).
    - Phonological un-application: about 10%.
  - **D1 on #673 (MEASURED).** Analyses identical in every row. The baseline is the #673 build; D1r was measured as the same binary switched off and on, D1c as its own build.

    | Run | Grammar | #673 | D1c | D1r |
    |---|---|---|---|---|
    | 12 longest words | variant | 10,495,073 | 9,826,714 (−6.4%) | 9,077,112 (−13.5%) |
    | 12 longest words | base | 4,448,127 | 4,355,014 (−2.1%) | 4,069,962 (−8.5%) |
    | 27-letter target | variant | 2,008,530 | 1,994,860 | 1,835,081 |
    | One 20-letter compound | variant | 1,694,156 | 1,115,016 (−34%) | 1,110,903 (−34%) |
    | 491-word sample | variant | 199,275,384 | 172,850,855 (−13.3%) | 158,661,735 (−20.4%) |
    | 491-word sample | base | 79,977,169 | 78,733,605 (−1.6%) | 73,439,575 (−8.2%) |
    | Sena, 6,146 words | | 87,915,658 | 87,901,514 (−0.02%) | 87,966,996 (+0.06%) |

    - Unchanged (same work, same analyses) under both: Indonesian, Aweti, Amharic, and the compounding-large and work-cap calibration sets. Mbugwe was unchanged under D1r and is unchanged under D1c (see the landing record).
    - Worst word, D1c: no word does more work in any row (0 of the 8,103 swept words, nor any of the 24 in the 12-word runs).
    - Worst word, D1r: +13.3% (65.1k to 73.8k work, base grammar); 111 of 491 base words and 108 of 491 variant words do more work, 28 and 18 of them by over 5%.
      - Cause, from a probe on that word: eleven runs of the compounding subrule look alike (the same traversal work, two splits each).
        - The #673 build's first run pays 1,073 search work and the other ten pay 202 each, the price of root-cache hits.
        - D1r pays 1,025 every time, because it neither reads nor fills the cache.
    - The restriction is what D1c gives up. On the target, D1r cuts search work from 229k to 63k; D1c, walking the whole trie, saves 14k of work in all.
  - **D2 (ESTIMATE, not built).** At most the head-walk share of the compound traversal (53% of the target), times 1 − 1/(splits sharing a (state, position)). A census must count spliceable pops first.
- **Parity risk:**
  - **D1c: none by argument; checked.**
    - Unrestricted, the walk is `search_segs_ident` with its loop stepped one segment per call: after segments s..k its active list, its accepts and the work it has charged are the search's on that slice. A walk that died returns no roots and the work through the dying step, as the search does.
    - Every split makes the same cache lookup the search path makes, with the same key, and on a miss inserts the same results with the same work. So the per-word cache sees the same sequence of lookups and inserts, holds the same entries, and every hit and miss is unchanged.
    - A hit costs what it cost. A miss costs only the steps past the farthest end already walked from that start, never more than the search it replaces. So no word does more work.
    - The roots reach `resolve_found_non_head_roots`, the code after the search in `resolve_non_head_roots`: same gates, order and duplicates.
    - It is off when a supplied-root overlay or the branch census is active, the same guard as `eligible_prefix_ends`.
    - Changed: work steps, and under `--stats` the root-index attempt counter and its timer. If the budget runs out mid-walk, the split falls back to the search, which stops at once.
  - **D1r: none by argument; checked.**
    - The walk keeps exactly the trie nodes with an eligible accept at or below them. A node has one parent, and the parent of such a node is one too.
    - So at every step the kept list is an order-preserving subsequence of the search's active list. Its accepts, kept to eligible entries, are the search's accepts kept the same way, in order. Ends past where the walk died hold only ineligible roots.
    - `resolve_non_head_roots` drops ineligible roots first, with the same predicate (`is_unifiable(required, entry syntactic features)`), before the productivity gate and the traced rejection sink. So the resolved non-heads, their order and the duplicate removal are unchanged.
  - **Checks.**
      - Unit test `prefix_roots_equal_searching_each_slice`: 300 random tries with optional and wildcard segments, every start, ends asked out of order and twice. The walk must equal the search's roots, their order and charged work.
      - Conformance fixture `compound-first-member-after-optional-starts`: first members that start at the word edge or after an optional segment, two subrules over the same first members, a root the non-head productivity restriction rejects, and a prefix-of-a-root ambiguity; expected rows from a C# replay.
      - A temporary shadow of D1r (since removed) compared each answer with the real search, kept to eligible entries: 0 differences in 7,130 splits on the 12 longest words and 250,030 on the 491-word sample.
      - Fuzz, 1,000 generated grammars with compounding and deletion rules:
        - D1r gave the same parse output on and off and against the #673 build, and its shadow compared 153,046 splits with 0 differences.
        - D1c gave the same parse output as the #673 build, and none of the 96,518 words did more work (23,199 did less).
      - The managed conformance test (`pg.ps1 -Mode conformance-test -Scope all`, with the conformance suite, including the three #632 fixtures and the unit test) passed on both the D1r and the D1c code: 3,478 passed, 72 skipped. Its lint gate (clippy, `-D warnings`), rustfmt and comment hygiene were clean, and `pg.ps1 -Mode check` passed.
    - Why both survive the #632 shapes: D1 never changes which splits exist or their shapes. It only answers, for a split that exists, the same root list the search would give.
  - **D2: exact only under these conditions.**
    1. A static check that no arc after the close reads or writes the first-member registers or the head's start register.
    2. LIFO contiguity: each popped instance's subtree results form one contiguous block in discovery order, so a splice keeps the order that `distinct` and the result sort see.
    3. A row is reusable only if recording it met no visited key from outside its own subtree (a "clean" flag).
    4. The consumer's split has no visited key inside the row's closure. That holds at a split's first pop of that (state, position); otherwise the real walk runs.
    5. The visited-set ceiling is emulated by counting the spliced keys, or a traversal near the ceiling reruns without the table.
    - This is not the rejected `fst-dedupe-instances` (machine#594): nothing is merged, and every result is reproduced in order and multiplicity. It is the order-keeping form of [unread-register-projection](README.md#unread-register-projection).
- **Memo/cache?** no new one.
  - D1 shares one walk per start inside one rule application and discards it (policy order 3).
  - D1c reads and fills the existing per-word root cache (the root-trie exception) with the same keys, results and weights as the search. It adds nothing to the cache.
  - D1r's gains without its regressions would need its eligibility-restricted answers kept across rule applications, for example as root-cache entries keyed by stratum, shape and requirement. That is a memo beyond the exception and needs owner approval; not proposed here.
  - D2 keeps a table inside one FST traversal and discards it when the traversal ends (policy order 3). It is borderline if a reviewer counts a per-traversal table as a memo.
- **Prior art:**
  - Schulz and Mihov 2002 (a Levenshtein automaton walked over a dictionary trie). The root search is already that product walk; D1 shares it across prefixes of one input.
  - Davis, Servant and Lee 2021 (selective memoization of (vertex, position) in backtracking regex engines, IEEE S&P 2021, https://www3.cs.stonybrook.edu/~dongyoon/papers/SP-21-Memoization.pdf). This is D2's idea, but for a yes/no match; all-matches with captures needs register templates and the clean-row rule.
  - Tamaki and Sato 1986; Chen and Warren 1996 (OLDT and SLG tabling). D2 tables a subgoal's ordered answers and splices them per caller.
  - Maxwell 1994 (analysis by optional segments). The constraint every design keeps.
  - Not applicable:
    - Kaplan and Kay 1994 (composing the lexicon with the rules): FST-backend work, out of scope.
    - Karttunen 1998, lenient composition: needs ranked constraints.
    - Dictionary-side deletion indexes (SymSpell): not exact under ordered rules whose contexts cross boundaries.
    - The ε-filter of Mohri, Pereira and Riley: every path here is a C# candidate.
- **Rejected here (no isolated measurement; the #632 fixtures kill them):**
  - Restoring segments lazily or guided by the trie: it changes the analysis shape, and `deletion-later-insert-between` and `deletion-dead-trigger-stack` need the copies.
  - Collapsing the first-member ends inside one optional run: `deletion-prune-optional-sites` tells the sites apart. Divergence 130's canonical tilings stay affix-only.
  - Sharing un-application across compound members: nothing to share. The non-head is a lexicon root, and phonology is about 10% of the target.
- **Issues:** sillsdev/PanGloss#626; #673 (the lever); #437 and #631 (the first-member search); #632 (the pinned adversarial shapes).
- **Next step:**
  1. Land the D1c PR (#691; landing record below).
  2. Before building D2, take a census of compound-traversal pops whose (state, position) another split already recorded cleanly, as a share of compound work on the variant and on a heavy compounding grammar.

## Landing record (D1c, #691, merged 2026-12-02)

- **Exactness.** Work steps, Linux, `pangloss batch --threads=1 --work-columns`, before = #673's tip, after = D1c; compared with `parse_compare.py --multiset`. Every grammar is PARSE-EXACT and no word does more work:
  - Less work: the variant's 491-word sample -13.26% (199.28M to 172.85M; 398 words less), the same sample on the base grammar -1.55%, the variant's 12 longest words -6.37% (base -2.09%), an older 9-word long set -1.88%, the 1,953-word trial sets -1.27% and -1.29%, Sena -0.02% (171 of 6,146 words).
  - Identical work: Amharic, Aweti, Indonesian, Swahili (the 6,346-word list, not the 280k corpus), Cebuano, Tamil (three 3,000-word sets and the 6,959-word list) and all 16 calibration sets.
  - Mbugwe (1,645 words): the only per-word work differences were seven words that hit the 20 s timeout under machine load, so work totals are not compared; rerun with a 300 s timeout six are identical and the seventh (`maanja`) hits the 600M work cap at 637.5M on both sides.
  - Lowered caps: Aweti at `--work-cap 1000000` (8 capped words) and `cal-work-cap` at 60,000 (1) cap the same words with the same work on both sides.
  - 1,000 generated grammars (96,518 words): 0 differ, 0 do more work, 23,199 do less.
- **Instructions** (callgrind inside `parse_word_core_spans`, Linux, provisional; the controls are deterministic): the variant's 71-word sample -6.12% (GO), the base grammar's 164-word sample -0.73% (GO), Indonesian +0.20% and Sena +0.17% (both under the 0.5% minimum effect: NO-GO, no change). The first build of D1c, which encoded the whole shape for every start, was +0.75% on the base sample; sharing one encoding across starts, building the walks only on the first root-cache miss and computing the first-member span once per split removed that.
- **Parser-work retune** (`retune-parser-work.ps1`, Linux, ok-only 40-word samples of the default seven grammars): REFUSED, because the change read GO on none of them (Indonesian +0.21%, Aweti +0.01%, Amharic +0.04%, Mbugwe -0.03%, Sena +0.13%, Swahili +0.03%, Cebuano +0.02%; every control no change). The GO is on the North Sámi variant, which is not in the retune set, and the weights are report-only and never touch `work_steps`, so no refit was made.
- **Windows instruction-compare** (`instruction-compare.ps1`, PMC, 5 rounds, one CPU; before = `801f8cfc9` (the PR base), after = `5470d772e`, release builds, status and signature differences 0): the North Sámi variant sample (71 words) 19,270,329,825 to 18,289,887,673 instructions, -5.09% (95% CI -5.85% to -4.33%), GO. Sena (1,710 words) -0.11% (CI -0.33% to +0.12%), NO-GO (no change). The base-grammar sample (164 words) is INCONCLUSIVE: 5 rounds +1.89% (CI -2.16% to +5.95%), 12 rounds +0.98% (CI -0.58% to +2.55%); the before side is steady (18.68M to 18.80M) while 4 of 12 after rounds read 19.46M to 19.61M and the other 8 read 18.53M to 18.70M (median 0.6% below before), so the interval is noise-limited, not a measured regression; the Linux callgrind figure (-0.73%, GO) is the deterministic one for this sample. Indonesian is REFUSED (the phase-mark reader cannot cut a 70-word parse from the load, as for #673), so it keeps the Linux figure (+0.20%, no change). Control (before against before, variant sample): +0.24% (CI -0.33% to +0.80%), INCONCLUSIVE, neither GO nor regression. Verdict: GO on the target sample; no regression found.

## Paths not taken

- **D1r, the eligibility-restricted walk.** It kept only trie nodes with an eligible accept at or below them and answered splits without touching the per-word root cache. It was exact (the same argument and fuzz as D1c, plus a shadow comparison of 250,030 splits with 0 differences) and gained more (-20.4% on the variant sample, against -13.3%). It was not taken because it lost the cache hits: 111 of 491 base words and 108 of 491 variant words did more work, up to +13.3%, since each of its walks costs more than a root-cache hit. The landing checklist treats a filter that adds time where it cannot help as a blocker.
  - Restoring its gain without the regression needs its restricted answers kept across rule applications, for example as root-cache entries keyed by stratum, shape and requirement. That is a memo beyond the root-trie exception and needs owner approval. Not proposed.
  - Its code (an eligibility parameter on the walk, a pruned step, and a restricted accept read) was removed before landing; the commit `b5c4c6794` on the investigator's branch has the last form that had it, with `81dc8db86` before the cache was routed.

## C1 tail cut-off (compound-tail-cutoff)

- **Status:** landed (#808, merged 2026-12-03; PanGloss #789): sme 500 -15.2% work steps and -16% CPU, sme 25 costliest -33% work, analyses identical, conformance 3551 passed. Replaces D2 for FieldWorks grammars, whose compound rule compiles to `[n0 ANY+][h0 ANY+]`; D2 stays proposed, not built, for other heads.
- **Blowup it targets:** after the first member closes, each split walks the head to the end of the shape; the results differ by split (the n0/h0 boundary differs) but the head walk after the boundary is the same redundant work (sillsdev/machine#667). Census (temporary counter, work steps, Linux, provisional): tail pops are 57.5% of compound work on the 25 costliest sme words (6.15M of 10.70M) and 43.0% on the 500-word sample (10.75M of 24.98M, 12% of its 87.4M steps). Upper bound for D2 on the same runs: 65% and 54%. swh and tam: no compound traversal.
- **Mechanism:** a non-start accepting state whose arcs are all self-loops with the same position-copying commands is a tail loop (`Fst::tail_loop`). With an end anchor, the traversal answers an instance popped there at p < n from a lazily filled right-to-left reachability array and emits the one result the walk would, without expanding it. A constrained loop arc is handled by the same reachability array, which asks the arc's own input test for each remaining segment.
- **Where in PanGloss:** `rust/crates/pg-fst/src/fst.rs` (`tail_loop`), `traverse.rs` (`TailReach`, the pop in `traverse_from`). In C#: `Fst.cs` Transduce traversal.
- **Parity risk:** none by argument, the result list is the plain walk's: see `rust/crates/pg-fst/tests/tail_cutoff.rs`. Work steps fall: the result is not charged (the arc that made the instance paid) and the commands are, because a charged result cost a few units more on words where the plain walk's visited set merged walks that end alike; swept on aweti, indonesian, amharic, sena, swh, tam, mbugwe: every word PARSE-EXACT, none with more work (`tests/tail_cutoff.rs` asserts it per word); also sme 500 and the 25 costliest: every word fewer steps (500 of 500, 25 of 25), none more
- **Memo/cache?** no. One `Vec<bool>` of n+1 per traversal and tail state, not retained.
- **Issues:** sillsdev/PanGloss#789.
- **Next step:** land.
