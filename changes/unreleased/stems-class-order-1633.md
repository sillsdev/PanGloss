---
breaking: false
semantics: false
---
- `stems` tries each guessed stem's word classes in the order its ranking gives, the open document's class counts included. When a request reaches its limit on tries and the document's weight is above 0, it can now offer a different class (#1633).
