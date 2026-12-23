# compound-affixed-nonhead-inflect-before

Synthetic, invented forms. The grammar of `edge-cases/compound-affixed-nonhead` (fieldworks-parser-conformance, local commit) with `inflectBeforeCompounding="true"` on the compound rule (PanGloss #905, divergence 143; FieldWorks LT-22721). With the option on, a compound whose non-head carries a class prefix from a non-final template parses; the option off, hc.dll and PanGloss give no parse for those six words.

Oracle: PanGloss (`pg_parse::Morpher`) for the six detecting words; hc.dll reads no such option, so it cannot grade them. The four control words match hc.dll, which gives the same signatures on the option-off grammar (`hc-conformance --propose`). Rows are PanGloss's own until a reference engine implements the option (machine#676); this fixture proves nothing about correctness against the founding oracle. The `rules:` lists are not compared.

upstream: not-producible: row 32 the before-compounding compound-rule options are written by no FieldWorks loader today (fpc row 32 is in the local fieldworks-parser-conformance commit)
