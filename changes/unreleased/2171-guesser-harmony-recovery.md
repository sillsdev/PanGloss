---
semantics: true
---
- Lexical guessing now recovers the input surface character definition's first authored representation for underspecified multi-`CharacterDefinition` nodes (for example `{a, e}` left by vowel-harmony un-application), while keeping single-`CharacterDefinition` multi-representation nodes on `FIRST_REPRESENTATION` and `stems` wildcard parses on `as_typed` (#2171).
