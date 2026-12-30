# gh-1656: segmenting backtracks across a match that strands a combining mark; hc.dll rejects the word

Kind: behavioural (C# defect, sillsdev/machine#731, owner confirmed bug awaiting suite row).
Status: temporary: remove when the Machine change for sillsdev/machine#731 lands and the oracle pin moves past it. Upstream: sillsdev/machine#731; PanGloss #1656.

No `Reference-defect rows:` line yet: `fieldworks-parser-conformance` has not added a row for this case (tracked on `sillsdev/fieldworks-parser-conformance#281`). Name it here when the pin moves.

## Decision

When a greedy longest match ends immediately before a combining mark (`ccc != 0`) and that mark cannot be consumed (for example NFD `nau\u{0301}` when `au` and `u\u{0301}` are declared without standalone `\u{0301}`), PanGloss backtracks to a shorter match so the base character stays with its combining mark (`n` + `a` + `ú`). When a combining mark is itself a declared sound (such as a tone mark), greedy longest match succeeds first and is unchanged (`n` + `au` + `\u{0301}`). Non-combining greedy overlaps (such as `abc` with `a`, `ab`, `bc`) are unchanged.

## C# site

`CharacterDefinitionTable.cs` (`GetShapeNodes` / `Segment`): greedy longest-match loop with no backtracking and no combining-mark boundary check.

## Rust site

`pg-grammar-model/src/segment.rs` (`segment_fast`, `segment_units`, `segment_with_patterns`, `resolve_from_first`); unit tests in `pg-grammar-model/src/segment/tests.rs`.
