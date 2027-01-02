---
semantics: false
---
- Fixed `suggest` word-split scoring so split candidates pay the additive `TRNG` shape penalty of both accepted halves (both cold and on `SuggestCache` hits) instead of `0`, and deduplicated policy-only Unicode hyphen/apostrophe lookalike joiners to at most one canonical separator per family (#2209).
