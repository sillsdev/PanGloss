---
breaking: false
semantics: true
---
- A compound whose first member takes a restored (deleted) segment next to the matched span no longer loses readings: the root lookup for that member now covers the restored segment, as the shape built for it does (#1247).
- A compound member or copied part that reads a restored segment at the end of a word a second time is no longer treated as not captured, which lost compound readings (#1247).
