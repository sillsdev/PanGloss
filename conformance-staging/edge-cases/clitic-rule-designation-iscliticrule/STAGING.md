# clitic-rule-designation-iscliticrule

The oracle pin's `edge-cases/clitic-rule-designation` (`aab4c598`), under a distinct name. The suite
keeps a fixture called `clitic-rule-designation` but reshaped it: FieldWorks never sets
`isCliticRule`, so the suite's version dropped it, and with it the words `sagdt` and `sagds` that
`clitic_template_state_gate` and `final_template_pruning_gate` pin. See
`conformance/docs/engine-only-fixture-retirement.md`.

This copy keeps the `isCliticRule` grammar and its words. It is a `local_regression`: PanGloss still
implements `isCliticRule`, it is not proposed upstream and must not graduate. The graduation guard
forbids one name in both roots, which is why this copy has its own name.

## Why FieldWorks cannot produce this

MorphologicalRule@isCliticRule: since FieldWorks 9.3.14 (LT-22872) HCLoader sets `isCliticRule=true`
on the rule built from the stem MSA of an entry whose form is affix-typed, in any stratum. That is the
only shape FieldWorks produces. It still designates every other clitic by a stratum named "Clitics",
which this fixture's default-path rule (mrDefaultClitic) also covers, and it never writes
`isCliticRule="false"` (mrNotClitic) or `isCliticRule="true"` on an arbitrary rule such as mrEnc. So the
fixture stays staged: its grammar is not producible as written. The suite's `clitic-rule-designation`
carries `isCliticRule="true"` on one rule only (`mrCl`, cell `isclitic`), the shape FieldWorks writes
(see `conformance/docs/engine-only-fixture-retirement.md`).

Oracle: founding-oracle machine-commit=a2f80e28debaffda8a65b3b11875c80479768bc7 verified-date=2026-10-15
