---
semantics: true
---
- One word verdict now answers "is this word right" for the CLI text loop, the C ABI and the browser: the same statuses (`accepted`, `misspelled`, `incomplete`; `unknown-language`, `mixed` and `skipped` are named for the resident check), never a guess, and a lexicon root added through any adapter is seen by `parse` on every other (#961)
  - Browser: `analyzeWord` and `analyzeText` never return guessed analyses (they did when the grammar enabled root guessing); `analyzeText(text, profile)` no longer takes or returns a caller cache (`newCacheEntries` is gone, as are `fromCache`, `candidatesAccepted` and `parseMs`, replaced by `checkMs`); each word token carries the full verdict (`status`, `analyses`, `structured`, the stop flags, `revision`) plus `glosses`, in place of its own `analyses` array
  - C ABI: `hc_analyze_word_json` no longer retries with guessing when a word has no analysis, and its answer gains `status` and `captureCapped`; a grammar whose supplied lexicon cannot be built now fails `hc_grammar_load` with `HC_ERR_GRAMMAR_LOAD` rather than `HC_ERR_PANIC`
  - Supplied-lexicon export: `sourceGrammarFingerprint` is now derived from the grammar's semantic hash, so an export made before this release no longer matches exactly
