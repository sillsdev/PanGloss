---
semantics: false
---
- Resolve `SpanMarks::replaced` owners across `SubsumedChild` records in `Word::span_attribution` so replaced spans owned by subsumed morphs report `nested_morph` instead of `no_morph_owner`, and skip counting live synthesis nodes when `ms.nodes.len() + rhs_len <= 256` (#1770)
