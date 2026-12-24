---
semantics: false
breaking: false
---

- A grammar that sets `inflectBeforeCompounding` or `deriveBeforeCompounding` parses with far less work: PanGloss asks the lexicon first which splits and affixes can lead to a root. On one real grammar the option cost 98 times the work without this and costs 1.2 times with it; on another it costs about what it costs with the option off. A word whose first member can carry many affixes can still cost about 3 times as much. Readings are the same, and a grammar without the options does the same work as before (#934).
