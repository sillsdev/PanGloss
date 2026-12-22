---
breaking: false
semantics: false
---
- The `screen` op takes an optional `casePolicy`, with `check`'s values: it then reads each word as `check` does (the text policy's normalization and non-word rules, and the lowercase form too when it differs, keeping the word if either form is kept; without queries the lowercase form is skipped when the written one is already `yes`), adds `form` to rows that are not ruled out, and answers `ignored` with `ruleId` for a non-word. Without the field, answers are unchanged except as below; an older PanGloss refuses it as an unknown field, so send it only when `interfaces.serveOps.screen.request` lists it (#1526).
- Behaviour change for hosts that send supplied roots: when the session's lexicon adds stems, `screen` answers `undecided` with `lexicon.supplied-roots` wherever it answered `no`, for rows and queries, with or without `casePolicy`. The old `no` could rule out a word the added stem makes parse (#1582).
