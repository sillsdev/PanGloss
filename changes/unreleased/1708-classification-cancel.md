---
semantics: false
---
- Forward the request cancel flag and effective wall-clock deadline (including the server's default `wordTimeout`) into each `classificationMatrix` derivation's `SynthesisBudget`, so cancellation and timeouts stop mid-derivation instead of only between derivations (#1708).
- Preserve earlier truncation reasons (such as `timeLimit`) instead of letting `formLimit` overwrite them when truncating `classificationMatrix` output (#1708).
