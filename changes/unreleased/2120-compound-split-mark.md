---
semantics: false
breaking: false
---
- A compound reading that only splits a listed entry into its parts now carries `splitOfListedEntry`, the entry's id, in `parse` (`analyses` and `traceDetails`), `queryWords` and `batch --analyses`; no reading is added, removed or reordered. `ready.capabilities` gains `compoundSplitMarks` and `--describe` gains `interfaces.compoundSplitMark`. A host that refuses unknown reading members must accept the new one before taking this build: an older Motif build pointed at this binary with `MOTIF_PANGLOSS_EXE` rejects `splitOfListedEntry` on `batch --analyses` and serve rows (Motif otherwise runs its pinned release and adds the member in the pin-bump PR) (#2120).
