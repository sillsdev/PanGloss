# Transcripts

A transcript is a text file replayed against an adapter by `tests/support/transcript.rs`.

- `# ...` lines are comments.
- A `>` line is a request to send.
- A `<` line is the JSON the next line read must equal. The first `<` line, before any `>`, is the `ready` line.
- In an expected value, the string `"$any"` matches any value, including an absent key.
- The string `"$str"` matches any non-empty string and fails when the key is absent (`grammarId`, `configHash`).
- `# requires: <capability>` skips the lines up to `# end` when `ready.capabilities` lacks it. A case is tagged, never copied per adapter.
- A header line `# project: <path>` (before the first request; the path is relative to the `pg-service` crate) names the grammar the transcript runs against. Without one it runs against `../pg-parse/tests/data/trace-family.xml`.
- In a request, the string `"$repeat(<text>,<n>)"` is replaced by `<text>` written `<n>` times, for a word too long to keep in the file.
- `@<call> <json>` runs a lexicon call (`lexicon.add`, `lexicon.remove`) on an adapter that has a lexicon surface, and the next `<` line reads its `{"ok":..}` envelope. `# requires: lexicon-calls` skips the lines up to `# end` on an adapter without one (`pangloss serve`). The `lexicon` capability of `# requires:` is the serve op of that name, which every adapter answers.
- In a request, the string `$fingerprint` is replaced by the session lexicon's `sourceGrammarFingerprint`, so a transcript can send a LexiconDocument the session accepts.
