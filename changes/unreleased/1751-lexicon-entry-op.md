---
semantics: false
---
- Add read-only batch `lexiconEntry` serve op resolving `entryIds`, `senseIds`, and `msaIds` case-insensitively across `.fwdata`, `.fwbackup`, `.pgpack`, and HC XML grammars with multi-WS `glossWs` filtering, `allomorphs[].markers`, `senses[]` POS labels, and `msas[].kind` (`stem`, `inflectional`, `derivational`, `affix`) (#1751).
