---
breaking: false
semantics: false
---
- `pg-service` (and therefore `pg-wasm`) now caches `templates` replies (bounded to 32 entries / 16 MiB) and finished `parse { traceDetails: true }` replies (bounded to 256 entries / 8 MiB) on `WorkspaceOverlay` using second-chance eviction, keyed strictly on grammar slot, lexicon overlay revision, and all output-affecting request fields, while bypassing explicit bounds and never caching stopped/cancelled parses (#1697)
