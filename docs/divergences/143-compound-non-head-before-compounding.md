# 143: a compound rule can let its non-head carry affixes (FieldWorks LT-22721 options); hc.dll takes only a bare root

Kind: behavioural (opt-in extension; PanGloss finds readings hc.dll cannot, only where a rule asks for them).
Status: permanent unless Machine adds the option. Upstream: FieldWorks LT-22721 (open, "Allow inflection/derivation before compounding in Hermit Crab"), LT-22151 (open, interfix on a non-head) and sillsdev/machine#676 (the HC option proposal); PanGloss #905.

Landed in two PRs: the first read and carried the two options; the second (this state) adds the engine. With both options off (the default) nothing differs from before, and the off path never enters the new pass (pinned by a call counter and identical analyses, work steps and capped flag).

## Decision

A noun-noun compound in a noun-class language keeps a class prefix on each member, so the non-head is a stem plus an affix. XAmple parses it: its compound rule is `Stem_1 = Stem_2 Stem_3` and both members are `Stem`, so each can carry derivational affixes or a non-final (Final=false) inflectional template, always (`FxtM3ParserToToXAmpleGrammar.xsl`, "Stem via compound rule"). hc.dll keeps a split only if the non-head is a bare root (`AnalysisCompoundingRule.cs:61-66`, "for computational complexity reasons"), so it returns no reading.

FieldWorks proposes one option on the compound rule, off by default, because always-on is costly (LT-22721: "I propose two new options in the Compound Rule configuration (disabled by default). I've titled them provisionally 'Inflect before Compound' or 'Inflect before Compounding', but I suspect that some languages will need inflection AND derivation."). The ticket's mock-up has the inflection option and only suggests derivation. So `inflectBeforeCompounding` follows LT-22721, and `deriveBeforeCompounding` is PanGloss's own proposal, put to Machine as sillsdev/machine#676. PanGloss takes the wording as the names and renames only if FieldWorks or Machine ship different ones:

| option | HC XML attribute and snapshot field | source | the non-head may carry |
|---|---|---|---|
| Inflect before compounding | `inflectBeforeCompounding` | LT-22721 | a non-final inflectional template |
| Derive before compounding | `deriveBeforeCompounding` | our proposal, machine#676 | derivational affixes |

Both default to false. Neither allows a final template or a nested compound, and the affixed non-head is bounded to two affix applications (hitting the bound gives the usual "search capped" signal). Snapshot: `parserParameters.compoundRuleBeforeCompounding`, `{compoundRule: guid, inflectBeforeCompounding, deriveBeforeCompounding}[]`, omitted when empty; FieldWorks stores neither option yet; an import reads them from the `<CompoundRule>` attributes of the same names (absent means false) when a tool such as Motif writes them. `export-hc-xml` leaves the options out (the C# loader does not read them, so an exported grammar runs with both off); it does not refuse for them.

## C# site

`AnalysisCompoundingRule.Apply` (`AnalysisCompoundingRule.cs:61-66`), which searches `SearchRootAllomorphs` on `CurrentNonHead.Shape` and discards the split otherwise; `SynthesisCompoundingRule.Apply`, which takes `CurrentNonHead` as a bare root.

## Rust site

`pg-grammar-model/src/model/morph_rules.rs` (`CompoundingRuleDef::inflect_before_compounding`, `derive_before_compounding`), `pg-grammar/src/load.rs` (`try_load_compounding_rule`), `pg-grammar/src/compile/compounding.rs` (`apply_before_compounding`), `pg-snapshot/src/morphology.rs`. Engine: `pg-rules/src/morph/affixed_non_head.rs` (the bounded non-head pass: `resolve_affixed_non_head`), its call at the found step of `ana_compound_subrule_pass` in `pg-rules/src/morph/analysis_compound.rs`, and `guided_synth` / `affixed_non_head_variants` in `pg-rules/src/stratum/synthesis_slots.rs`; the soft depth signal is `pg-fst/src/work.rs` (`note_depth_capped`), reported as `ParseOutcome.capped`. Backends: `pg-foma/src/cascade_intersect/refusal.rs` (`check_all`) refuses the grammar by rule and option name. Every cascade entry point goes through `check_all`, so `pangloss screen` and the admission build refuse too: screen answers `undecided` with reason code `construct.before-compounding-compound-rule-option`, never `no`. The FST is not extended.

## Engine behaviour

At the found step, when the rule sets an option and the split's non-head is not a bare root, one bounded pass runs on the non-head: at most two affix applications, one level at a time, each unapplied by the ordinary analysis of that rule. The allowed rules are the slot rules of the non-final templates (`inflectBeforeCompounding`) and the stratum's derivational affix-process rules (`deriveBeforeCompounding`); never a final template, never a nested compound. The inflectional rules of one reading must sit in one non-final template, slots in synthesis order, required slots covered. Each candidate is confirmed by forward synthesis: `guided_synth` replays the non-head's trail (template-slot or ordinary role) and the compound is synthesised per finished non-head, so only a candidate that regenerates the surface survives. The word keeps the non-head's unapplications in its trail, so a trace names them. A third application is not tried; if a root would still be found there the pass reports the soft "search capped" flag (it stops nothing), except that the flag is not set when the third level only reaches a root the shallower levels already found (so a null affix, which uses one of the two applications, does not make a fully parsed word report capped). The non-head must also pass the rule's own non-head productivity restriction, and a reading's slot check and part-of-speech/required-feature check are tied to one template. Matchers are compiled once at grammar compile time (`CompoundCache.affixed`) and each unapplication counts against the work cap. Limits: realizational rules in non-final slots are left out; a bare root of the same shape does not hide the affixed reading. The non-head prefix walk is switched off for a flagged rule, since it only knows bare roots.

The template's own required syntactic features (its part of speech) are checked as on a whole word: when synthesis enters a non-final template, the non-head as it stands must unify with that template's `required_syn_fs`, or the candidate is dropped (control: `a_template_whose_required_part_of_speech_the_non_head_lacks_does_not_apply`).

Known limit, accepted: the generation API still takes only bare non-head roots (`GenMorpheme::NonHead`), so round trips are the parse's own forward-synthesis confirmation; the flag-on rows of the conformance fixture are PanGloss's own (hc.dll cannot produce them), the flag-off rows match hc.dll.

Pinning tests: `pg-grammar` `load::tests::a_rule_that_sets_an_option_loads_with_it_set`, `before_compounding_options_default_to_off`; `pg-grammar` `compile::tests::a_snapshot_option_is_carried_onto_every_compiled_rule_of_either_rule_shape`; `pg-snapshot` `compound_rule_before_compounding_is_omitted_when_empty_and_round_trips`; `pg-parse` `tests/compound_affixed_nonhead_gate.rs` (six of six on, none off, controls, cap, off-path inertness, trace, the productivity restriction, the one-template tie, null affix, homophone); `pg-cascade-gates` `before_compounding_refusal`; `pg-cli` `screen_cli` refusal.

## Cost

The options are opt-in per rule, and a grammar that sets neither pays nothing (flag-off sweeps are identical). Turning one on for a rule makes every word of that grammar dearer, not only compounds. On a 500-word sme list with one rule flagged, work steps rose from 101.6M to 185.9M for `inflectBeforeCompounding` (about 1.8x) and to 501.9M for `deriveBeforeCompounding` (about 4.9x); no word changed status. The dominant term is the first unapplication of every allowed rule on every compound split: a 100-word run with one level only measured 1.67x and 4.05x against 1.70x and 4.57x for both levels with the cap probe, and skipping rules the edge index already rejects gained about 3%, since most allowed rules are open-edged suffix rules. The ratio grows with how many compound splits a word list has: a 20-word sme sample measured about 2.9x and 9.7x. A sound pre-filter, one that decides before unapplying whether any root can sit under the non-head, is future work (#934); a lexicon prefix test is unsound for infixing, reduplicating and phonology-changing rules.

## Derived non-heads

The rule's required non-head part of speech and productivity restriction are tested on the finished member after its derivation, as the compound rule sees it (synthesis checks the part of speech on the finished non-head and `affixed_non_head_variants` the restriction), so a verb nominalised for a noun-noun compound is accepted, and a noun derived into a verb is refused. For a trail of inflection only the root's own values are a sound filter and are used; a bare-root non-head is unchanged.
