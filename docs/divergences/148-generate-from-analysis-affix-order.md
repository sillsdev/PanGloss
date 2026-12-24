# 148: generate from an analysis also puts affixes on outermost first and keeps the words that parse back

Kind: behavioural (generate only; parse matches hc.dll).
Status: temporary: compare again when sillsdev/machine#736 lands (issue sillsdev/machine#735), and delete this entry if C# then gives the same words. Upstream: PanGloss #1692, PR #1710.

No `Reference-defect rows:` line: `fieldworks-parser-conformance` checks `ParseWord` only and does not run `GenerateWords`.

## Decision

`GenerateWords(WordAnalysis)` puts two suffixes on in the reverse of the order the analysis lists them, never applies a listed realizational rule, and so often does not give the word back. PanGloss first takes the C# order, then puts the affixes on outermost first with realizational rules applied. If the second order adds a word, each word of both orders is parsed, and those that give the analysis are kept. If none does, or the second order adds nothing, the answer is the C# order's. A truncating affix lets one analysis fit two words, so no comparison of morpheme orders alone can reject a word.

## C# site

`Morpher.GenerateWords(WordAnalysis)` and `Morpher.PermuteRules`.

## Rust site

`rust/crates/pg-parse/src/morpher/generate.rs` (`walk_analysis`, `settle_orders`, `may_parse_back`, `sides`, `queue_rule`).

## Verification

- `rust/crates/pg-parse/tests/csharp_port_generation.rs`: the `generate_words_from_analysis_*` tests.
- `rust/crates/pg-service/tests/analysis_round_trip.rs`, over the conformance parse rows.
