---
kind: feat
breaking: true
semantics: false
issue: 138
---
Bumped `.pgpack` container framing to version 2 (tagged section directory: `MNFT`, `RUNT`, `FOMA`, `META`, `SCRN`, `T0AC`, `TRNG`) while retaining container v1 reads, added Option C runtime payload + separated `META` display catalog, added `pangloss pack`, and added `.pgpack` loading in `pangloss serve`.
