# 143: a compound rule can let its non-head carry affixes (FieldWorks LT-22721 options); hc.dll takes only a bare root

Kind: behavioural (opt-in extension; PanGloss finds readings hc.dll cannot, only where a rule asks for them).
Status: permanent unless Machine adds the option. Upstream: FieldWorks LT-22721 (open, "Allow inflection/derivation before compounding in Hermit Crab"), LT-22151 (open, interfix on a non-head) and sillsdev/machine#676 (the HC option proposal); PanGloss #905.

Plumbing landed first (this entry's first PR): the two options are read and carried, and a grammar that sets either still loads, and the compile warns once per rule (`grammar.compound-rule.before-compounding-not-honoured`, naming the rule and the option, citing #905 and this divergence) and compiles the rule with both options off, as hc.dll would. The engine change follows; until it lands the warning is the whole behaviour, and with both options off (the default) nothing differs from today.

## Decision

A noun-noun compound in a noun-class language keeps a class prefix on each member, so the non-head is a stem plus an affix. XAmple parses it: its compound rule is `Stem_1 = Stem_2 Stem_3` and both members are `Stem`, so each can carry derivational affixes or a non-final (Final=false) inflectional template, always (`FxtM3ParserToToXAmpleGrammar.xsl`, "Stem via compound rule"). hc.dll keeps a split only if the non-head is a bare root (`AnalysisCompoundingRule.cs:61-66`, "for computational complexity reasons"), so it returns no reading.

FieldWorks proposes one option on the compound rule, off by default, because always-on is costly (LT-22721: "I propose two new options in the Compound Rule configuration (disabled by default). I've titled them provisionally 'Inflect before Compound' or 'Inflect before Compounding', but I suspect that some languages will need inflection AND derivation."). The ticket's mock-up has the inflection option and only suggests derivation. So `inflectBeforeCompounding` follows LT-22721, and `deriveBeforeCompounding` is PanGloss's own proposal, put to Machine as sillsdev/machine#676. PanGloss takes the wording as the names and renames only if FieldWorks or Machine ship different ones:

| option | HC XML attribute and snapshot field | source | the non-head may carry |
|---|---|---|---|
| Inflect before compounding | `inflectBeforeCompounding` | LT-22721 | a non-final inflectional template |
| Derive before compounding | `deriveBeforeCompounding` | our proposal, machine#676 | derivational affixes |

Both default to false. Neither allows a final template or a nested compound, and the affixed non-head is bounded to two affix applications (hitting the bound gives the usual "search capped" signal). Snapshot: `parserParameters.compoundRuleBeforeCompounding`, `{compoundRule: guid, inflectBeforeCompounding, deriveBeforeCompounding}[]`, omitted when empty; FieldWorks stores neither option yet; an import reads them from the `<CompoundRule>` attributes of the same names (absent means false) when a tool such as Motif writes them. `export-hc-xml` leaves the options out (the C# loader does not read them, so the export runs as both off, which is what PanGloss compiles today); it does not refuse for them.

## C# site

`AnalysisCompoundingRule.Apply` (`AnalysisCompoundingRule.cs:61-66`), which searches `SearchRootAllomorphs` on `CurrentNonHead.Shape` and discards the split otherwise; `SynthesisCompoundingRule.Apply`, which takes `CurrentNonHead` as a bare root.

## Rust site

`pg-grammar-model/src/model.rs` (`CompoundingRuleDef::inflect_before_compounding`, `derive_before_compounding`), `pg-grammar/src/load.rs` (`try_load_compounding_rule`), `pg-grammar/src/compile/compounding.rs` (`apply_before_compounding`, `before_compounding_names`), `pg-snapshot/src/morphology.rs`. The engine site (`pg-rules/src/morph.rs`, `stratum.rs`) follows in the next PR.

Pinning tests: `pg-grammar` `load::tests::an_option_the_engine_does_not_honour_loads_off_with_a_warning` (HC XML), `compile::tests::before_compounding_warning_tests::a_set_before_compounding_option_loads_with_a_warning_for_either_shape`, `before_compounding_options_default_to_off`; `pg-snapshot` `compound_rule_before_compounding_is_omitted_when_empty_and_round_trips`.
