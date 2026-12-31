---
semantics: true
breaking: false
---
- Leave an output-only feature variable open in synthesis and record it as unresolved instead of keeping the input node's feature value (#1898)
- Share a restored star segment between a rewrite rule's target and environment even when star sets are off so readings needing one restored segment as both target and context are preserved (#1703)
