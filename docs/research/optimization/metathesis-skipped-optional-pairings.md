# metathesis-skipped-optional-pairings

Ledger entry (format: `.claude/skills/optimization-research/references/ledger-format.md`). Back to the [ledger](README.md).

- **Status:** landed as PR #614. Owner decision 2026-12-02 23:13 UTC (AskUserQuestion, "Land #614 now, design better"), taken with the cost stated in the question: +114% work on the synthetic stress grammar and +0.18% on the real metathesis fixtures, because the fix is exact to truth apart from the shared `pp+` gap. Re-measured at the final head: 54,334 to 116,169 (+114%), worst word 1,417 to 9,479, unchanged by the review fixes. The pairing-worlds prototype below was measured and not landed: it is exact to clean ∪ hc.dll, which is not truth.
  - **Truth, not hc.dll, is the target** (owner, 2026-12-02): hc.dll's gaps are reference defects (sillsdev/machine#649). Truth for a word is every derivation whose forward synthesis yields it (`rust/tools/generation_truth.py`, built on `pangloss generate`).
  - **Truth table** (339-entry stress grammar, 87 of its 106 words have no boundary and are graded, 179 truth analyses; analyses missing against truth, 0 extra for every engine): main 86, #614 77, pairing worlds 81, hc.dll 99. 77 truth analyses are found by no engine (two adjacent deleted segments, `pp+`). #614 finds every truth analysis any engine finds; the worlds design misses 6 that #614 finds (`PRE+X127` on `asa` and `+asa`, `PRE+X273`, `PRE+X101`, `PRE+X199`, `PRE+X21`), which need one gap paired the clean way and another hc.dll's way. Those six were once recorded as #614's errors (analyses outside clean ∪ hc.dll); generation reproduces them, so they are truth.
  - **Measured work** (debug, `--work-columns --threads 1`, 106 words): main 54,334, #614 116,169 (+114%), worlds 66,488 (+22.4%). Worst word `asaas`: 1,344, 9,479, 4,244.
  - The best exact variant costs +22.4% work on the 335-root synthetic grammar (+20.0% with no features), against +114% for PR #614.
  - It gives exactly clean ∪ hc.dll on the 106 synthetic words and on 24,528 generated words over 12 small grammars.
  - PR #614 (branch `fix-392-metathesis`, parked by the owner on 2026-11-30, landed on 2026-12-02) fixes PanGloss #392 at 2x to 3x work; against clean ∪ hc.dll it adds analyses, which generation shows are truth (hc.dll's own `GenerateWords`, `docs/divergences/evidence/132`). Prototype: branch `investigate-392-cheap`, `rust/crates/pg-rules/src/metathesis.rs` ("pairing worlds"). Tags:
  - VERIFIED: read in the code, or reproduced.
  - MEASURED: work steps from `pangloss batch --work-columns --threads 1` on debug builds (deterministic).
  - PROPOSED: a design that was not built.
- **Blowup it targets:** in #614, `metathesis.rs::analyze_with_pattern` unions the clean pairing (switch with switch) and hc.dll's pairing (the first switch with the skipped optional node) into one widened shape (`ana_union`). That shape drives affix stripping, lexical lookup and synthesis confirmation.
- **Target set (VERIFIED + MEASURED):** each pairing on its own gives a set of analyses, so the exact target per word is T = clean analyses ∪ hc.dll analyses.
  - hc.dll's analyses equal #614's alt-only pairing port on all 106 synthetic words. MEASURED: `hc-conformance --propose` at machine d492d100 against `PG392=alt`.
  - That port is hc.dll's pairing only when the analysis matcher runs right to left, which is the default: synthesis runs left to right, and analysis reverses it.
    - Under a left-to-right analysis (a rule with `multipleApplicationOrder="rightToLeftIterative"`), hc.dll's pairing equals the clean one.
    - `reach-a51-155` shows it: hc.dll finds nothing for `asps` and `asps+`, while the alt port and #614 find `R1` and `R1+NU0` (MEASURED, 2,044 generated words).
    - The mechanism is inferred from these runs, not read in C#: the capture the matcher fills first also takes the optional nodes it skipped, and the zip then leaves them unpaired.
    - #614's unit pin for `asps` was therefore outside T (an analysis hc.dll's parser lacks); hc.dll's own `GenerateWords` generates `asps` from `R1` and `R1+NU0`, so the pin expects both (`docs/divergences/evidence/132/generate-a51-155.tsv`).
  - #614 is a superset of T. On the featured grammar it adds 6 analyses outside T, on 5 words (`PRE+X127` for `asa` and `+asa`, `PRE+X273`, `PRE+X101`, `PRE+X199`, `PRE+X21`).
  - T adds 8 analyses on 6 of the 106 words: `PRE+R0` and `PRE+X323` on `asa` and `+asa`, `PRE+X179`, `X12`, `PRE+X245` and `PRE+R2`.
- **Root cause of #614's cost (VERIFIED + MEASURED; unchanged from the first measurement):**
  - **k is 1.** The gap holds one restored optional node.
  - **One widened shape.** Dead candidates reach synthesis and fail `SurfaceFormMismatch`.
  - **Two parts:**
    - (a) Cross-pairing mixtures: a candidate takes one node from each pairing. These are the source of #614's 6 analyses outside T, and with no features they are #614's whole excess over alt-only (82,721 against 54,510).
    - (b) The feature union over-approximates: a ∪ p is ANY with 2 binary features. hc.dll's own pairing alone costs 1.43x with features.

  | variant (work steps, 106 words, 335 roots) | features | no features | probe (4 words) | exact vs T |
  |---|---|---|---|---|
  | main (clean only) | 54,334 | 54,334 | 1,298 | misses 8 |
  | alt only (hc.dll's pairing) | 77,803 (1.43x) | 54,510 (1.00x) | 2,396 | misses 18 |
  | #614 (one union) | 116,169 (2.14x) | 82,721 (1.52x) | 2,820 | 6 extra (features) |
  | worlds, whole split | 98,097 (1.81x) | 75,935 (1.40x) | 3,022 | exact |
  | worlds, residual pieces (no counts) | 95,037 (1.75x) | 73,926 (1.36x) | 2,841 | exact |
  | **worlds, residual + stable counts (default)** | **66,488 (1.224x)** | **65,221 (1.200x)** | **2,665** | **exact** |

  The pairing-worlds budget was +10%, 59,767 steps. Exact means 0 extra and 0 missing analyses against T on every word (MEASURED, `tset.py`). On the featured grammar, the default also equals clean ∪ hc.dll's own output on all 106 words.
- **Mechanism (prototype, VERIFIED in code, MEASURED above):**
  - **Pairing worlds.** A word stays undivided until a metathesis analysis site where hc.dll's pairing differs from the clean one. There it splits:
    - The word goes on in the clean world (`PairingWorld`, bits 3-4 of `WordFlags.partial`).
    - hc.dll's world goes on as separate shapes.
    - No shape mixes the two pairings, so (a) is gone.
  - **Both worlds pick the same sites.** Only consumed nodes are gated (`Modified=Clean`), and every later candidate lies past the previous match. So the hc.dll world is the input with hc.dll's pairs unioned at the clean world's sites, replayed after the loop at one work step per pair.
  - **hc.dll's pairing** (`site_pairs`). The capture the matcher fills first also holds the optional nodes it skipped before the other switch.
    - A right-to-left match puts them first in the later capture, so the earlier switch pairs with the gap node.
    - A left-to-right match puts them last in the earlier capture, where the zip leaves them unpaired: the pairing is the clean one, and the word does not split.
  - **Whole split.** When the rule is not its stratum's last analysis rule, or a lower stratum has phonological rules, the whole hc.dll-world shape runs the rest of the cascade (`hc_shapes` in `stratum.rs`). It then takes morphological analysis as a word of its own.
  - **Residual pieces.** When the shapes the rule returns meet only morphological analysis and lexical lookup (both per path), the hc.dll world is cut into pieces that hold only paths the clean world lacks:
    - Piece `t` keeps the first `t` differing nodes clean-compatible, and node `t` takes a segment the clean node does not admit.
    - Every piece lies inside the hc.dll world, so it adds no analysis hc.dll lacks.
    - The pieces cover every residual path.
    - "Admit" is the root trie's arc test, read from the node side, at one step per test.
  - **Stable-segment counts** (top stratum only) prune the pieces. A char-def that no rewrite rule of the stratum names on either side keeps its surface count in every confirmed underlying form, because metathesis only permutes. So:
    - a piece fails when its forced nodes exceed a count, or when its nodes cannot reach it;
    - a slot loses a stable segment whose count is already full;
    - when exactly as many nodes can take a segment as the surface holds, each of them must take it.

    Premises (checked once per grammar in `count_plan`, or the counts stay off):
    - every spelling is one character that no other char-def shares;
    - morphology only copies input and inserts spelled segments;
    - the stable set comes from the rewrite rules' LHS and RHS nodes, with the unification closure.
- **Where the remaining +12,154 steps go (MEASURED, `--rule-costs`, featured, default against main):**

  | where | extra steps |
  |---|---|
  | root trie | +3,313 |
  | `pd` synthesis | +2,452 |
  | the split itself (`pr1` analysis: replay, admitted sets, counts, pieces) | +2,337 |
  | `PRE` analysis | +1,487 |
  | `pr1` synthesis | +1,440 |
  | `PRE` synthesis | +522 |
  | rest | about +600 |

  - 33 of the 106 words split.
  - Synthesis inputs: 322 against 296. Only 8 of the 26 extra inputs are T's new analyses, and those 8 alone cost about 1.4k.
  - Per split word, the residual costs a full affix strip plus a root-trie walk of the whole word, about 370 steps. Fitting the 5.4k budget would mean refuting a split word in about 120 steps.
- **Variants measured and dropped (MEASURED, same sets):**
  - Per-segment variants of over-admitting featured slots: 68,505 to 70,126, worse.
  - One counted hc.dll-world shape instead of pieces: 99,469.
  - Counts with upper bounds only: 85,596.
- **Fixtures (MEASURED, final prototype):**
  - 58 conformance and staging grammars with a metathesis rule, 3,794 words: main 1,453,843, prototype 1,458,133 (+0.30%), #614 1,456,503 (+0.18%).
  - Signatures change only on the probe fixture: `asa`, `astt` and `+asa` gain `PRE+R0` and `PRE+R2`, as in #614. That fixture costs 1,467 on main, 2,978 here and 3,164 on #614.
  - Three more grammars cost more without a signature change: `pos-scoped-deletion-blocks-metathesis` (1,257 to 1,419), and the hc.dll-parity fixtures `metathesis-deletion-restores-segment-between-switches` (3,376 to 3,676) and `metathesis-swap-then-gap` (10,362 to 12,679). Their hc.dll world adds nothing, but it still has to be refuted.
  - `pg.ps1 -Mode conformance-test -Scope all`: 3,504 tests passed, 72 skipped (VERIFIED, worlds prototype). It included the probe fixture's `pangloss_expectations` and the worlds-era `metathesis_match_order` pins (`asps` gave `[]`); #614's pins give `asps` `R1` and `R1+NU0`.
- **Exhaustive sweep against hc.dll (MEASURED):**
  - Grammars: the 11 `pg-parse/tests/data/metathesis-match-order` grammars plus the probe fixture.
  - Words: every string of 1 to 5 letters over `a p s t`, plus `+` before or after each string of up to 4 letters: 2,044 per grammar, 24,528 in all.
  - hc.dll runs through `hc-conformance --propose` at machine d492d100, and T = main ∪ hc.dll per word.

  | variant | work steps | against T |
  |---|---|---|
  | main | 7,609,275 | misses 4, all on the probe |
  | #614 | 7,872,702 (+3.5%) | 3 extra, `reach-a51-155` |
  | alt only | 7,299,923 | 3 extra, misses 24 |
  | worlds, default | 8,127,087 (+6.8%) | exact on all 24,528 words |

  On these small lexicons the counts cost more than they save. `skipped-optional-q3f` costs 279,476 split whole, 285,426 as residual pieces, and 303,483 counted (main 266,628). Choosing the mode per grammar is open.
- **Earlier claims corrected:**
  - "Separate shapes cannot be output: the cascade threads one shape" is wrong. The prototype carries the split-off shapes beside the cascade and through morphological analysis.
  - "Per-pairing provenance is the best exact design" is now an estimate beaten by a measurement: the estimate was 1.55x and 1.2x, against 1.224x and 1.200x measured here.
- **Design candidates not built (PROPOSED):**
  - *Provenance-labelled lookup.* Walk one union shape, tag each widened value with the worlds that justify it, and cut a trie path whose label set empties. It removes (a), but not the per-word refutation cost of (b), and it needs a provenance column through every morph-rule edit.
  - *String-level residual.* A piece and the clean world can spell the same underlying string through different nodes, for example a skipped `p?₀` against a taken one. Dropping pieces whose strings the clean world already spells (an NFA inclusion test over about 10 nodes and 4 segments) would save their walks. Not measured.
  - *Run restoration* (machine#635, optional-run-enumeration). It finds `PRE+R0` directly without hc.dll's pairing, but it changes the parse set: owner decision.
- **Expected gain:** none against main. This entry is the cost of #392's fix:
  - exact default: +22.4% (features) and +20.0% (no features) on the synthetic stress set, +0.30% on the 58 fixtures, and +6.8% on the exhaustive sweep;
  - #614: +114%, +52%, +0.18% and +3.5%.
- **Parity risk:**
  - The default is exact against T on every measured word.
  - Its soundness rests on the residual condition (path-based downstream) and on the count premises.
  - A grammar outside the premises falls back to residual pieces without counts, or to the whole split. Both are exact, at higher cost.
  - hc.dll's capture order is inferred from runs (13 grammars, both matcher directions), not read in C#.
  - Tested at #614's head: k = 2 skipped nodes (`skipped-two-optional.xml`, with and without features, against hc.dll `GenerateWords`), a middle-context rule (`skipped-middle-context.xml`: clean pairing only), and the right-to-left probe. Untested: switches of unequal length. A mutation that drops the "later pairing touching a dirty node" filter changes no output on 3,402 words of a random k = 2 grammar, so that filter is defensive and unreachable by any test found.
- **Memo/cache?** No.
- **Prior art:** assumption-based truth maintenance (labels per world) and provenance semirings motivated the world split. Neither is used directly.
- **Where in PanGloss:**
  - `rust/crates/pg-rules/src/metathesis.rs`: `site_pairs`, `analyze_with_pattern`, `residual_pieces`, `fit_counts`, `count_plan`.
  - `rust/crates/pg-rules/src/stratum.rs`: the cascade's `hc_shapes` and `residual`, and the extra words after `apply_mrules`.
  - `rust/crates/pg-rules/src/word.rs`: `pairing_world`.
  - C#: `AnalysisMetathesisRuleSpec.ApplyRhs`.
- **Issues:** PanGloss #392, #393, PR #614; sillsdev/machine#649.
- **Next step:** run restoration (machine#635) enumerates the placements of skipped optional nodes directly; grade it with `generation_truth.py` (deleted in #1623; take it from git at 28370712b) against #614 (exact on the stress grammar, +114% work). The worlds design is kept here as measured prior art; its code is not in the tree.
- **History:**
  - 2026-12-02: decomposed and measured #614.
  - 2026-12-02: built and measured the exact pairing-worlds prototype: +22.4% and +20.0%, misses +10%. Found that hc.dll's pairing depends on the matcher's direction.
  - 2026-12-02: owner approved landing the exact design despite +22.4% on the synthetic stress grammar (real grammars +0.3%); switch removed, one code path.
  - 2026-12-02: owner chose to land #614 ("Land #614 now, design better", 23:13 UTC): exact to truth on the stress grammar, +114% there and +0.18% on 58 real metathesis fixtures. Run restoration may replace it.
  - 2026-12-03: review round. Splits now apply only when the switches are adjacent (a middle-context rule keeps the clean pairing), hc.dll `GenerateWords` evidence added for the default and right-to-left directions, the right-to-left sibling fixture staged and sent to fpc#110, tests for k = 2 and the featureless spelling merge added. PR #722 (the worlds prototype) is superseded.
