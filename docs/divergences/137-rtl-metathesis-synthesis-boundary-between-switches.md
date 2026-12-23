# 137: Right to left, hc.dll hands a skipped boundary to the wrong switch group (between the switches, after the context before them, or after the middle context node) and moves it across the swap; PanGloss keeps it in place

Kind: behavioural (C# defect, sillsdev/machine#649, confirmed reference defect).
Status: temporary: remove when machine#649 lands and the oracle pin moves. Then delete this entry. Upstream: sillsdev/machine#649 (comment 7360584554) and the suite case `edge-cases/metathesis-deletion-restores-segment-between-switches` in sillsdev/fieldworks-parser-conformance#109, whose rows are hc.dll's; fieldworks-parser-conformance#113 takes that case and adds `reference-defect` rows for it and for `metathesis-boundary-null-prefix` (intended answers from the reference's leftToRightIterative control). Owner decision 2026-12-02 (#725): PanGloss gives the answer a fixed Machine will give.

Reference-defect rows: `edge-cases/metathesis-deletion-restores-segment-between-switches`, `edge-cases/metathesis-boundary-null-prefix` (sillsdev/machine#649). Each row is a temporary divergence from hc.dll; delete a case from this line when its row closes.

## Decision

Grammar q3f with `pr1` (`s t -> t s`) `rightToLeftIterative`, prefix `aps+`, and `pd` (`p -> 0`) applied after `pr1`. Synthesis of `PRE+R0` (root `t`) is `aps+t`, then the swap, then `pd`. A right-to-left matcher meets `t` first and then steps over the optional boundary; `TraversalMethodBase.Advance` (282-291) adds the skipped node to the capture of the node matched just before it, which here is `t`. `SynthesisMetathesisRuleSpec` then runs `MoveNodesAfter` (112-113) over `t`'s group (`t`, `+`) and `s`, and only segments move, so `aps+t` becomes `ap+ts` and `pd` gives `a+ts`. The swap carries the boundary ahead of the moved segment. A fixed Machine keeps the boundary between the switches (`apt+s`, then `at+s`), as the left-to-right rule does, where the first switch matched is the physically earlier one.

| word | hc.dll today | PanGloss (intended) |
|---|---|---|
| `ats`, `at+s` | `a+?ts` / no parse | `PRE+R0\|at+?s` |
| `atsa`, `at+sa` | `a+?tsa` / no parse | `PRE+R2\|at+?sa` |
| `a+ts`, `a+tsa` | `PRE+R0\|a+?ts`, `PRE+R2\|a+?tsa` | no parse |

PanGloss gives a skipped boundary that lies between the two switch nodes (right to left only) to the switch matched after it, the physically earlier one. The same swap in the suite's `edge-cases/metathesis-boundary-null-prefix` (prefix or suffix `s`, boundary, root `t`) changes too: PanGloss gives `t+?s` and `g+?f` where the suite records hc.dll's `+?ts` and `+?gf` (words `ts`, `+ts`, `t+s`, `gf`, `+gf`; `pangloss_expectations` rows), and the morph order of review probe v12-312 (`ataa`: `R1+PR1+SU0` for `PR1+R1+SU0`; not in the suite, hand-derived, medium confidence on the morph order). Those suite words have `reference-defect` rows (fpc#113, graded on `intended` since ADR 0011); the gate requires PanGloss to give each row's intended answer, including `no parse` for `+ts`, `+gf`, `a+ts`, `a+tsa`, and fails on a row it does not grade. A boundary between a leading context node and the earlier switch (`a _ [s t]` over `a+st`) joins no group either: hc.dll gives it to `s`'s group and the swap carries it behind (`at+?s`, `at+s` parses, `a+ts` does not); PanGloss gives `a+?ts` and rejects `at+s`, as hc.dll's left-to-right control does. The conformance lead confirmed this as the same machine#649 defect (`metathesis-boundary-null-prefix`: `ats`, `at+s`, `a+ts`; rows in fpc#113).

A boundary between the middle context node and the later switch (`s p + t`, the suite case `edge-cases/metathesis-boundary-null-prefix`, cell `rtlmiddle`, spelled with h, j, k, l for a, p, s, t; formerly `metathesis-middle-context-boundary-right-to-left`, fieldworks-parser-conformance#114) is the same defect at one more position: hc.dll hands it to the later switch's group, so only `s` moves (`p+ts`), and the left-to-right control and both candidate Machine fixes keep it in place (`tp+s`). PanGloss leaves a skipped boundary that follows the later switch and precedes the middle node out of every switch group, so `tps` and `tp+s` (`ljk` and `lj+k` in the cell) give `R0+PRE|tp+?s` (`R0_rtlmiddle+PRE_rtlmiddle|lj+?k` in the cell; derived, not observed) and `pts` and `p+ts` give no parse. hc.dll gives no parse to any swapped word of that grammar, because its analysis drops the middle context (sillsdev/machine#619), so the suite rows say nothing about its synthesis; the evidence is `Morpher.GenerateWords` (`pts` right to left, `tps` for the control). The suite's `status.yaml` has `reference-defect` rows for `tps` and `tp+s`, which the gate grades. The left-to-right trailing-context position (`s t + a`, review P3-6) is not changed: PanGloss keeps hc.dll's answer there until Machine decides.

## C# site

`TraversalMethodBase.Advance` (282-291); `SynthesisMetathesisRuleSpec.ApplyRhs` (112-113, `MoveNodesAfter`).

## Rust site

`pg-rules/src/metathesis.rs`, `switch_groups`.

## Verification

The suite case `conformance/edge-cases/metathesis-deletion-restores-segment-between-switches` (hc.dll's rows, graded on the intended answers in its `status.yaml`, `no parse` included); pins in `rust/crates/pg-parse/tests/metathesis_match_order.rs` (`a_right_to_left_swap_keeps_a_boundary_between_the_switches`, the `ataa` and `+ataa` rows) the `status.yaml` rows of `metathesis-boundary-null-prefix` (the suffix swap `g+f` and the context case, in the cells `rtlprefix` and `rtlcontext`), and `rust/crates/pg-conformance-fixtures/tests/conformance_fixtures_gate.rs` (`a_right_to_left_boundary_after_the_middle_node_stays_out_of_the_later_switch_group` for the middle-context case). No manifest grammar has a right-to-left metathesis rule (aweti's right-to-left rule is a rewrite), so the sweep against main changed 0 words by construction, not by measurement.
