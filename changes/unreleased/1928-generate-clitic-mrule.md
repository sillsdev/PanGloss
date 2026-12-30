---
semantics: true
---
- `generate`: resolve dual-compiled clitic `MoStemMsa` entries in `morphemes[]` (when `ruleId` and `formGuid` are omitted) to their unique clitic affix-process rule (`role: "rule"`) when the grammar has no authored compounding rules (ignoring synthesized default compounding rules and inflectional-type variants), keeping `msa_not_owned_by_entry`, enclitic-as-root, `formGuid`, and authored compounding `NonHead` behavior unchanged (#1928)
