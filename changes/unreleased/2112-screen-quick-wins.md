---
semantics: false
breaking: false
---
- Marking a few roots for `screen` queries now builds only their paths through the lexicon instead of two copies of the whole trie, so root queries on a large lexicon start much faster; answers are unchanged.
- The screen reads its reduced layers' arcs directly instead of asking each state about every token.
- `suggest` and `classify` keep the edit-ball screen when stems have been added to the lexicon, instead of screening candidates one at a time (#2112, part of #1849).
