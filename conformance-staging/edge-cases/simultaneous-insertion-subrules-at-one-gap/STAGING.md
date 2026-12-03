# simultaneous-insertion-subrules-at-one-gap

One simultaneous insertion rule (empty focus) with two subrules, `0 -> a / p _` and `0 -> i / _ p`, over roots `p` and `pp`. At the gap between the two `p` both environments hold and the first subrule wins: C# accepts `ipa` and `ipapa`, and rejects `ipipa`, `ipaipa`, `ipiapa`, `pp` and `p`.

Classification: green on both engines. The review of PR #761 found the shape uncovered.

Oracle: signatures come from C# HermitCrab at Machine `d492d1005e18358f35d8b7b9527d01e1dac9e644` (self-check driver, `--propose`). All lexemes are synthetic.

FieldWorks-producible: read from HCLoader (a phonological rule with two subrules); no FieldWorks witness.

upstream: https://github.com/sillsdev/fieldworks-parser-conformance/pull/111
