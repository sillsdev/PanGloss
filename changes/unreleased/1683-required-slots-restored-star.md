---
breaking: false
semantics: true
---

- Analysis no longer loses a reading when two or more required affix slots need segments that one restored (deleted) segment stands for: the required-slot look-ahead now lets it stand for any number of them, as the affix rules do (#1683).
