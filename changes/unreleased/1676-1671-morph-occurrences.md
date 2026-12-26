---
breaking: false
semantics: false
---
- Preserve `application` and `subsumed` on `WordAnalysis.morphOccurrences` and add opt-in surface-ordered `morphOccurrences` projection across `batch --analyses --morph-occurrences`, `parse --trace --json --trace-details --morph-occurrences`, and `serve parse` (`analyses: true` or `traceDetails: true` with `morphOccurrences: true`) so repeated affixes and compound members are preserved while default `morphs` stays HermitCrab/FieldWorks-compatible (#1676, #1671)
  - `why-not` now preserves repeated affix applications (collapsing only pieces sharing one application) when matching expected sequences.
  - Output is unchanged when `morphOccurrences` is omitted or `false`.
