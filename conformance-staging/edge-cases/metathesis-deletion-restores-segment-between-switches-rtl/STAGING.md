# STAGING: metathesis-deletion-restores-segment-between-switches-rtl

The right-to-left sibling of `metathesis-deletion-restores-segment-between-switches` (divergence 137,
sillsdev/machine#649, PanGloss #725). With `pr1` `rightToLeftIterative`, hc.dll's traversal meets `t`, steps over the
boundary and adds it to `t`'s capture, so `MoveNodesAfter` turns `aps+t` into `ap+ts` and hc.dll parses `ats` and `atsa`
as `a+?ts` and `a+?tsa` and gives `at+s` and `at+sa` no parse. The rows are the intended answers a fixed Machine gives
(owner decision 2026-12-02): `ats` and `at+s` give `PRE+R0|at+?s`, `atsa` and `at+sa` give `PRE+R2|at+?sa`, and `a+ts`
and `a+tsa` give no parse. They equal the forward synthesis of the grammar, which hc.dll's own `GenerateWords` shows for
the left-to-right case.

- Red on origin/main: PanGloss reproduced hc.dll's `a+?ts` / `a+?tsa` and gave `at+s`, `at+sa` no parse.
- Graduation: `conformance/edge-cases/metathesis-deletion-restores-segment-between-switches-rtl/` (fieldworks-parser-conformance#109, whose rows are hc.dll's; the intended rows belong in `status.yaml` as `reference-defect` rows).

upstream: https://github.com/sillsdev/fieldworks-parser-conformance/pull/109

Oracle: forward-synthesis; hc.dll (sillsdev/machine d492d100) gives `a+?ts`, `a+?tsa`.
