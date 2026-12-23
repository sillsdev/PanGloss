---
breaking: false
semantics: false
---
- Where a deletion rule removes a segment found only in suffixes, the parser now restores it only where the rest of the word can follow it, so words with many possible restorations take much less work. Readings are unchanged in every tested grammar; two invented grammars where the fewer restorations uncover an older loss are recorded as open. A new info diagnostic, `grammar.rule.deletion-tail-filter`, says whether this acts on a grammar and which condition stops it (#1556).
