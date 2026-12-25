---
semantics: false
---
- Keep unaffected `VerdictCache` entries across whole-entry non-override supplied-root additions and removals in the `lexicon` op via `TopMode::Replace(S_added)`, dropping `stopped()` entries and any entry referencing removed `EntryId`s (including compound non-heads in `morpheme_roots`) and re-stamping surviving entries' revisions (#1698). In-place edits (including `gloss`), overrides, wildcard overlays, `families`, `co_occurrence`, `gloss_language` changes, shared-`SignatureId` mapping changes, compounding non-head eligibility across active roots, and unbuilt/refused/oversized screens fall back to clearing the slot without triggering a screen build.
