## Summary

<!-- Outcome, reason, main risk, and where reviewers should look. Keep small changes short. -->

## Tracking and scope

<!-- Link verified issues and relevant Machine reports/divergence entries.
Use closing keywords only when the whole issue is addressed. State exclusions and follow-ups. -->

## Ledger

<!-- Parser changes (pg-rules, pg-parse, pg-grammar compile, pg-fst traverse, ...) need one line below:
`Ledger: <row name>` from docs/research/optimization/README.md, or `Ledger: n/a (<reason>)`.
Other PRs may delete this section. Checked by .github/workflows/ledger-line.yml. -->

Ledger: n/a (<reason>)

## Release note

<!-- A user-visible change adds one `changes/unreleased/<issue>-<slug>.md` fragment (a Markdown bullet).
Do not edit CHANGELOG.md; see changes/unreleased/README.md. Docs-only or internal work needs none.
A change touching compounding, stem names, allomorph validity, or the analysis/synthesis paths sets
`semantics: true` in the fragment's front matter. -->

## Verification

<!-- Exact managed rust/tools/pg.ps1 commands and results, including conformance scope.
For parse changes: oracle/fixture revisions, complete identity multisets and statuses,
failing-before/passing-after evidence, negative controls, and relevant order/memo variants.
For a semantic or parity change: Ir before/after on tam and the vern check replay (oracle-alignment skill, "Cost gate"); steps alone are not cost evidence.
For docs-only work: documentation gates. Label skipped, capped, timed-out, or blocked runs;
none of those establishes parity. Finite tests do not prove universal parse correctness. -->

<details>
<summary>Review evidence and decisions</summary>

<!-- Follow docs/development-workflow.md and .claude/skills/pr-preflight/SKILL.md.
Record base/head SHAs, reviewed scope, findings and remaining risks.
Link durable ADRs, ledger entries and conformance evidence; do not delete them to shorten a PR. -->

</details>
