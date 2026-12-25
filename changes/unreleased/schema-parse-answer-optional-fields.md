---
semantics: false
---
- The service schema and `index.d.ts` now mark `ParseAnswer.ruleCosts` and `ParseAnswer.analyses` optional, matching untraced `parse` replies that omit them; `check-skipped-fields-optional.mjs` now also catches `Option` fields with `schemars(schema_with = ...)` and `skip_serializing_if` that lack `serde(default)`.
