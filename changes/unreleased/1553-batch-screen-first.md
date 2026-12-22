---
semantics: false
breaking: false
---

- `pangloss batch --screen-first skip` screens each word with the plain screen first and parses only the words it does not reject; a rejected word has TSV status `SCREENED`, no analyses, and `"screened": true` in its `--analyses` row. `--screen-first check` parses every word and fails when a rejected word has an analysis. `batch --cache-dir` reuses compiled screen layers. Without the flag nothing changes. (#1553)
- A damaged `--cache-dir` entry could give a wrong `no`. `pangloss screen --cache-dir` and `batch --cache-dir` now end each entry in a SHA-256 and verify it: an entry that fails, including one written by an earlier build, is rebuilt and overwritten, with one warning line. (#1553)
