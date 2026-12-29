---
breaking: true
---
- `screen --query` answers the queries first and asks the plain screen only about words some query did not answer `no`, so it takes less than half the work per word; `affected` and `uses` are unchanged, and a word every query answers `no` now reads `outcome: undecided` with `reason: screen.not-asked` where it read `yes` or `no` (#1847)
  - A client that reads `outcome` or `counts` from a `--query` run must read `affected` and `uses`, or run the screen without `--query`
- `suggest` and `classify` similarity leave the screen off for a grammar with a phonology rule of more than 64 subrules, where it cost more than it saved (#1847)
