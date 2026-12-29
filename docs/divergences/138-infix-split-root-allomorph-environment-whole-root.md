# 138: hc.dll tests a root's or circumfix's allomorph environments at each piece; PanGloss tests them over the whole span, in both directions

Kind: behavioural (C# defect, sillsdev/machine#630, confirmed reference defect).
Status: temporary: remove when machine#630 lands and the oracle pin moves. Then delete this entry. Upstream: sillsdev/machine#630 (open; the fix in #631 was closed unmerged) and the suite cases named below in sillsdev/fieldworks-parser-conformance (fpc#121 at cad833e4), whose `status.yaml` `reference-defect` rows give the intended answers, derived from the #631 build on d492d100. Owner ruling 2026-12-03: a split root's allomorph environment is evaluated over the whole span, in both directions; the same ruling covers a circumfix's merged environment (PanGloss#1141). Owner decision 2026-12-02: PanGloss gives the answer a fixed Machine will give.

Reference-defect rows: `edge-cases/infix-split-root-allomorph-environment`, `edge-cases/discontinuous-morph-environment` (sillsdev/machine#630).

Words: `ginabas`, `ginabs`, `ginabasgabas` and the circumfix word `ðíóééïòêòëîì` (cell `circumfix`) in the first fixture, and, in its cell `redup` (sillsdev/fieldworks-parser-conformance#327, not yet in the pin), `ķőļőţā`; `zuexbu`, `zuixdu` in the second.

## Decision

An infix splits a root into pieces (`gabas` plus infix `in` is `g`, `in`, `abas`), and the pieces are one application of one root allomorph. `Allomorph.IsWordValid` runs its checks `foreach morph in word.GetMorphs(this)`, so once per piece, and the disjunctive check (a free-fluctuation-excluded earlier allomorph whose environments hold blocks this one, lines 127-135) uses each piece's own span. In the grammar `InfixSplitRootAllomorphEnvironment`, `gabs / _ V` is an allomorph of the root and `gabas` is the elsewhere form. The infix's `i` follows the first piece `g` but is not the root's right context. hc.dll tests `gabs / _ V` on the piece `g`, finds a vowel after it, counts `gabs` as applicable and blocks `gabas`, so `ginabas` has no parse. The intended answer is `ROOT+INF|ginabas`.

PanGloss tests a root's or an affix's own required environments and its disjunctive candidates once over the hull of the whole application: the first piece's start to the last piece's end, so the left context is taken at the application's outer left edge and the right context at its outer right edge. A candidate blocks iff it holds over the hull, and the root's own environment must hold over the hull. A reduplicating affix that copies part of a root on both sides of inserted material splits the root the same way. This runs in both directions: a candidate that holds at a piece but not over the hull no longer blocks (`ginabas` in the licensing grammar), and one that holds over the hull but at no piece now blocks (`ginabas` with `# _ #`). The application is `MorphRecord::application`, minted when a root or affix first appears and kept by every piece split from it, in every trace mode; it is not `observation_occurrence`, which is diagnostic and zero outside observation mode. A root that is not split has one piece, so its span is unchanged, and the second root of a compound is a different application even when it has the same allomorph; a word that has run out of application ids (`NO_APPLICATION`) keeps per-piece spans for the records it could not number.

| case | word | hc.dll today | PanGloss (intended) |
|---|---|---|---|
| `infix-split-root-allomorph-environment` (cell `circumfix`, one Require environment `/ V _ ... _ C`) | `ðíóééïòêòëîì` | no parse | `PRE+CIRC+ROOT+SUF\|ðíóééïòêòëîì` |
| `infix-split-root-allomorph-environment` (`gabs / _ V`) | `ginabas` | no parse | `ROOT+INF\|ginabas` |
| `infix-split-root-allomorph-environment` (`gabs / # _ #`) | `ginabas` | `ROOT+INF\|ginabas` | no parse |
| same | `ginabs` | no parse | `ROOT+INF\|ginabs` |
| `infix-split-root-allomorph-environment` (`gabs / # _ V`, compound) | `ginabasgabas` | no parse | `ROOT+INF\|ginabasgabas` (control `dinom`: `FREE+INF\|dinom`) |
| `infix-split-root-allomorph-environment` (cell `redup`, `/ _ #`, root split by reduplication) | `ķőļőţā` | no parse | `ROOT+RED\|ķőļőţā` |
| `discontinuous-morph-environment` (required `/ _ u`) | `zuexbu`, `zuixdu` | no parse | `BADONE+BINF+SUFB\|zuexbu`, `BADTWO+BINF+SUFB\|zuixdu` |
| all the cases' other words, `gabsa`, `gabas`, ... | | parse or no parse | unchanged |

## C# site

`Allomorph.IsWordValid` (`Allomorph.cs` 105-140): own environments at line 112, disjunctive candidates at 127-135 (`AllomorphEnvironment.IsWordValid` anchors the context on each piece's `Range.Start.Prev` and `Range.End.Next`), both inside `foreach morph in word.GetMorphs(this)`.

## Rust site

`pg-rules/src/validity.rs`, `allomorphs_valid_impl`, the root arm's and the affix arm's own environment check and disjunctive candidate loop, and `application_span`. A circumfix's two halves are records of one application (`transfer.rs` mints one `application` for every run of an affix), so its merged environment is tested over their hull.

## Verification

The suite cases above (their rows graded on `intended` by `conformance_fixtures_gate`); `rust/crates/pg-parse/tests/infix_split_application_gate.rs` (the five fpc words, a compound of two roots of one allomorph, both directions, with and without an observer, and the full hc.dll table with the divergent words named). The fixtures stay in `rust/tools/known-conformance-divergences.txt` because the C# driver cannot grade `intended`.

## Scope

The hull applies to a root split into pieces and to an affix whose runs are pieces of one application (a circumfix's prefix and suffix halves, a reduplicating affix with several inserted runs, an affix split by a later infix); an infix is one run, so its span is its own. The guessed-root arm keeps per-piece spans. A `SubsumedChild` record takes its host's range, so it is never a piece of an application and keeps its per-record span (`MorphRecord::shares_application`; `word/tests.rs`). No grammar-level case reaches this, so it is pinned by a unit test only.
