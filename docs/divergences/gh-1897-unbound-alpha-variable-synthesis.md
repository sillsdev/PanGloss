# gh-1897: an alpha variable fills a segment that has no value for the feature; hc.dll leaves it open

Kind: behavioural (C# defect, sillsdev/machine#746, confirmed reference defect).
Status: temporary: remove when the Machine change for sillsdev/machine#746 lands and the oracle pin moves past it. Upstream: sillsdev/machine#746; PanGloss #1897.

No `Reference-defect rows:` line yet: the suite's six rows for `edge-cases/archiphoneme-environment-surface-input` cell `unfilled-variable` (`BCADFA`, `BCADFE`, `BCEDFE`, `BCEDFA`, `CBADFA`, `CBADFE`, sillsdev/machine#746, landed in sillsdev/fieldworks-parser-conformance#327 `cd035d8`) are newer than the pinned suite commit (`10e47009b1ee`). Name them here when the pin moves.

## Decision

A rewrite rule with an alpha variable writes the bound value onto its target in synthesis, also when the target has no value for that feature. hc.dll writes the bound value only over an existing one; onto an absent feature it copies the variable itself, so the segment stays open and the surface match accepts either value. With a suffix vowel that has no backness, hc.dll parses the word with vowel harmony and the word against it; PanGloss parses only the harmonic one.

## C# site

`FeatureStruct.PriorityUnion` (`src/SIL.Machine/FeatureModel/FeatureStruct.cs`): a bound variable is substituted where the target has the feature; where it is absent the value is cloned as it is.

## Rust site

`apply_variable_bindings` in `rust/crates/pg-rules/src/rewrite/agreement.rs`, called from the synthesis side in `rewrite/synthesis.rs`; `pg-parse/tests/unbound_alpha_synthesis.rs`.
