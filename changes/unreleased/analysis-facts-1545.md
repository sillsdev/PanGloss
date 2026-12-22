---
semantics: false
breaking: false
---

- Experimental: `pangloss batch --analyses --analysis-facts` adds a `facts` member to each reading: the word's part of speech and features after derivation as authored ids with labels, each root's class id (`null` with `classAbsent` for a guessed root or one with no part of speech); no flag equals the old bytes. Serve op `inventory` takes `includeRootClasses` and then also answers `rootClasses`, the classes of roots no added stem can be stored beside (#1545)
