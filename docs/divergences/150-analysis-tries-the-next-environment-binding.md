# 150: Analysis tries the left environment's next alpha binding when the right environment rejects one; hc.dll keeps the first

Kind: behavioural (finds readings hc.dll misses).
Status: temporary: remove when the Machine change for sillsdev/machine#745 lands and the oracle pin moves past it. Upstream: sillsdev/machine#745; PanGloss #1873.
Reference-defect rows: `edge-cases/simultaneous-subrule-genuine-overlap` (sillsdev/machine#745; PanGloss#1873). Each row is a temporary divergence from hc.dll; delete a case from this line when its row closes.

## Decision

A rule's left environment can often be matched in more than one way, for instance when analysis has restored an optional segment beside a written one, and the ways can give an alpha variable different values. When the right environment rejects one value, unapplying the rule goes on to the next distinct one. The right environment is matched once per distinct binding. This also reads words that hc.dll parses: its first match is not always the one PanGloss tries first. The difference from hc.dll is only the words where its own first match is the rejected one.

Only analysis does this. Synthesis takes the first binding, as hc.dll does: every analysis candidate is still confirmed by synthesis, so no rule applies where hc.dll would not apply it. When a right environment accepts several bindings, the first is still the one whose values a restored segment takes.

## C# site

`RewriteRuleSpec.MatchSubrule`: calls `LeftEnvironmentMatcher.Match` once, keeps that match's variable bindings and tests the right environment with them.

## Rust site

- `pg-rules/src/rewrite/agreement.rs` (`left_then`, `walk_binding_environment`)
- Test: `pg-parse/tests/environment_rebinding.rs`
