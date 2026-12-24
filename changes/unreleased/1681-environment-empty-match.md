---
breaking: false
semantics: true
---

- Analysis no longer loses a reading when a rewrite rule's left environment can match nothing (for example `V? _`) and other segments come before the target (#1681). The same matcher reads allomorph environments, in parsing and generation: a required one of this kind now holds mid-word, and an excluded one now refuses there, so a grammar with such an environment can also lose a reading that was wrong, including a later allomorph that the earlier one now blocks.
