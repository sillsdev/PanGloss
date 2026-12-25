---
semantics: true
---
- Stop copying the deleted LHS node's `input_key` onto `Kind::Narrow` replacement nodes and advance `MutShape::anchor_keys`'s `previous` key across deleted nodes, matching HermitCrab's `AddAfter(range.End)` and postorder morph attribution when a narrow rewrite replaces an entire root before prefix reduplication (#1735).
