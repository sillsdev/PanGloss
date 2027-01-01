---
semantics: false
---
- `pangloss morpheme-stats --weighting em` divides an ambiguous word's count over its readings by how probable the counts so far make each one, so a far-fetched split no longer counts as much as a common word; `--em-rounds` caps the rounds (default 10), and the default stays the even `1/n` split (#2150)
