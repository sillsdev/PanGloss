# Transcripts

A transcript is a text file replayed against an adapter by `tests/support/transcript.rs`.

- `# ...` lines are comments.
- A `>` line is a request to send.
- A `<` line is the JSON the next line read must equal. The first `<` line, before any `>`, is the `ready` line.
- In an expected value, the string `"$any"` matches any value, including an absent key.
- `# requires: <capability>` skips the lines up to `# end` when `ready.capabilities` lacks it. A case is tagged, never copied per adapter.
