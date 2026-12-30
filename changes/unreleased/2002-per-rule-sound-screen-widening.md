---
kind: perf
---
Screen compilation widens individual phonology rules with more than 64 subrules via a sound optional widening ladder (dropping one environment side with deduplication, then dropping both environments if still over budget) and records them in `Accounting::widened_phonology`, while `suggest`/`classify` replace the raw 64-subrule cliff with a deterministic compiled-screen cost gate over distinct table bytes, max table states, and layer count (#2002).
