---
semantics: false
breaking: true
---
- `why-not` now classifies `stem_name` (`BoundRoot`, `RequiredStemName`, `ExcludedStemName`) and `feature_clash` (`RequiredSyntacticFeatureStruct`, `RequiredMprFeatures`, `ExcludedMprFeatures`, `ObligatorySyntacticFeatures`), including synthesis-time rule gates; renames `feature_clash.hc_reason` from `LexicalLookupFeatures` to `RequiredSyntacticFeatureStruct`; formats nested `features[].path` with `/` and `head`/`foot` segment names plus `actual: "(unspecified)"` when absent; accepts the `PROTOCOL.md §11` optional 3rd positional `<output.jsonl>` in suite mode (updating `pangloss --describe`); and grades conformance `whynot.yaml` sidecars in `rust/tools/run-conformance.sh` (#1283).
