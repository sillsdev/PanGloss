---
semantics: true
breaking: false
---

- `ParseAnalysis` projection (`pg-parse`) now groups all fragments sharing a circumfix's explicit `Some(application)` identity when an infix splits its prefix or suffix half (excluding `subsumed` fragments from endpoints and preventing `application: None` from stealing `Some(_)` pieces), keeping valid circumfix readings instead of failing with `MissingCircumfixOccurrence` while still reporting genuinely missing halves (#2240).
