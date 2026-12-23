---
status: accepted
---

# Build and test cost is bounded

Epic #1593. In December 2026 a three-line parser edit rebuilt 22 crates and 41 test programs and wrote
0.67 GB, and development wrote about 200 GB per working day (measured). No single change did that. Test
programs, profiles, feature switches, CI jobs and scripts were added one at a time, and nobody had to
say what they cost.

## Decision

1. **A local test run builds the changed crates, plus one conformance program when an engine crate
   changed.** Dependents contain their own copy of the parser, so building them repeats what CI does.
   There is no local full check: GitHub tests the whole, once, before a merge.
2. **At most one program under a crate's `tests/`, and new tests join it.** Every program links the
   parser again.
3. **A large crate the table names keeps all its tests in one place:** in `src`, or in one program
   under `tests/`, never both. Both makes Cargo compile the crate twice.
4. **No crate's tests depend on a crate above it.** Otherwise an edit builds upward and back again.
5. **One native feature set, the released one, and two profiles, `dev` and `release`.** Each extra
   combination is another full build, and tests of a program we do not ship miss real faults. Only the
   browser build leaves the FST compiler out.
6. **Each CI check runs once per change.** Fast checks run on the pull request, the rest in the merge
   queue, long fuzz runs at night.
7. **A test run writes at most 2 MB to disk.** Everything else stays in RAM.
8. **An addition says what it replaces and what it costs.** This holds for a test program, profile,
   feature, CI job, build seed, cache or gate script, in the pull request that adds it.
9. **A bound only goes down.** Raising one needs an owner decision, named in the same pull request.
10. **A cost over its bound warns; it never fails a build, a pull request or the queue.** Work must not
    stop for a count, and measured costs differ between machines.

## How it is enforced

One test in `pg-repo-guards` reads `cargo metadata` and the source tree, builds nothing, and compares
what it counts with one table. The table lists only what is above the rule: a crate with one program
under `tests/` needs no line. A number over its bound prints one warning line, locally and on the
pull request. The nightly run keeps one issue with every number over its bound and every bound that can
now be lowered; the change that made a saving lowers its bound. Script lines count in whole thousands, so
ordinary edits do not touch the table. One thing fails: a test file that no program includes, because it
never runs.

`pg.ps1` measures rule 7 on every local run. Reviewers check rules 8 and 9.

A count cannot see bytes, CPU or minutes. A weekly line in the maintainers' build review compares
megabytes and core-seconds per local run, runner-minutes per merge and the share of failed queue runs
with the figures in #1593. It reports; it blocks nothing.

## Consequences

- A fault in a dependent crate shows in the merge queue, not before the push. If failed queue runs reach
  18% (9% in December 2026), the main tests also run on pull requests that change the parser or
  `pg-service`. At 20 to 25% this decision is reopened.
- Some tests of private details are deleted. Each deletion names the test that still catches the fault.
- Because nothing blocks, a cost can still grow. It is then listed every night until somebody removes it or
  the owner raises the bound.
- This ADR changes the feature switches of [ADR 0026](0026-cascade-runtime-compiler-seam.md); its crate
  boundary stays.
