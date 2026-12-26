---
breaking: false
semantics: false
---
- Zone reduplication free copies now emit each bounded segment position over the input part's resolved natural-class token set instead of the full unit alphabet, and `MAX_FREE_BOUND` is raised from 4 to 6 so length-5 and length-6 bounded copies stay bounded instead of widening to arbitrary length (#1699)
