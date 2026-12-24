---
semantics: false
breaking: false
---

- `pangloss batch --screen-first` and the `screen` op now use the template stage where it pays: for 800 words or more. It rejects more words that have no analysis and never one that has. `SCREENFIRST` ends with `template_stage=` and the `screen` answer carries `build.templateStage`, both with the reason when the plain screen was used. The op builds the stage in the background on the first long request, and the plain screen answers until it is ready, or for good if that build fails. So the same word can be `no` in a long request and `yes` in a short or an earlier one (neither answer loses an analysis). (#1663)
