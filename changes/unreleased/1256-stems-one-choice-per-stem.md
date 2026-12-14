---
semantics: true
---
- `stems` answers one choice per stem with the `classes` that fit it, ranked best first, instead of one row per stem and class; `limit` is optional and defaults to every choice found within the deadline, and counts stems (a word that five classes parse whole is one choice, so the choices that strip an affix are reached); the wildcard parser is built once per lexicon revision, not on every request (#1256)
