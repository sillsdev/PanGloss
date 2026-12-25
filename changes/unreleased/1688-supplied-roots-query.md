---
semantics: false
---
- Add the read-only, serve-only `lexiconSuppliedRoots` op returning the complete, unranked, sorted list of active supplied root IDs matching an optional POS `class` (by name, abbreviation, label, or GUID/id, NFC case-insensitive, including all transitive subclasses) and/or exact whole `gloss` (NFC case-insensitive against the root's single untagged gloss), with live session state and `complete: false` + `stopReason` when stopped early (#1688).
