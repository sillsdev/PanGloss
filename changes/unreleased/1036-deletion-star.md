---
semantics: true
---
- A one-segment deletion rule is undone as one star per place, so any number of copies of the deleted segment come back (#1036)
  - Readings the grammar generates with two or more copies of a deleted segment are now found at every `DelReapps` setting; no reading is lost
  - A deletion that cannot delete adjacent copies puts back one plain optional copy, so grammars whose deletions never run (Mbugwe) stay cheap
