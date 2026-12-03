# 138: hc.dll tests a root's disjunctive allomorph environments at each infix piece and blocks a root it should not; PanGloss tests them over the whole root

Kind: behavioural (C# defect, sillsdev/machine#630, confirmed reference defect).
Status: temporary: remove when machine#630 lands and the oracle pin moves. Then delete this entry. Upstream: sillsdev/machine#630 (open; the fix in #631 was closed unmerged) and the suite case `edge-cases/infix-split-root-allomorph-environment` in sillsdev/fieldworks-parser-conformance, whose `ginabas` row is hc.dll's (no parse) and whose `status.yaml` `reference-defect` row gives the intended answer. Owner decision 2026-12-02: PanGloss gives the answer a fixed Machine will give.

Reference-defect rows: `edge-cases/infix-split-root-allomorph-environment` (sillsdev/machine#630).

## Decision

An infix splits a root into pieces (`gabas` plus infix `in` is `g`, `in`, `abas`), and the pieces are one application of one root allomorph. `Allomorph.IsWordValid` runs its checks `foreach morph in word.GetMorphs(this)`, so once per piece, and the disjunctive check (a free-fluctuation-excluded earlier allomorph whose environments hold blocks this one, lines 127-135) uses each piece's own span. In the grammar `InfixSplitRootAllomorphEnvironment`, `gabs / _ V` is an allomorph of the root and `gabas` is the elsewhere form. The infix's `i` follows the first piece `g` but is not the root's right context. hc.dll tests `gabs / _ V` on the piece `g`, finds a vowel after it, counts `gabs` as applicable and blocks `gabas`, so `ginabas` has no parse. The intended answer is `ROOT+INF|ginabas`.

PanGloss blocks a root at a piece only when the disjunctive candidate holds at that piece, as hc.dll does, and also holds over the hull of the whole application: the first piece's start to the last piece's end, so both the left and the right context are taken at the application's outer edges. The hull only licenses; it never blocks a candidate that hc.dll lets pass (`pg-rules/src/validity.rs`, `application_span`). The application is `MorphRecord::application`, minted when a root or affix first appears and kept by every piece split from it, in every trace mode; it is not `observation_occurrence`, which is diagnostic and zero outside observation mode. A root that is not split has one piece, so its span is unchanged, and the second root of a compound is a different application even when it has the same allomorph.

The root's own environment check stays per piece, as hc.dll does it. That asymmetry is deliberate: the suite pins per-piece own environments (`discontinuous-morph-environment`, `zuexbu` and `zuixdu` give no parse, with no `reference-defect` row). PanGloss gives a fixed answer only where a confirmed row exists, so the own-environment check follows only if the suite adds rows for it, for example if Machine adopts #631 whole.

| word | hc.dll today | PanGloss (intended) |
|---|---|---|
| `ginabas` | no parse | `ROOT+INF\|ginabas` |
| `gabsa`, `gabas`, `ginabsa` | parse | unchanged |
| `ginabs`, `ginabasa`, `gabasa` | no parse | unchanged |

## C# site

`Allomorph.IsWordValid` (`Allomorph.cs` 105-140): own environments at line 112, disjunctive candidates at 127-135, both inside `foreach morph in word.GetMorphs(this)`.

## Rust site

`pg-rules/src/validity.rs`, `allomorphs_valid_impl`, the root arm's disjunctive candidate loop, and `application_span`.

## Verification

The suite case `conformance/edge-cases/infix-split-root-allomorph-environment` (`ginabas` graded on its `intended` answer by `conformance_fixtures_gate`); `rust/crates/pg-parse/tests/infix_split_application_gate.rs` (a compound of two roots of one allomorph, both directions, with and without an observer); the fixture stays in `rust/tools/known-conformance-divergences.txt` because the C# driver cannot grade `intended`.

## A split root inside a compound

A split root inside a compound (`ginabasgabas` in the gate's compound grammar) gets the same whole-span licensing: hc.dll blocks it at the piece `g` for the same reason, and PanGloss parses it as `ROOT+INF|ginabasgabas`. The suite row names only the bare word `ginabas`; an fpc row for the compound word is requested. Until it exists this word is a divergence without a row.

## The blocking direction

A candidate `# _ #` holds on no single piece of `ginabas` but holds over the whole root. If #630's intended semantics test the candidate once over the whole root, a fixed Machine would block `gabas` there, where hc.dll parses it. No `reference-defect` row covers that, so PanGloss keeps hc.dll's answer: the hull licenses and never blocks (`a_candidate_that_holds_only_over_the_whole_split_root_does_not_block_it` pins it). The conformance lead was asked on 2026-12-03 whether #630's intended semantics block too; if the ruling says so, a row and a follow-up PR add the blocking direction and this entry changes. Circumfix pieces, the affix arm and the guessed-root arm keep per-piece spans, and a word that has run out of application ids (`NO_APPLICATION`) keeps per-piece spans for the records it could not number.
