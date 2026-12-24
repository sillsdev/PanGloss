---
breaking: true
---
- A word's structured analyses and generation from one of them are service ops, and the separate C calls are gone: `hc_abi_version()` is 8.
  - Instead of `hc_analyze_word_json`, open a service and send `{"op":"parse","word":...,"verdict":true}` to `hc_service_call`; the answer's `verdict` is the old `value`.
  - Instead of `hc_generate_words_json`, send `{"op":"generate","analysis":{"revision":...,"analysis":...}}`; the answer has `revision`, `analysis`, `words` and `completion`. A refusal is an `error` with `code` (`revision_conflict`, or `bad_request` with `reason`).
  - `serve` and the browser `call` answer both too.
