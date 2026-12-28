---
breaking: false
semantics: false
---
- Add the `queryWords` serve op on all targets (including `pg-wasm`) for caller-chunked `motif.query.v2` morph queries over up to 10,000 wordforms, backed by `MorphemeIndex` + `VerdictCache`, native `screen` (skipped on `wasm32` or when screen is disabled), and untraced `parse` confirmation (#1747)
  - Supports `entry:`, `entry:ID:MSA` (single-morph precision), `msa:`, `form:`, bare GUID, transitive `root.class:`, bare class/gloss union (gloss, morph kind, inflection class/type), and `or`, returning `queryStatus.members` counts and `absent` status for zero-match class/gloss queries (`unsupported_query` for deferred operators, `query_refused` / `mark.unknown-id` for unknown explicit IDs).
  - Supports `casePolicy`, `scriptFilter` (`ignored` with `reason: "script.outside"` while keeping mixed-script/look-alike words), `[non_word_rules]`, optional `includeAnalyses`, `inputsStamp` echo, and prefix `stopReason` without reporting stopped parses as `not-used`.
  - Adds reusable `MorphemeKeySet` and the `verdict.invalid_shape` symmetry guard in `morpheme_index.rs` / `verdict_cache.rs` (review follow-ups from #1814).
