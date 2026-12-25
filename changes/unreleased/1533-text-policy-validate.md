---
semantics: false
---
- Add read-only `mode: "validate"` to the `textPolicy` serve op: runs the same parser, size cap, language check, and three-layer merge as `set` without mutating session state, `inputsStamp`, or `VerdictCache`, returning `ok`, `errors` (`{message, line?, column?, key?}[]`, collecting multiple errors when TOML syntax parses), and `effectivePolicy` when valid (#1533).
