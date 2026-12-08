# Upstream optimizations (a C# change in `sillsdev/machine`)

For someone else's speedup, for example machine#670. The `conformance` lead owns Machine PRs and issues; PanGloss reviews and comments.

## State of the upstream items (checked 2026-12-08; recheck with `gh pr view <n> -R sillsdev/machine --json state,mergedAt`)

| Machine item | State upstream | PanGloss |
|---|---|---|
| machine#655, remove redundant deletion matches | merged 2026-12-07 | ported as #875 (merged 2026-12-05, closes #874); ledger row `machine-655-redundant-deletion-matches` |
| machine#670, unapply one-segment deletions with a Kleene star | open PR | ported as #882 (merged 2026-12-07); ledger row `machine-670-deletion-star` |
| machine#591, #565, #512, #635, #653 (performance issues) | open issues | ledger rows `fst-flat-registers`, `tracing-keeps-merging`, `emission-lexical-cull`, `optional-run-enumeration`, `null-derivation-hypotheses` |
| machine#601 | open, the record of dead ends | read it before proposing anything |

Two lessons from 2026-12-07. Check a claim about what HermitCrab does at the Machine file and line before an issue is filed: machine#675 was
filed on a wrong reading and closed the same day. A port that passes tests and conformance can still change real parses: the port of the
machine#663 behaviour (PanGloss #888) lost readings on one lane grammar, so a semantic change needs a before and after on the lane grammars.

The screen has no upstream item. `sillsdev/machine` has no FST cascade, so a screen idea has no Machine issue and no C# replay; its prior
art is the finite-state literature and toolkits listed in `sources.md`.

## Review workflow

1. Fetch the PR and its merge base into Machine worktrees (`stile worktree new machine ...`); build both.
2. Replay the conformance suite and our real and calibration grammars on base and on head with the C# oracle tooling
   (`.claude/skills/oracle-alignment/SKILL.md`).
3. Compare the analysis multiset per word. Report losses and gains, each with a minimal repro. Replay base against base first: if it is
   nondeterministic, say so before blaming the PR.
4. Time on Windows on a sample (`sampling.md`); Linux timings are provisional.
5. Where the conformance lead has a fuzz harness, fuzz small synthetic grammars on both builds.
6. Post a concise review on the Machine PR. Synthetic examples only, no real-language words. Cross-link the PanGloss PR or issue.

## Combining with a Rust speedup

Measure the C# change alone, ours alone, and both together, on the same words (`sampling.md`). If the upstream change is inexact (it loses
or gains analyses), measure a corrected variant too and report what correctness costs. Land the best exact option in PanGloss: one, both, or a
variant. Report the numbers on the Machine PR so C# can adopt the exact version.
