---
breaking: true
---
- Standardized `pg-wasm` grammar and session builder errors, normalized service `describe()` metadata, and derived real `JsonSchema` for `Sem*` and `SemOp` IR types (#1985, #1929):
  - `PanGlossGrammar` constructors (`new`, `withoutWorkLimits`, `withWordMemCapMib`) now throw structured `{code, message, details}` errors instead of plain strings; `PanGlossSessionBuilder.withWordMemCapMib` checks for address-space overflow at `build` time with `bad_request`.
  - `docs/formats/pangloss-service.schema.json` and `packages/service-types/index.d.ts` now emit typed `Sem*` unions and `SemOp[]` instead of untyped `string`/`{}[]` stubs; `PersonSpec.person` is now optional and typed `person?: SemPerson | null`.
  - `describe()` on `classificationMatrix`, `classificationGuide`, `generate`, `effects`, and `match` now includes `version`, `readOnly`, `request`, and `errors` (keeping legacy keys `requestFields` and `errorCodes`), enforced by `pg-service` registry tests for all described ops except `parse`.
