---
breaking: false
semantics: false
---
- Added optional `accept_without_suggest` list (`+Use/SpellNoSugg` analogue) and `[overrides]` (`misspelled -> intended` Tier-0 correction map) to `pangloss-word-lists/v2` documents (#2001). Forms in `accept_without_suggest` are accepted by `check` (`status: "accepted"`, `source: "wordlist"`) while excluded from `suggest` (vouched scans, edit-1/edit-2, costed, dictionary, and capitalized forms). Entries in `[overrides]` run in O(1) at Tier-0 ahead of edit-1 candidates with locale-aware case folding, casing adaptation, `never_offered` / `accept_without_suggest` suppression, and `check`/vouched target validation across both grammar and dictionary sources. `wordLists` `mode: "patch"` accepts `list: "acceptWithoutSuggest"` and preserves `[overrides]`. `wordLists` answers emit optional `acceptWithoutSuggest` and `overrides` counts when non-zero.
