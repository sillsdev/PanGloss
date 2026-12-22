---
semantics: false
breaking: false
---

- `pangloss batch --screen-first skip` screens each word with the plain screen first and parses only the words it does not reject; a rejected word has TSV status `SCREENED` and no analyses. `--screen-first check` parses every word and fails when a rejected word has an analysis. `batch --cache-dir` reuses compiled screen layers. Without the flag nothing changes. (#1553)
