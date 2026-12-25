---
semantics: false
---
- `suggest` and candidate generation preserve Indic combining vowel signs and viramas (10 South Asian scripts) so vowel-sign changes count as edits rather than zero-cost `diacritic` variants (#1761)
- `classificationGuide` honors the server default `wordTimeout`, `classificationMatrix` checks server timeout before seed lookup and reports lowered ceilings in optional `matrix.clampedBudgets` (#1765)
