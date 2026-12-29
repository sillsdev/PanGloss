# HC-Rust / hc.dll permanent differences

This folder lists only the places where `pg-parse`/`pg-rules`/`pg-featstruct`/`pg-grammar` (the Rust
port, "HC-Rust") differs from the founding oracle, `SIL.Machine.Morphology.HermitCrab`'s C#
implementation (`hc.dll`), and is **planned to stay different**. Each entry is an intentional,
long-standing difference.

- Upcoming fixes, speedups and unproven equivalences are GitHub issues in
  [sillsdev/PanGloss](https://github.com/sillsdev/PanGloss/issues), not entries here.
- Retired entries (fixed, optimized, moot, or moved to an issue) live in git history; see
  [Retired entries](#retired-entries).
- Per the repo rule, HC-Rust must never produce a different parse than C# without that difference
  being documented here (and, if Rust believes its behaviour is an improvement, reported in a Machine
  issue). A new difference that is meant to stay gets an entry; one that is work-in-progress gets an issue.

## The oracle rule and reference defects

`hc.dll` stays the oracle, with one exception (owner decision 2026-12-02, #725): on a **confirmed
reference-defect row** PanGloss gives the answer a fixed Machine will give, and never reproduces the
defect. A row is confirmed when a `sillsdev/machine` issue names the defect and the conformance
suite's `status.yaml` carries a `reference-defect` row for the word. Every such difference is a
**temporary** entry here (status "remove when machine#N lands and the oracle pin moves"), its fixture
pins the intended answer, and the harness grades those words against the intended answer instead of
`hc.dll`'s row. An entry of this kind names its suite cases on a `Reference-defect rows:` line.

## What counts as an entry

One entry per distinct mechanism-level difference between the two engines that is planned to stay,
traceable to a specific C# file/method and a specific Rust file/function.

## Kinds

- **`behavioural`**: the two implementations can produce different parses for some input.
- **`efficiency`**: same observable parses, different work or memory.
- **`representational`**: same behaviour, different data model or API shape.
- **`unported`**: a C# feature/branch Rust does not implement; the entry says what happens if reached.
- **`diagnostic`**: a Rust-only report or tool behaviour with no parse difference.

## File naming

One file per entry:
- Legacy entries: `docs/divergences/NNN-short-slug.md`, `NNN` a zero-padded three-digit number assigned in discovery order. Numbers are never reused or renumbered; retired numbers stay listed under [Retired entries](#retired-entries), so gaps in this folder are expected.
- New entries: `docs/divergences/gh-<issue>-short-slug.md`, named after the GitHub issue that tracks the divergence (for example `gh-1742-foo-bar.md`), so parallel pull requests never contend for the next sequential number.

## Finding the entry for a file

- **From a C# file or Rust module:** grep this folder's `## C# site` / `## Rust site` lines (for example `rg "## C# site|## Rust site" docs/divergences`).
- **Listing active entries:** every active entry is its own Markdown file directly under `docs/divergences/` (`NNN-short-slug.md` or `gh-<issue>-short-slug.md`).

## Partial-feature grammars (policy)

PanGloss deliberately covers three kinds of grammar and everything between them: **featureless (XAmple-style)** grammars whose phonemes are bare spellings, **full HermitCrab feature grammars**, and **partial-feature grammars** in which only some phonemes carry some features. A phoneme gains features one at a time, and every stage must parse without a complete feature set (owner decision 2026-11-05; `docs/adr/0009-partial-feature-grammars.md`).

hc.dll was built for the fully featured end. Where its behaviour on a featureless or partial grammar comes from a *missing* feature (a built-in spelling that survives only on featureless segments, a subsumption test that fails when a segment lacks a value), PanGloss keeps the generous behaviour a grammar with the feature would show, and records it here as a true divergence. Entries: 128, 129. The policy covers rewrite rules and morphological rules (entries 128, 129) only; allomorph environments match by hc.dll subsumption and fail a segment that lacks a pinned feature (#629) or whose values the pin does not all contain (#634). Rules for adding one: the difference must come from the missing feature; it needs a staged fixture whose `words.yaml` records PanGloss's answers (`# oracle-provenance: forward-synthesis`) and an `oracle-conformance-known-divergences.json` entry pinning hc.dll's mismatch; and the FST must not under-propose relative to the parser. Other differences stay parity bugs.

## Active entries

Active entries are self-describing files directly under `docs/divergences/` (`NNN-slug.md` legacy or
`gh-<issue>-slug.md` new) — there is no hand-maintained active status table here, so parallel pull
requests do not conflict on a shared index. To search by implementation site or kind, grep this
folder (for example `## C# site` or `## Rust site`). `divergence_catalogue_gate` checks that every
entry has a unique id, is non-empty, and starts with a `# ` title heading.

## Retired entries

These entries were removed from this folder. Their latest pre-retirement files are intact at commit
`995cb27a` (for example `git ls-tree 995cb27a docs/divergences/` then
`git show 995cb27a:docs/divergences/<file>`). Entries that
went to an issue are open work, not permanent differences. Evidence under `evidence/` and `history/` is kept.

| id | title | went to |
|---|---|---|
| 001 | Analysis syntactic-FS fold: Add vs PriorityUnion | Superseded by Exact fold (149f88df); residual is 002; git history |
| 002 | Analysis syntactic-FS fold: exact inverse of synthesis | #26 |
| 003 | Compounding homophone-disjunction collapse | Fixed in Rust (or not a bug); git history |
| 004 | `Word::current_non_head()` index vs last-element | Fixed in Rust (or not a bug); git history |
| 005 | Prefix-commutes-with-compounding misdiagnosis | Not a bug; git history |
| 006 | Discontinuous-morph environment anchoring (W3.3) | Fixed in Rust (or not a bug); git history |
| 007 | `ModifyFromInput` char-def staleness | Fixed in Rust (or not a bug); git history |
| 008 | Morph-attribution drop on input-morph subsumption | Fixed in Rust (or not a bug); git history |
| 009 | Analysis-side `char_def` staleness in rewrite rules | Fixed in Rust (or not a bug); git history |
| 010 | Root lookup needs unification, not char-def identity, on feature-bearing tables | Fixed in Rust (or not a bug); git history |
| 011 | Missing word-initial epenthesis synthesis site | Fixed in Rust (or not a bug); git history |
| 012 | RTL analysis direction inversion for multi-node targets | Fixed in Rust (or not a bug); git history |
| 013 | Boundary node counted as a spurious epenthesis site | Fixed in Rust (or not a bug); git history |
| 014 | Iterative epenthesis cascading | Fixed in Rust (or not a bug); git history |
| 015 | Deletion-composition loses candidates behind an interposed Optional | Fixed in Rust (or not a bug); git history |
| 016 | `RewriteMode::Simultaneous` real semantics | Fixed in Rust (or not a bug); git history |
| 017 | RTL + bounded quantifier: shallow-reverse mirror risk | Code fixed; status text under #36 |
| 018 | Realizational-FS diff: failed unify nulls the FS in C#, kept in Rust | #29 |
| 019 | Root-allomorph trie previously mis-indexed pattern allomorphs | Fixed in Rust (or not a bug); git history |
| 021 | Guesser FFI symbols could return an unmarked guessed analysis | Fixed in Rust (or not a bug); git history |
| 022 | `Morpher.MaxStemCount`: hardcoded then made configurable | Fixed in Rust (or not a bug); git history |
| 023 | `AnalysisStateKey` representation: interned ids vs live references | Moot after memoization removal (045); git history |
| 025 | Two in-flight re-entrancy guards where C# has one | Moot after memoization removal (045); git history |
| 029 | Declared morpheme tags can vanish from the compiled lexc alphabet at depth | #30 |
| 030 | Disjunctive-allomorph / free-fluctuation re-check (W3.2), formerly deferred | Fixed in Rust (or not a bug); git history |
| 031 | Analysis cascade memoization | Moot after memoization removal (045); git history |
| 032 | Template-battery memoization | Moot after memoization removal (045); git history |
| 033 | Final-template analysis pruning | #27 |
| 034 | Stratum analysis-state merging | #26 |
| 035 | Template/slot feature collisions and widening | #26 |
| 036 | Zero-width morpheme identity preservation | Machine #500/#556 attribution port from PR #9; suite fixtures and `truncate_morphotactic_identity.rs`; see [conformance suite](../design/conformance-suite.md) |
| 037 | Oracle annotation ordering instability | #64 (machine#506); corrected Machine #500/#556 semantics ported from PR #9, with complete occurrence/application-order regressions; see [conformance suite](../design/conformance-suite.md) |
| 038 | Edge-segment prefilter | Optimized in Rust; git history; Machine PR #574 |
| 039 | fwdata circumfix conditioning encoding | Fixed in Rust (or not a bug); git history |
| 040 | FST rewrite/metathesis compilation was blind to cross-table shared representations | Fixed in Rust (or not a bug); git history |
| 041 | Oracle-side (`pg-rules`) phonological/metathesis/allomorph resolution defaulted to table 0 | Fixed in Rust (or not a bug); git history |
| 042 | Metathesis relocation left a stale origin-table char-def identity at the surface-match gate | Fixed in Rust (or not a bug); git history |
| 043 | Synthesis-direction stratum reassignment diverged from hc.dll's surface rendering | Reverted in Rust to match hc.dll; git history |
| 044 | RTL rewrite-rule FST construction refused `Segments`-shaped patterns entirely | Fixed in Rust (or not a bug); git history |
| 048 | `batch --stats` parsed each HC word twice | Optimized in Rust; git history |
| 050 | A part-of-speech-scoped deletion blocks metathesis analysis of other words | Fixed in Rust; still open upstream (machine#520); #28 |
| 051 | Invalid snapshot environments refused the whole grammar | #35 |
| 053 | Grouped ad hoc prohibitions were omitted from `.fwdata` imports | Fixed in Rust (or not a bug); git history |
| 054 | `.fwdata` word-boundary identity was inferred from a missing marker record | Fixed in Rust (or not a bug); git history |
| 058 | Repeated environment alpha variables lose agreement in HC-Rust | Fixed in Rust on main (7638a6e5) |
| 065 | A nullable environment is rejected at the word edge | Fixed in Rust on main (7638a6e5) |
| 066 | Repeated alpha environments require optional FST proposals | Lower-level proposal work fixed; whole-backend admission superseded by 116 |
| 067 | Ambiguous disagreement requires confirmed membership proposals | Lower-level proposal work fixed; whole-backend admission superseded by 116 |
| 068 | Permanent refusal reasons for unauthorable rewrite variants | #31 |
| 069 | Analysis binds an alpha feature overwritten by the replacement | Fixed in Rust on main (7638a6e5) |
| 071 | Literal rewrite unapplication needs StrRep identity | Accepted upstream (machine#538); git history |
| 072 | Provisional letter units | #32 |
| 073 | Provisional letters excluded from classes with conditions | #32 |
| 074 | Featureless phonemes excluded from classes requiring values | #32 |
| 075 | Provisional definitions always apply | #32 |
| 079 | Partial explicit classes in ambiguous-disagreement proposals | Fixed in Rust on main (7638a6e5) |
| 081 | Inflectional process allomorphs require their classes | Fixed in Rust (or not a bug); git history |
| 082 | Inflectional circumfixes require the prefix half's classes | Fixed in Rust (or not a bug); git history |
| 083 | Narrowing unapplication loses an RHS match across an interposed Optional | Accepted upstream (machine#540); stale text under #36 |
| 087 | Narrowing unapplication unions the LHS into the matched RHS nodes | #33 |
| 088 | Grammar health compared stored analyses serially and import repeated provenance work | Optimized in Rust; git history |
| 090 | Morphological and allomorph-environment matching lost segment identity on wide featureless tables | Fixed in Rust (or not a bug); git history |
| 091 | Featured grammars lost segment identity in allomorph and rewrite environments | Fixed in Rust; C# keeps no identity for a listed class of segments with features, which PanGloss now matches (#1895); git history |
| 092 | Compounding analysis trace nodes: `CompoundingRuleAnalysis` with the subrule index where C# master emits `MorphologicalRuleAnalysis` | #34 |
| 093 | `Morpher.DeletionReapplications` was never read: deletion unapplication always ran one pass | Fixed in Rust (or not a bug); git history |
| 094 | FieldWorks `<HC><MaxRoots>` was never read: every project compounded at most two stems | Fixed in Rust (or not a bug); git history |
| 095 | The untraced affix-template battery runs a slot batch once for every template that shares it | Optimized in Rust; git history |
| 096 | FieldWorks `<HC><MergeAnalyses>` was never read: analyses were always merged | Fixed in Rust (or not a bug); git history |
| 098 | FieldWorks `<HC><GuessRoots>` was never read; PanGloss guessed only on `--guess` | Fixed in Rust (or not a bug); git history |
| 099 | FieldWorks `<HC><MergeMSAs>` was never read: equal MSAs loaded as separate morphemes | Fixed in Rust (or not a bug); git history |
| 100 | A malformed HCLoader boolean is a warning in PanGloss but loads no parser in FieldWorks | #35 |
| 101 | FieldWorks `<HC><MakePartialsFinal>` was never read: final templates were enforced only by a CLI flag | Fixed in Rust (or not a bug); git history |
| 102 | Clitic rules and blocking strata (Machine #529) were unported | Fixed in Rust (or not a bug); git history |
| 103 | A re-inserted segment-class node had no identity on a featureless grammar | Fixed in Rust (or not a bug); git history |
| 104 | Expansion unapplication loses an RHS match across an interposed Optional | Fixed on main; git history |
| 105 | Lexical-lookup alternatives are replayed against stem-name and MPR gates before synthesis | Optimized in Rust; git history |
| 109 | Required-slot look-ahead | Optimized in Rust; git history |
| 110 | Shared template walk dead mask for required-slot look-ahead | Optimized in Rust; git history |
| 111 | Ordered required-slot look-ahead | Optimized in Rust; git history |
| 112 | Unbounded-run purity for required-slot look-ahead | Optimized in Rust; git history |
| 113 | Analysis-selected affix allomorphs guide synthesis | Optimized in Rust; git history |
| 114 | Realizational rule synthesis application cap | Fixed in Rust; git history |
| 115 | Alpha-variable environment matching loses alternatives | Fixed in Rust in PR #13; git history |
| 116 | FST alpha-variable environment support | Planned: broken until the alpha variable FST fix; tracked in [#80](https://github.com/sillsdev/PanGloss/issues/80); git history |
| 117 | Ad hoc allomorph prohibitions covered only the last MSA copy of a multi-MSA stem | Fixed in Rust (PR #101, issue #99). Source: the Rust port's fwdata compile step (`pg-grammar/src/compile/lexicon.rs` kept one allomorph id per GUID; `compile/mod.rs` `strata_assign_co_occurrence` attached the rule to it). C# verdict: `hc.dll` and `HCLoader.LoadAllomorphCoOccurrenceRules` (`Src/LexText/ParserCore/HCLoader.cs:2212-2238`, `Permute` 2240-2258, FieldWorks commit `620cd9903f46941ee85947615dba15c8888c8e7a`) keep every copy and emit one Exclude rule per copy and per combination; an `hc.dll` replay of the equivalent XML (rule on the last copy only parses, on every copy no parse) confirms C# is correct and HC-Rust was wrong. Case `pg-parse/tests/adhoc_allomorph_copies.rs`; git history |
| 118 | Ad hoc allomorph prohibitions covered only the first copy of an affix allomorph: one MSA, one environment pass or one circumfix pairing | Fixed in Rust in PR [#102](https://github.com/sillsdev/PanGloss/pull/102) (Rust port, fwdata compile step; the compiler indexed one copy per allomorph guid): every affix copy is indexed, one per MSA rule and per environment pass (`HCLoader.cs:1167-1178`), and every circumfix pairing is indexed under the circumfix lexeme form, never a half (`HCLoader.cs:1100-1122`); refusal and lineage handle several copies; C# verdict: `HCLoader.LoadAllomorphCoOccurrenceRules` (`HCLoader.cs:2212-2238`, FieldWorks `620cd9903f46`) attaches a rule to every registered copy, `hc.dll` (machine `aab4c598`) replay of the two-MSA affix case matches, a prohibition naming a circumfix half emits no rule and only warns, as HCLoader does (the `adhoc-prohibition-affix-environment-copies` case, with a half-only `ga` control, parses on `hc.dll`); environment-pass parity is by source reading only; cases `pg-parse/tests/adhoc_affix_copies.rs`; git history |
| 119 | Ad hoc morpheme prohibitions reached only the main entry, not the variant entries that borrow its MSA | Fixed in Rust in PR [#102](https://github.com/sillsdev/PanGloss/pull/102) (Rust port, fwdata compile step; `msa_guid_index` was keyed by `xml_key`, which a variant stem makes `{variant}#{msa}`): morphemes are indexed under their source MSA and every copy gets a rule per cross-product choice; C# verdict: `HCLoader.AddEntry` (`HCLoader.cs:730`) registers variants under the main MSA and `LoadMorphemeCoOccurrenceRules` (`HCLoader.cs:2262`, FieldWorks `620cd9903f46`) attaches to every copy, `hc.dll` (machine `aab4c598`) replay of the variant case matches; case `pg-parse/tests/adhoc_morpheme_variant_copies.rs`; git history |
| 122 | Metathesis between featureless phonemes: hc.dll finds `akta` (1 analysis), PanGloss found none | Fixed in Rust in [#162](https://github.com/sillsdev/PanGloss/issues/162) (Rust port: the metathesis matcher ignored segment spelling on a featureless grammar, so its natural classes matched every segment); C# verdict: `hc.dll` (machine `4d9b454d`) replay of `conformance-staging/edge-cases/metathesis-featureless-phonemes`; git history |
| 123 | Metathesis rule with a middle context: hc.dll finds neither `tika` nor `kita`, PanGloss finds `kita` | Fixed in C# by [machine#619](https://github.com/sillsdev/machine/issues/619) (fix `293f6f8d`, sillsdev/machine#620), included in the oracle pin at fpc `790536a1`; see 127 below; git history |
| 127 | hc.dll drops the middle context of a metathesis rule in analysis; PanGloss keeps it | Fixed in C# by [machine#619](https://github.com/sillsdev/machine/issues/619) (fix `293f6f8d`, sillsdev/machine#620); the conformance pin bump to fpc `790536a1` (#1017) moved the reference to the intended answer, so `edge-cases/metathesis-middle-context` and `-emptied-edges` are ordinary parity; `pg-rules/tests/metathesis_gate.rs::metathesis_middle_context_node_round_trips` stays; git history |
| 131 | Lexical lookup proposes only the matched root allomorph | Fixed in C# by [machine#627](https://github.com/sillsdev/machine/pull/627), included in oracle pin `1ddef2bd`; `edge-cases/lexical-lookup-sibling-allomorphs` and `pg-parse/tests/lexical_lookup_matched_allomorph.rs` cover the behavior. The former pin `4d9b454d` parsed `bu` as `BU|bu`; the new pin and PanGloss reject it. |
| 139 | hc.dll excludes from a group of inflection classes only a word carrying every excluded class; PanGloss excludes a word carrying any one | Fixed in C# by [machine#668](https://github.com/sillsdev/machine/issues/668) (sillsdev/machine#669); the conformance pin bump to fpc `c07a4ed` brought the fixed reference, and `edge-cases/excluded-classes-any-of` is now plain rows. |

Issue numbers are in [sillsdev/PanGloss](https://github.com/sillsdev/PanGloss/issues); the `#NN` entries
above refer to work tracked there.

## Evidence and upstream reporting

For each active shared concern, record a Machine issue link, any fix PR or posted PR comment,
Rust implementation status, exact fixture location, and what was actually run at which commits.
An issue is not a fix PR; a posted comment is not a patch; a unit test is not a conformance grammar.
A green test with the fix disabled is not evidence that the fix is necessary. A grammar mutation
proves fixture sensitivity, not an engine fix-removed regression. Compare complete identity
multisets and statuses; skips, caps, missing rows and timeouts are not alignment passes.
Rust-only implementation bugs need not become Machine issues. Shared semantic concerns and
C# oracle dependencies do; classify hypotheses and coverage gaps without presenting them as bugs.

Audit: PanGloss `0006b938` (including Exact `149f88df`); Machine conformance base `8bad1934`;
Machine #493 merged at `52d069f8`. Live PR states checked 2026-09-15; 049 and 050 added 2026-09-25 against PanGloss `6ca152d0` (v0.4.0) and Machine conformance `34215889` (pin moved to `f412c252` on 2026-09-26, after #480 was rebased). Historical notes below
`history/` are dated evidence, not substitutes for checking the current head.
