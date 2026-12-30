---
semantics: true
---
- Backtrack a greedy longest-match segment when it ends immediately before a combining mark (`ccc != 0`) and strands that mark, while keeping standalone combining-mark phonemes on the greedy longest match and leaving non-combining greedy failures unchanged (#1656)
