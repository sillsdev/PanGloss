---
breaking: false
semantics: true
---

- Analysis no longer loses a reading when a rewrite rule's left environment can match nothing (for example `V? _`) and other segments come before the target (#1681).
