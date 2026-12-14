---
semantics: true
---
- a compounding rule keeps the head root's morph record when an earlier zero-width rule (such as a Modify rule that changes nothing) took the root's only node: the analysis has its root morpheme instead of `root_morpheme_index` -1, and such an analysis now also appears as its own signature set, matching the fixed Machine HermitCrab (#1242)
