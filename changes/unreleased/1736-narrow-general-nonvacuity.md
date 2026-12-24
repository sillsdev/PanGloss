---
semantics: true
---
- Rules pairing a self-feeding deletion with an expansion or merge subrule no longer spin until
  timeout or work cap during analysis; narrowing now reports a change only when a node's features,
  spelling set, optional flag, or leftover insertions actually change, and skips nodes restored
  within the same rule application (#1736)
