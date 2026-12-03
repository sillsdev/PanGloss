# 137: Right to left, hc.dll hands a boundary between the switches to the first switch matched and moves it ahead of the swap; PanGloss keeps it between them

Kind: behavioural (C# defect, sillsdev/machine#649, confirmed reference defect).
Status: temporary: remove when machine#649 lands and the oracle pin moves. Then delete this entry, the staged fixture and its `oracle-conformance-known-divergences.json` row. Upstream: sillsdev/machine#649 (comment 7360584554) and the suite case `edge-cases/metathesis-deletion-restores-segment-between-switches-rtl` in sillsdev/fieldworks-parser-conformance#109, whose rows are hc.dll's; fieldworks-parser-conformance#113 takes that case and adds `reference-defect` rows for it and for `metathesis-boundary-right-to-left-prefix` (intended answers from the reference's leftToRightIterative control). Owner decision 2026-12-02 (#725): PanGloss gives the answer a fixed Machine will give.

## Decision

Grammar q3f with `pr1` (`s t -> t s`) `rightToLeftIterative`, prefix `aps+`, and `pd` (`p -> 0`) applied after `pr1`. Synthesis of `PRE+R0` (root `t`) is `aps+t`, then the swap, then `pd`. A right-to-left matcher meets `t` first and then steps over the optional boundary; `TraversalMethodBase.Advance` (282-291) adds the skipped node to the capture of the node matched just before it, which here is `t`. `SynthesisMetathesisRuleSpec` then runs `MoveNodesAfter` (112-113) over `t`'s group (`t`, `+`) and `s`, and only segments move, so `aps+t` becomes `ap+ts` and `pd` gives `a+ts`. The swap carries the boundary ahead of the moved segment. A fixed Machine keeps the boundary between the switches (`apt+s`, then `at+s`), as the left-to-right rule does, where the first switch matched is the physically earlier one.

| word | hc.dll today | PanGloss (intended) |
|---|---|---|
| `ats`, `at+s` | `a+?ts` / no parse | `PRE+R0\|at+?s` |
| `atsa`, `at+sa` | `a+?tsa` / no parse | `PRE+R2\|at+?sa` |
| `a+ts`, `a+tsa` | `PRE+R0\|a+?ts`, `PRE+R2\|a+?tsa` | no parse |

PanGloss gives a skipped boundary that lies between the two switch nodes (right to left only) to the switch matched after it, the physically earlier one. The same swap in the suite's `edge-cases/metathesis-boundary-right-to-left-prefix` (prefix or suffix `s`, boundary, root `t`) changes too: PanGloss gives `t+?s` and `g+?f` where the suite records hc.dll's `+?ts` and `+?gf` (words `ts`, `+ts`, `t+s`, `gf`, `+gf`; `pangloss_expectations` rows), and the morph order of review probe v12-312 (`ataa`: `R1+PR1+SU0` for `PR1+R1+SU0`; not in the suite, hand-derived, medium confidence on the morph order). Those suite words get `reference-defect` rows in fpc#113; until the pin moves the gate excuses them through `pangloss_expectations`. A boundary beside a switch and a context node keeps hc.dll's grouping, which the suite pins (`metathesis-boundary-context-left-right-to-left`: `ats` is `at+?s`). A rule with a middle context node between the switches is unchanged.

## C# site

`TraversalMethodBase.Advance` (282-291); `SynthesisMetathesisRuleSpec.ApplyRhs` (112-113, `MoveNodesAfter`).

## Rust site

`pg-rules/src/metathesis.rs`, `switch_groups`.

## Verification

Staged `conformance-staging/edge-cases/metathesis-deletion-restores-segment-between-switches-rtl` (intended rows; hc.dll's mismatch in `rust/tools/oracle-conformance-known-divergences.json`); unit pins in `pg-rules/src/metathesis.rs`.
