---
semantics: false
---
- Share the session verdict cache between `check` and untraced `parse` requests with `analyses: true` and `morphSpans: false` when the session uses default parse options and the word is NFD, so repeated `check` and `parse` calls reuse finished readings without re-parsing (#1697).
- Never store a word stopped by a limit or cancel as finished from `parse`, and bypass the cached entry when a `parse` request specifies a tighter `maxWork` than the cached step count or a `maxMemMib` limit.
