---
status: accepted
---

# User words enter through the service only

Owner decision, 2026-12-23: "we do want adding user lists - but one canonical way".

The C library had twelve `hc_lexicon_*_json` calls and the browser build twelve matching methods, beside the service ops that
`serve`, Vern and both libraries already answered. Two ways to add the same words meant two contracts to keep in step.

## Decision

- A host adds a user's words through `pg_service::handle`: the `wordLists` op (accepted and ignored words) and the `lexicon` op
  (added stems).
- The host keeps the LexiconDocument. An add, change or removal is an edit of that document, which is sent whole.
- The separate C and browser calls are deleted, with no shim or deprecation period. The C ABI version is 7.
- A browser host uses the same service.

Analysis, generation from an analysis and class classification stay, and will move into the service (owner direction,
2026-12-23). Until then they are calls beside it.

## Rejected

Keeping per-host calls for adding words. Each host would read and change the lexicon by its own rules, and every new rule
would be written and tested two or three times.
