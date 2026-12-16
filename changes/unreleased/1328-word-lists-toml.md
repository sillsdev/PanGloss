---
breaking: true
---
- The word-lists document is now TOML, `pangloss-word-lists/v2`, and the JSON `v1` reader is gone with no converter: rewrite a `v1` file as TOML (`format`, `language`, `accepted`, `ignored`; comments allowed). `import-fieldworks-words` writes the canonical TOML, one word per line, and the serve op `wordLists` takes `document` as a string of TOML text (an inline JSON object is refused) or a `path` to a TOML file; `sourceSha256` is over the canonical TOML text (#1328)
