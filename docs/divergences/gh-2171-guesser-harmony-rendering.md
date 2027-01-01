# gh-2171: Lexical guess rendering recovers the input surface segment for underspecified multi-CharDef nodes; hc.dll picks the first table representation

Kind: behavioural (finds guessed roots hc.dll drops when rule un-application widens a stem segment).
Status: temporary: remove when the Machine change for sillsdev/machine#754 lands and the oracle pin moves past it. Upstream: sillsdev/machine#754; PanGloss #2171.
No `Reference-defect rows:` line yet: the pinned conformance suite predates `edge-cases/guesser-harmony-rendering` (`sillsdev/fieldworks-parser-conformance#372`, commit `bd0bd33680c3fe05b414572797b5fa27425282b9`). Name it here when the pin moves.

## What hc.dll does

In `Morpher.LexicalGuess` (`Morpher.cs:522-590`, calling `match.ToString(table, false)` at `HermitCrabExtensions.cs:251-270`), every matched shape node renders as `table.GetMatchingStrReps(node).FirstOrDefault()` in table document order. When a phonological rule such as progressive vowel harmony un-applies across stem vowels and leaves an underspecified multi-`CharacterDefinition` node (for example `{a, e}` with `a` ordered before `e`), hc.dll discards the input surface vowel (`e`) and renders `a`. Forward synthesis then reproduces the wrong harmonic suffix (`...a'ya != ...e'ye`) and rejects the guess.

## Decision

For ordinary lexical guessing (`GuessSpelling::recover_underspecified`), PanGloss aligns the matched shape nodes against the NFD-normalized input word (first with a memoized exact contiguous substring match, then with a bounded semi-global DP fallback minimizing `(node_skips + char_skips, char_skips)` when unwritten/deleted segments prevent an exact match):

- Nodes matching **multiple distinct `CharDefId`s** recover the aligned `CharDef` and emit that `CharDef`'s first authored representation.
- Nodes matching **a single `CharDefId`** (including multi-representation segments such as `o` / `o\u0301`) stay on `FIRST_REPRESENTATION`.
- If alignment fails or hits the work/cell cap, affected nodes fall back to `FIRST_REPRESENTATION`.
- Wildcard `stems` parses keep `GuessSpelling::as_typed` unchanged, and `--refuse-listed-stem-guesses` stays literal case-sensitive NFD equality.

## C# site

`Morpher.MatchNodesWithPattern` (`Morpher.cs:597-625`, called from `Morpher.LexicalGuess`, `Morpher.cs:522-590`) and `HermitCrabExtensions.ToString` (`HermitCrabExtensions.cs:251-270`).

## Rust site

- `pg-parse/src/surface.rs` (`matching_cd_reps_for_node`)
- `pg-parse/src/guess.rs` (`GuessSpelling::recover_underspecified`, `render_match`, `render_recover_underspecified`)
- `pg-parse/src/morpher/wildcard_order.rs` (`Morpher::reach_analysis_word`)
- Tests: `pg-parse/tests/guesser_harmony_rendering.rs`, `pg-parse/src/guess/tests.rs`
