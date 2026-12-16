---
semantics: true
breaking: true
---
- `stems` orders its choices by one weighted score of morpheme count, class size and how root-like the stem's letters are (a character model built from the grammar's own roots and any added stems), with a credit for a bare root; with few roots the order stays the old one. With `limit`, the answer is the head of the full answer. Every affix in a `stems` parse is now named by its authored morpheme key, the one `morphemeStats` uses; before, a FieldWorks affix came back as an empty string, and a morpheme with no key is now an error (#1342, #1393).
