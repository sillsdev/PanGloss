---
breaking: false
semantics: true
---

- Where a deletion rule removes a segment found only in suffixes, the parser now restores it only where the rest of the word can follow it, and holds the restored segments of one gap together as one set of sounds, so words with many possible restorations take much less work. It does so only for a grammar without phonological features and metathesis, where every rule changes one segment, joins several into one, or inserts one segment at every place at once, and every affix and compound leaves its base in one unchanged piece. For such a grammar every reading found before is still found, and some readings the grammar generates that HermitCrab misses are found too, such as a suffix `-yay` deleted by two rules in turn. A word near the work cap can be cut that was not before, and the other way round; a cut word is reported as incomplete, as always. A new info diagnostic, `grammar.rule.deletion-tail-filter`, says whether this acts on a grammar, or which single rule stops it (#1556).
