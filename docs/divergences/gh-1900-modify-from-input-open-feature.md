# gh-1900: undoing a `ModifyFromInput` keeps an open feature open; hc.dll narrows it

Kind: behavioural (C# defect, sillsdev/machine#747, confirmed reference defect).
Status: temporary: remove when the Machine change for sillsdev/machine#747 lands and the oracle pin moves past it. Upstream: sillsdev/machine#747; PanGloss #1900.

No `Reference-defect rows:` line yet: the suite's row for `dpo` (`edge-cases/process-morphology-in-place-mutation` cell `voicing`, sillsdev/machine#747, landed in sillsdev/fieldworks-parser-conformance#328 `a4bc19c`) is newer than the pinned suite commit (`10e47009b1ee`). Name it here when the pin moves.

## Decision

When analysis undoes a phonological rule and the changed feature can have any value, it then undoes a `ModifyFromInput` on the same segment without restricting that feature. hc.dll adds the values the modification excludes to the now missing feature, so only those remain. With `b > p` and a prefix that devoices the first consonant, hc.dll generates `dpo` from root `po` and cannot parse it; PanGloss parses it.

## C# site

`AnalysisMorphologicalTransform.cs` (`AddCapturedPartNodes`) calls `FeatureStruct.Add` with the context's `AntiFeatureStruct()`; `FeatureStruct.AddImpl` starts a missing feature from the empty value.

## Rust site

`pg-rules/src/morph/transfer.rs`: undoing a `ModifyFromInput` widens the changed lanes to `full_mask`; `pg-parse/tests/modify_open_feature.rs`.
