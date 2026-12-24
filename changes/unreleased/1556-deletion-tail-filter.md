---
breaking: false
semantics: true
---

- Where a deletion rule removes a segment found only in suffixes, the parser now restores it only where the rest of the word can follow it, and holds the restored segments of one gap together as one set of sounds, so words with many possible restorations take much less work. No reading changed on any real word or conformance fixture tested; the conditions that keep it safe were found by testing and are not proved. A new info diagnostic, `grammar.rule.deletion-tail-filter`, says whether this acts on a grammar and which condition stops it (#1556).
