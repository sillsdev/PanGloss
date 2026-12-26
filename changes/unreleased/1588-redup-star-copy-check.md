---
breaking: false
semantics: true
---
- Reduplication copy-agreement checking now reads zero-width deletion-star re-reads (`read_span`) and empty captures, aligns copies made only of optional nodes, and collapses identical adjacent trailing deletion stars during shape generation so valid `nullable-copy-partition` shapes are not evicted (#1588)
