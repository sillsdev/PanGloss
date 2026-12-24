---
breaking: true
---
- `classificationMatrix` and `classificationGuide` can be cancelled and take `wordTimeoutMs`, so neither can hold `serve`.
  - A stopped matrix has `truncationReason` `cancelled` (a new value) or `timeLimit`. The guide's answer has two new members, `complete` and `stopReason`.
  - Budgets over 262144 derivations or candidates, 4194304 steps or 60000 ms are lowered to those.
  - A guide matrix with more than 128 forms, more than any `classificationMatrix` returns, is `bad_request` with `reason: "invalid_classification_matrix"`.
