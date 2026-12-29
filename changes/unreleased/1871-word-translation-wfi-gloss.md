---
kind: feat
issues: [1871]
---
Word translation Slice 5 adds opt-in import and precedence for human-approved FieldWorks `WfiGloss` entries without changing `grammarId` or default behavior.

- `pg-fwdata` retains `CmAgent` and `WfiGloss` (without retaining empty `CmAgentEvaluation` records) and extracts human-approved wordform glosses via `CmAgent` (`Human == true`) -> `Approves` -> `WfiAnalysis.Evaluations` -> `Meanings` -> `WfiGloss.Form` in analysis writing systems, skipping unapproved parser-only analyses and empty forms.
- `Snapshot` and `CatalogLexicon` gain optional `wfiGlosses` (`BTreeMap<String, Vec<String>>`, omitted when empty). `Snapshot::grammar_hash` (`grammarId`) is strictly invariant. `CatalogLexicon.wfi_glosses` is populated and folded into `translationRevision` only when opted in (`include_wfi_glosses: true`) and non-empty.
- `parse` adds optional `includeWfiGlosses` (default `false`, requires `translation`), and the CLI adds `--include-wfi-glosses` on `parse` (requires `--translate`) and `pack`. When opted in, human-approved `word-gloss` readings precede `entry`, `composed`, and `literal` readings in deterministic deduped order.
