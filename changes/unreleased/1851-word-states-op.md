---
area: service
breaking: false
---
Add the read-only `wordStates` serve op and pure `classify_word_states` helper (`pangloss.word-states` v1) to classify and count a text's words in one run across `setAside`, `parses`, `needsStem`, `unfinished`, `grammarGap`, and `notJudged` (#1851). Supports counting from finished parse rows with strict provenance-digest verification or running live against the loaded grammar and supplied lexicon without treating `accepted`/`ignored` word-list entries as parsed.
