---
semantics: false
---
- `screen` no longer allows epsilon outputs for alpha-variable private rows when every combination of values for the row's unconstrained lanes is already covered by a defined segment with a non-empty spelling (for example, Turkish's complete 8-vowel grid). This stops vowel-harmony intermediates from dropping suffix vowels and cuts Turkish `d2` false positives sharply without missing HC parses (#2134).
