---
semantics: true
breaking: false
---
- An infixed word is no longer rejected by an ad hoc "adjacent to right" exclusion because the split root was counted twice (#2109).
- An ad hoc exclusion is now checked at every occurrence of its key morpheme or allomorph, so a repeated affix no longer escapes it; this differs from HermitCrab until sillsdev/machine#752 is fixed (#2091).
