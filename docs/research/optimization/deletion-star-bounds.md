# deletion-star-bounds

Ledger entry (format: `.claude/skills/optimization-research/references/ledger-format.md`). Back to the [ledger](README.md).

- **Status:** landed with PanGloss#1036 (PR #1108). Two exact bounds and run gating keep the single-star deletion design cheap; the third bound, the partial-aware final-template refusal, landed first as #1155. Against main (which has #1155): Mbugwe 1,500 words 1.22x work, Indonesian 1.28x (70 words), Cebuano 1.04x, Northern Sami 1.03x, Amharic 1.02x, the other five grammars within 1.2% either way; 0 status changes and 0 readings gained or lost on 12,168 words.
- **Blowup it targets:** a one-segment deletion restores one star (`ITERATIVE`, `OPTIONAL`) per place, and the star is kept after an affix takes a copy from it (`absorb_stars`). An affix whose every segment comes from star copies is undone without changing the shape, so invisible un-applications stack in every order the morphotactics allow and almost all die at root lookup. Without the bounds Mbugwe cost 6.09x main's work on 153 words, with words newly capped and readings lost.
- **Mechanism:** in `rust/crates/pg-rules/src/rewrite/deletion/deletion_star.rs`.
  1. *Run gating and the bleeding bound* (`run_capable`, `StarFacts::bled_run`): a star is iterative only if one application can delete two adjacent targets. When the rule just before the deletion in its stratum rewrites, unconditionally and in one step, every target that has a target neighbour agreeing on its variables into a non-target (a lengthening before a short-vowel deletion), no adjacent pair reaches the deletion, so the place gets one plain optional copy per subrule.
  2. *Pre-image pinning* (`StarFacts::preimage_ids`; `NodeFlags::PINNED`, `Shape::unpinned`): a restored copy stands for a segment that entered the deletion's stratum and was deleted there. Its spelling set is pinned to the backward closure of the deletion's target through the stratum's earlier rewrites (environments ignored). The pin is dropped at the stratum boundary.
  3. *Partial-aware final-template refusal* (landed as #1155; `partial_aware_reach`, computed once per morpher in `pg-parse/src/morpher.rs`): removes the template-rule-template chains the star feeds.
  Two exactness fixes ride with the star: `pg-fst/src/traverse.rs` keeps the fewest-hops path when two paths reach a state, and `rewrite/env.rs::read_position` reads the position of a zero-width capture, so a star is not read twice.
- **Where in PanGloss:** `rewrite/deletion/deletion_star.rs`, `rewrite/deletion/deletion_unapply.rs` (`unapply_deletion`), `rewrite/mut_shape.rs`, `morph/transfer.rs`, `morph/analysis_affix.rs`, `stratum/analyzer.rs`, `pg-shape`. In C#: `NarrowAnalysisRewriteRuleSpec.Unapply` (sillsdev/machine#670 adds the star); neither bound exists there.
- **Expected gain:** measured, `pangloss batch --threads=1 --work-columns`, work steps, 1,500 words per grammar (206 Aweti, 673 Amharic, 70 Indonesian, 2,219 etu), release binary of main (3e08d7bd5) against this branch.

  | grammar | work vs main | readings and statuses |
  |---|---|---|
  | Mbugwe | 1.219x (870.0M to 1,060.4M) | identical |
  | Indonesian | 1.277x | identical |
  | Cebuano | 1.042x | identical |
  | Northern Sami | 1.031x | identical |
  | Amharic | 1.019x | identical |
  | Tamil | 1.000x | identical |
  | Sena | 1.000x | identical |
  | etu | 1.000x | identical |
  | Aweti | 0.990x | identical |
  | Swahili | 0.988x | identical |

  Against the pre-bound-3 main the Mbugwe 1,500 words cost 2,925.6M, so the star with all three bounds is 0.36x of that. The worst Mbugwe word is 21x main's work (161,740 to 3.41M steps), then 8.3x and 7.7x; all finish with main's readings.
- **Parity risk:** none intended: the bounds only drop analyses no derivation can confirm. Bleeding: a surviving adjacent pair would need its second member's neighbour to be a target after the earlier rule, which that rule's unconditional rewrite rules out. Pinning: by backward induction a deleted segment's value meets the closure at every point between stratum entry and the deletion; an affix or root segment enters with its own char def's features (no modify, no natural-class insert), so that char def is in the pin. The pin is `None` (no pinning) on a featureless grammar, a table over 64 spellings, or a grammar that rewrites stem segments morphologically.
- **Memo/cache?** No.
- **Prior art:** none external.
- **Issues:** sillsdev/PanGloss#1036; sillsdev/machine#670.
- **Next step:** Mbugwe's residual 1.22x is invisible un-applications of single-vowel prefixes taking copies of a run-capable glide-deletion star whose environment-free pin admits nearly every vowel; an environment-aware closure (pre-images per neighbour class) would tighten it.
- **History:** 2026-12-10 bounds 1-2 and 3 measured on the prototype; 2026-12-14 rebuilt on main with #1155, sweep above.
