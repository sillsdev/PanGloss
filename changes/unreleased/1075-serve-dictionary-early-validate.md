---
breaking: false
---
- Validate `pangloss serve --dictionary` tags, duplicate languages, pack files, and grammar-language clashes before loading or compiling any grammar, returning `bad_request` naming the offending `language` (#1075).
