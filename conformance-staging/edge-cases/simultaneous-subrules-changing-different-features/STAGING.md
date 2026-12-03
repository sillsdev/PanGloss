# simultaneous-subrules-changing-different-features

One simultaneous rule with two subrules at one site, `p -> b` (voicing) and `p -> m` (nasalisation), both before `e`. C# applies only the first eligible subrule: it accepts `be` and rejects `me`, `ne` and `pe`. PanGloss #735 builds this as one parallel replace; the cascade offers a superset of HC, never fewer analyses.

Classification: green on both engines. The review of PR #761 found the shape uncovered.

Oracle: signatures come from C# HermitCrab at Machine `d492d1005e18358f35d8b7b9527d01e1dac9e644` (self-check driver, `--propose`). All lexemes are synthetic.

FieldWorks-producible: read from HCLoader (a phonological rule with two subrules); no FieldWorks witness.

upstream: https://github.com/sillsdev/fieldworks-parser-conformance/pull/111
