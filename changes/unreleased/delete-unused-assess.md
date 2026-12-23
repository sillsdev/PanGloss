---
breaking: true
---
- The `pg-assess` library no longer reads or writes assessment reports, suites, comparisons, golden-set diffs, investigation handoffs or certification ledgers, and their JSON Schemas are removed, as are its analysis-identity and projection digests and its re-exports of `pg_parse::identity`; a caller that uses any of these must stay on an earlier version. Its source hashes and model fingerprints are unchanged.
