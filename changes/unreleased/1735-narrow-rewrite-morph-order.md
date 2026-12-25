---
breaking: false
semantics: true
---

- Narrow rewrite replacement nodes (`Kind::Narrow`) stay bare for morph order while `anchor_keys` advances past deleted nodes and every synthesis entry point soft-deletes (`probe = true`), matching HermitCrab's morph-order nesting for whole-root, partial-root, and cross-edge rewrites in both iterative and simultaneous modes. Morph-span attribution is decoupled via `replaced_key` and `SpanMarks::replaced` so replaced nodes remain attributed to their source morph and cross-edge mergers still report `span_lost_by_rule` (#1735).
