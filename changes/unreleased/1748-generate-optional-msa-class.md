---
semantics: false
---
- Make `msaClass` optional in `generate` requests (and `cell.msas` refs): when omitted or `null`, resolve the MSA class from the compiled grammar using the same path shared with `effects` (#1748).
