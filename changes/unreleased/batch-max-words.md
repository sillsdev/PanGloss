---
semantics: false
breaking: false
---
- `pangloss batch --max-words N|all` parses at most `N` words, in file order; a word `--screen-first skip` rejects does not count, and the screen stops once `N` words wait to be parsed. Every later word has TSV status `NOTPARSED` and `"notParsed": true` in its `--analyses` row, which is neither a pass nor a failure, and stderr ends with a `MAXWORDS` line. Leaving the flag out means `all`, as before. Motif sees the new flag in `--describe`.
