---
semantics: false
---
- Add optional `casePolicy` (`"written-then-lower"` or `"exact"`) to the `parse` serve op using `check`'s `judge_case_policy` helper and session text-policy locale; replies carry `form` (`"written"` or `"lowercase"`) when `casePolicy` is sent and omit it when absent (#1584).
