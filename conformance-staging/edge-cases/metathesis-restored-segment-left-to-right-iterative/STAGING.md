# STAGING: metathesis-restored-segment-left-to-right-iterative

Pins that a metathesis analysis matching left to right (`multipleApplicationOrder="rightToLeftIterative"`) still pairs a skipped optional node the way hc.dll does (PanGloss #392, divergence 132). hc.dll at Machine d492d100: `ats` gives `PRE+R0|a+?ts`, `atsa` gives `PRE+R2|a+?tsa`, and `at+s` and `at+sa` give no parse. PanGloss agrees on all four, so this fixture is green on both engines and no divergence entry or known-divergence row exists for it. It is the left-to-right counterpart of `metathesis-deletion-restores-segment-between-switches` (the conformance lead may derive the same variant for the suite).

Oracle: hc.dll (sillsdev/machine d492d1005e18358f35d8b7b9527d01e1dac9e644, `hc-conformance --propose`).
