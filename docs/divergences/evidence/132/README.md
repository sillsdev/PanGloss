# hc.dll's own `GenerateWords` on the grammars divergence 132 grades PanGloss against

`observer.cs` (a console project, `observer.csproj`, with `HintPath`s from `$(HcConformanceDir)` (default `~/.cache/pangloss/hc-conformance/d492d100...`) at the pinned `hc-conformance` driver at
machine `d492d100`) loads a grammar with `XmlLanguageLoader`, and for every lexical entry runs `Morpher.GenerateWords` with no
affix, with each affix rule, and with each ordered pair of affix rules. A `generate-<grammar>.tsv` row is `root`, `rules`
(`(root)` for none) and the sorted surfaces joined by `;`; a combination that generates nothing is not printed. This is C#'s
forward synthesis, independent of `pangloss generate`, so it is the evidence that an analysis PanGloss adds is a derivation
hc.dll itself performs, whatever its parser finds.

| file | grammar | what it shows |
| --- | --- | --- |
| `generate-probe.tsv` | `conformance/edge-cases/metathesis-skipped-optional-both-pairings` (the pinned suite) | `asa` from `R0`, `R0+PRE` and `R1`; `astt` from `R2`, `R2+PRE` and `R3`. hc.dll's parser finds `R0` and `PRE+R0`, not `R1` |
| `generate-probe-rtl.tsv` | the same with `pr1` `rightToLeftIterative` (`metathesis-match-order/skipped-optional-both-pairings-rtl.xml`) | the same six derivations; hc.dll's parser then finds `R0` and `R1` and not `PRE+R0`, the reverse gap |
| `generate-a51-155.tsv` | `metathesis-match-order/reach-a51-155.xml` | `R1` and `R1+NU0` both generate `asps`, the two analyses PanGloss gives it and hc.dll's parser does not |
| `generate-two-skipped.tsv`, `generate-two-skipped-featureless.tsv` | `metathesis-match-order/skipped-two-optional*.xml` (k = 2) | every analysis PanGloss gives `aas` and `asa` is generated |
| `generate-middle-context.tsv` | `metathesis-match-order/skipped-middle-context.xml` | a three-node rule, where PanGloss keeps the clean pairing only; `R0` and `R0+PRE` give `asa`, which hc.dll's parser misses by default direction and finds right to left (#763) |

Regenerate with `dotnet build observer.csproj -c Release -o out && dotnet out/observer.dll <grammar.xml>`.
