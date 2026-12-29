---
semantics: true
---
- An affix none of whose allomorphs can match the word's edges is now turned down before it is attempted, so words with many affix rules parse in fewer steps, and a word near a work limit may now finish; readings are unchanged (#1842)
  - `--stats` no longer counts allomorph attempts for an affix turned down this way, and counts each inverse syntactic check once where it could count it twice
  - tree traces and `--partials` are unchanged
  - `edge_index` off turns it off for comparisons
