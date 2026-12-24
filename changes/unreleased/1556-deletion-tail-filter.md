---
breaking: false
semantics: true
---

- Where a deletion rule removes a segment found only in suffixes, the parser now restores it only where the rest of the word can follow it, and holds the restored segments of one gap together as one set of sounds, so words with many possible restorations take much less work. Every conformance fixture keeps its readings. Holding a set can also find readings that were missed before. The conditions that keep it safe were found by testing and are not proved. A new info diagnostic, `grammar.rule.deletion-tail-filter`, says whether this acts on a grammar and which condition stops it (#1556).
