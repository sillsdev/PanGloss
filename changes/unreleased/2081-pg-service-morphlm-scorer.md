---
breaking: false
---
- Wire optional `.pgpack` v2 `MLM1` Enhancer Morph-LM loading (verified against `grammar_hash` and `vocab_hash`, degrading cleanly to `WeightedLinearScorer` on absence, mismatch, oversized workspace, or corrupt bytes) and `MorphLmScorer` behind `CandidateScorer` under the opt-in `pg-service/morphlm` feature (off by default in `pg-cli`/`pg-wasm`/`pg-ffi`), add `interfaces.serveOps.{suggest,stems}.morphlm`, and add optional `StemChoice.suggestedGlosses` and `StemChoice.likelyProperNoun` fields (omitted when absent) (ADR 0038, #2081).
