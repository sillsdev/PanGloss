---
breaking: false
semantics: false
---

Add the read-only `predict` serve op (`#1545` Slice C) for live exact-prefix (`maxEdits: 0`) and single-root paradigm prediction. `predict` combines sorted NFC attested-word prefix lookup (`TRNG` `word_counts` and open-document `SurfaceWordCounts` with `maxChecks: 0` and Turkish `İ`/`I` case folding), a pure-Rust `wasm32`-clean edge-affix prefix-chain index (`prefixBranches[]`), forward prefix-trie walks across official and `pgl_...` supplied roots (with a reserved supplied-root quota), and bounded `Morpher` synthesis guided by `preferredShells` / `preferredClasses` and `Training::Shape` `top_root_seqs` / `top_class_seqs`, emitting rich `affixes[]` (`{ id, slot, side }`), `alternativeReadings`, and optional `counts.docRootCount`.
