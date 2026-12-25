---
semantics: false
---
- Add opt-in `groupByStem` and `wordCounts` fields to `stems` proposals mode, returning cross-word NFC-grouped and ranked `candidates` (`stem`, ranked `classes`, `words`, `wordCount`, `tokens`) while omitting `candidates` when `groupByStem` is omitted or `false` (#1749).
