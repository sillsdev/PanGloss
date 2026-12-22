---
breaking: false
semantics: false
---
- The `screen` op takes an optional `casePolicy`, with `check`'s values: it then reads each word as `check` does (the text policy's normalization and non-word rules, and the lowercase form where the written one does not settle), adds `form` to rows that are not ruled out, answers `ignored` with `ruleId` for a non-word, and, when the lexicon holds added stems, answers `undecided` (`lexicon.supplied-roots`) instead of `no`. Without the field, answers are unchanged; an older PanGloss refuses it as an unknown field, so send it only when `interfaces.serveOps.screen.request` lists it (#1526).
