---
semantics: true
---
- Match FieldWorks `ILexEntry.ShortName` when naming affix rules and resolving `<Strata>` entries (#2027): use only the default vernacular writing system (citation form, else lexeme form, else first alternate form, else `???`), add `MoMorphType` affix markers only when the default-WS citation form is absent, and append positive homograph numbers.
