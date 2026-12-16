---
semantics: true
---
- Words whose template battery holds allomorph twins (words that differ only in the allomorph ids of their trail) are analysed once per class and replayed for the other twins, charged `1 + words` work steps; readings, their order and their trails are unchanged, work steps and time fall on ordinary parses, and a traced or stats parse reports the same steps but still searches every twin, with the real work of the word bounded to twice its step limit; the log holds at most 256 KiB per word (#890)
