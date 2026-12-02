# STAGING: metathesis-skipped-optional-left-to-right-iterative

Pins that the pairing-worlds fix of PanGloss #392 does not split a word when the analysis matcher runs left to right: hc.dll pairs the skipped optional p cleanly there, so `asa` gives `R0` and `R1` only, `astt` gives `R2` and `R3`, and `+asa` and `asps` give nothing. hc.dll at Machine d492d100 and PanGloss agree on every row. The default-direction grammar is `metathesis-skipped-optional-both-pairings`.

Oracle: hc.dll (sillsdev/machine d492d1005e18358f35d8b7b9527d01e1dac9e644, `hc-conformance --propose`).
