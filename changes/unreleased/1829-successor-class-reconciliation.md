---
breaking: false
---
- Supplied-lexicon reconciliation now resolves missing class signatures by matching part of speech and inflection class, automatically rebinding unique successors (keeping entries `Active`) and reporting `reboundStems`, `unresolvedSignatures` (0 or 2+ candidates), and `likelyDuplicates` (active entries matching an official entry's NFC-normalized form under a different id) as optional fields on `ReconciliationReport` and `LexiconAnswer` (#1829)
