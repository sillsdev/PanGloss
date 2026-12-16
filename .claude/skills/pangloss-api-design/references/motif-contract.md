# The Motif contract

Motif is the one pinned consumer. It lives in a separate repository; paths below are in that repo.

## Where Motif pins

- `src/SIL.Motif.Host/PanGloss/PanGlossInterfaceVersions.cs`: `SourceTag` (a PanGloss tag; `pangloss-release.json` `interfaces.sourceTag` is the other place; read the current value there),
  `TraceDetailsSchemaId` (`pangloss.trace-details`, schemaVersion 7), grammar-health schemaVersion 6, facts schema 10, batch-TSV column positions.
- `PanGlossRequest.cs` and `WarmPanGlossPool.cs`: the argv and serve requests it sends (serve `parse` only, with `traceDetails`).
- `PanGlossSurface` probes `--describe`; a missing key means the op is absent.
- `FakePanGloss`: a test double "matching the pinned binary" (Motif ADR 0019), with its own surface test. A third copy of
  the truth; it can drift from both PanGloss and the constants.
- The Motif build fails when the bundled parser or any of its formats does not match, and GrammarCheckQuery refuses a mismatch.

Read these before judging whether a change is safe. Motif lands on Windows: never read Motif's pins or caller data from the
WSL clone, which goes stale (the first API review did, and got callers and the pin wrong). Ask the motif-cli lead, or read the
Windows clone (`herdr-x run win`). Motif is under an owner order of no legacy and a tight API (sillsdev/motif#572).

## What is frozen

Anything Motif parses keeps its shape and its default bytes: batch TSV 5, `pangloss.trace-details` 7, `pangloss.diagnostic` 3,
`pangloss.grammar-health` 6, facts 10, stats cache 13, the serve `parse` result, `--describe`. Only additive keys until the pin moves.

## The near-miss (#521)

The first draft of #521 made trace-details v6 the default. The LAND review caught it, and the merged version made v6 opt-in
with the default byte-identical v5. It shipped no break. The lesson: a test must compare the shipped binary's default output
bytes against the version Motif pins (the contract test below), so a reviewer is not the only defence.

## The contract test

- `rust/crates/pg-cli/tests/contract/motif/` holds a fixture for each PanGloss call Motif makes (argv or serve request): the
  minimal expected response shape plus the format ids pinned, every step must equal what the binary produces, and `contract-changes/` holds one file per fixture change. The fixtures ship
  with each tag, and Motif validates `FakePanGloss` against the same files.
- The PanGloss test runs the built binary on a tiny synthetic grammar, validates the response, asserts `--describe` lists every
  flag, op and field in the contract and asserts default bytes of the pinned formats.
- A PR that must change a contract fixture is a breaking PR: Motif issue linked, Motif pin move linked.
