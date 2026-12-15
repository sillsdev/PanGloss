---
breaking: true
---
- Release fragments accept a `breaking: true` front matter key; `release.ps1 -Prepare` lists those first under "Breaking and format changes". Any other front matter key still refuses the release (#1276)
