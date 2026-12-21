---
breaking: false
semantics: true
---

- Turn `[non_word_rules] no_letter` on in the shipped default (Layer 1) text policy, so `check` and `classify` report tokens with no letter (`123`, `--`) as non-words (`policy.no-letter`) without any policy loaded; a pgpack or workspace layer can still set `no_letter = false` (`#1528`).
- `no_letter` runs before grammar and dictionary evaluation, so a letterless word the grammar accepts reports `ignored`; a grammar whose orthography writes whole words without any letter-category character ships `no_letter = false` in its pack text policy. Lm and Lo marks such as U+02BC (`ʼ`) and U+01C3 (`ǃ`) count as letters (`#1528`).
