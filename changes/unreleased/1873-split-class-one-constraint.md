---
semantics: true
---
- A word is no longer lost when a rule's left environment can give an alpha variable two values and the right environment accepts only one of them: analysis tries each value. Words that HermitCrab parses are found again, and a few that HermitCrab generates but cannot parse are found too (sillsdev/machine#745) (#1873)
- A segment natural class in a character table of more than 63 definitions is matched as one constraint in analysis and in alpha-variable environments, which takes fewer work steps (#1873)
