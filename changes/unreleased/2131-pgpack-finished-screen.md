---
breaking: true
---
- The first `screen` on a `.pgpack` no longer rebuilds the screen: `pangloss pack` stores the finished screen tables in `SCRN` beside the cascade layers (#2131). Packing takes longer and packs grow a little; repack to get the faster load. This build still reads older packs, and an older engine refuses a rebuilt one. `--cache-dir` screen entries are rebuilt once (screen codec version 3).
