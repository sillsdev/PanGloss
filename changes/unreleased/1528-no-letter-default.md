---
breaking: false
semantics: true
---

- Turn `[non_word_rules] no_letter` on in the shipped default (Layer 1) text policy, so `check` and `classify` report tokens with no letter (`123`, `--`) as non-words (`policy.no-letter`) without any policy loaded; a pgpack or workspace layer can still set `no_letter = false` (`#1528`).
