---
semantics: false
breaking: false
---
- Marking a few roots for `screen` queries now builds only their paths through the lexicon instead of two copies of the whole trie; answers are unchanged.
- The screen reads its reduced layers' arcs directly instead of asking each state about every token.
- `suggest` and `classify` keep the edit-ball screen when stems have been added to the lexicon, instead of screening candidates one at a time (#2112, part of #1849).
- Internal: the marked `screen` search can prune with a `CoReach` table; no query attaches one yet.
