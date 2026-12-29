---
breaking: false
semantics: true
---

- Where a deletion rule removes a segment found only in suffixes, the parser now restores it only where the rest of the word can follow it, and holds the restored segments of one gap together as one set of sounds, so words with many possible restorations take much less work. Every conformance fixture keeps its readings. Holding a set can also find readings that were missed before. The conditions that keep it safe were found by testing and are not proved. A new info diagnostic, `grammar.rule.deletion-tail-filter`, says whether this acts on a grammar and which condition stops it. The filter stays off for a grammar with a rule whose places can undo what each other needs; this covers simultaneous changes and deletions, insertions, and rules that change how many segments there are. It acts where several deleted segments can stand side by side, and then finds readings the grammar generates that HermitCrab misses, such as a suffix `-yay` deleted by two rules in turn (#1556).
