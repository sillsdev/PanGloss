---
semantics: true
---
- The compound head check stays on when a session adds stems (`lexicon` op, `batch --lexicon`), and an added stem of a class with the head feature can start a head; before, one added stem turned the check off, so words that finished without added stems reached the per-word memory cap with them (#1835)
