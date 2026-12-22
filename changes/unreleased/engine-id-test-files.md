---
breaking: false
semantics: false
---
- The engine build id (`BUILD_REVISION`, carried in `grammarId`) no longer covers test files under a crate's `src/`, so editing a test keeps the id. The id changes once with this release, and results cached under an older id are computed again.
