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

Analysis, generation from an analysis and class classification move into the service (owner direction, 2026-12-23).

## Amendment: analysis and generation are service ops

- A host reads a word's structured analyses with `parse` and `verdict`, and generates from one with `generate` and `analysis`.
  `hc_analyze_word_json` and `hc_generate_words_json` are deleted, with no shim or deprecation period. The C ABI version is 8.
- An analysis goes out and comes back as an opaque JSON object, tied to the lexicon revision it was read at.
- Class classification is the ops `classificationMatrix` and `classificationGuide`. Neither keeps state: the host holds the
  matrix and its answers. The `hc_classification_*` calls and the browser's `classificationMatrix` method and
  `ClassificationGuide` class are deleted, and the C ABI version is 9. No call is left beside the service.

## Rejected

Keeping per-host calls for adding words. Each host would read and change the lexicon by its own rules, and every new rule
would be written and tested two or three times.
