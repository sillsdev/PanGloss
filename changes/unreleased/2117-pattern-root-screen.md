---
semantics: true
---
- The screen now builds for a grammar with a lexical-pattern root instead of refusing it with `construct.pattern-root-allomorph`. With `GuessRoots` off it rejects words that only a pattern root accepts, as HermitCrab does; with it on it keeps a guessed-root overlay, so no guessed word is `no`, and `--query` cascade queries and the template stage are refused for that screen (#2117).
