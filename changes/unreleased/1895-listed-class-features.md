---
semantics: true
---
- **Readings can change for grammars whose sounds have phonological features: compare your whole word list once.** A natural class listed by its sounds now matches what FieldWorks's parser matches: every sound that fits the feature values of the listed ones, not only the listed ones (#1895)
  - Some words gain a reading and some lose one; grammars whose sounds have no features read as before
  - If one listed sound has no features, the class matches every sound
  - A load warning, `grammar.natclass.matches-unlisted`, names each such class, the sounds that come in and the rules that use it
