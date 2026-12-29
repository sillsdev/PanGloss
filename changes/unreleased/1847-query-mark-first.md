---
breaking: true
---
- `screen --query` answers the queries first and asks the plain screen only about words some query did not answer `no`, so it takes less than half the instructions per word (measured on North Sámi, 2,000 words); `affected` is unchanged, as is `uses` except that a row whose plain answer is `no` no longer lists a phonological query (its counts drop by that row), and a word every query answers `no` now reads `outcome: undecided` with `reason: screen.not-asked` where it read `yes` or `no` (#1847)
  - A client that reads `outcome` or `counts` from a `--query` run must read `affected` and `uses`, or run the screen without `--query`
- `suggest` and `classify` similarity leave the screen off for a grammar with a phonology rule of more than 64 subrules, where it cost more than it saved, so their suggestions stay at one edit; the answer reads `screen: tooCostly` (#1847)
- No `schemaVersion` changes: the new reason code and the new `screen` value are added to the current versions (#1847)
