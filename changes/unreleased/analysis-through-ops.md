---
breaking: true
---
- A word's structured analyses and generation from one of them are service ops, and the separate C calls are gone: `hc_abi_version()` is 8.
  - Instead of `hc_analyze_word_json`, open a service and send `{"id":"1","op":"parse","word":"w","verdict":true}` to `hc_service_call`; the answer's `verdict` is the old `value`.
  - Instead of `hc_generate_words_json`, send `{"id":"2","op":"generate","analysis":{"revision":"rev_...","analysis":{...}}}`, with the verdict's `revision` and one entry of its `structured`; the answer has `revision`, `analysis`, `words`, `complete`, `stopReason` and `completion`. A `cancel` or `wordTimeoutMs` stops it, and then `complete` is `false`. A refusal is an `error` with `code` (`revision_conflict`, or `bad_request` with `reason`).
  - Every request needs an `id`, different from the `id` of every other request then running on any service that shares the grammar handle. An empty `word` is now `bad_request`.
  - `serve` and the browser `call` answer both too.
  - Generating from a parsed word's analysis does not always give the word back; the main engine cause, affixes going on in reverse order, is PanGloss #1692.
