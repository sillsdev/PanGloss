# 147: PanGloss undoes the subrules of a rewrite rule in rounds; hc.dll undoes each once

Kind: behavioural (finds readings hc.dll misses).
Status: temporary: remove when the Machine change for sillsdev/machine#701 lands and the oracle pin moves past it. Upstream: sillsdev/machine#701; PanGloss #1700.

No `Reference-defect rows:` line yet: the pinned conformance suite has no row for this shape. The suite's `edge-cases/simultaneous-subrule-genuine-overlap` cell `order` gains one upstream, and this entry names it when the pin moves.

## Decision

When analysis undoes a rewrite rule with two or more subrules, a subrule's target or environment can need what a later subrule puts back. PanGloss runs the subrules again while a round adds something, up to one further round per subrule. In those further rounds a deletion, narrowing or insertion subrule that has already changed the shape does not run again: each run would add another copy, which costs much work on real grammars. Every candidate is still confirmed by synthesis, so no reading is added that the grammar does not generate.

## C# site

`AnalysisRewriteRule.Apply` (`AnalysisRewriteRule.cs:146`): one pass over the subrules.

## Rust site

`unapply_subrules` in `rust/crates/pg-rules/src/rewrite/analysis.rs`; `pg-parse/tests/subrule_rounds.rs`.
