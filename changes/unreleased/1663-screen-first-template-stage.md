---
semantics: false
breaking: false
---

- `pangloss batch --screen-first` and the `screen` op now use the template stage where it pays: for 800 words or more. It rejects more words that have no analysis and never one that has. `SCREENFIRST` ends with `template_stage=` and the `screen` answer carries `build.templateStage`, both with the reason when the plain screen was used. A long `screen` request may wait once per session for the second screen to build. (#1663)
