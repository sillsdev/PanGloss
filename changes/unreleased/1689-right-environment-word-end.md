---
breaking: false
semantics: true
---

- A right environment that can match nothing before the word end (for example `_ (x) #`) now holds when only optional segments or boundaries follow the target (#1689). The same matcher reads allomorph environments, in parsing and generation: a required one of this kind now holds there and an excluded one now refuses, so a grammar with such an environment can also lose a reading that was wrong.
