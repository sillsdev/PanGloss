---
status: accepted
---

# Build and test cost is bounded

Epic #1593. In December 2026 a three-line parser edit rebuilt 22 crates and 41 test programs and wrote
0.67 GB, and development wrote about 200 GB per working day (measured). No single change did that. Test
programs, profiles, feature switches, CI jobs and scripts were added one at a time, and nobody had to
say what they cost.

## Decision

A rule that names a slice is not true until that slice lands.

1. **A local test run builds the changed crates, plus one conformance program when an engine crate
   changed** (#1604, #1607). Dependents contain their own copy of the parser, so building them repeats
   what CI does. There is no local full check: GitHub tests the whole, once, before a merge.
2. **At most one program under a crate's `tests/`, and new tests join it** (#1604 for the parser crates,
   #1622 for `pg-cli`). Every program links the parser again.
3. **`pg-cli` and `pg-service` each compile once for their tests** (#1621, #1622): tests in `src` and a
   program under `tests/` never both, because that makes Cargo compile the crate twice, which is dear for
   a large crate. `pg-service` has no such program: its library's test program includes the files under
   `tests/`, so an edit there alone rebuilds that program. The features its tests need are its default
   features, which the workspace dependency turns off. Small crates may keep both.
4. **No crate's tests depend on a crate above it.** Otherwise an edit builds upward and back again. The
   table lists the four that remain; no slice removes them yet.
5. **One native feature set, the released one** (#1619), **and two profiles, `dev` and `release`** (#1620).
   Each extra combination is another full build, and tests of a program we do not ship miss real faults.
   Only the browser build leaves the FST compiler out.
6. **Each CI check runs once per change** (#1611). Fast checks run on the pull request, the rest in the
   merge queue, long fuzz runs at night.
7. **Test processes write at most 2 MB to disk in a run.** `pg.ps1` measures this and warns where it
   keeps test temp files in RAM (Linux, not CI); elsewhere it says that it did not measure.
8. **An addition says what it replaces and what it costs.** This holds for a test program, profile,
   feature, CI job, build seed, cache or gate script, in the pull request that adds it. Reviewers check it.
9. **A bound only goes down.** Raising one needs an owner decision, named in the same pull request.
10. **A cost over its bound warns; it never fails a build, a pull request or the queue.** Work must not
    stop for a count, and measured costs differ between machines.

## How it is enforced

One test in `pg-repo-guards` (`tests/cost_bounds.rs`) reads `cargo metadata` and the source tree, builds
nothing, and compares what it counts with one table. The table lists only what is above the rule: a
crate with one program under `tests/` needs no line. A number over its bound prints one warning line, in
`pg.ps1 -Mode check` and on the pull request. The nightly run keeps one issue with every number over its
bound and every bound that can now be lowered; the change that made a saving lowers its bound. Script
lines count in whole thousands, so ordinary edits do not touch the table. One thing fails: a test file
that no program includes, because it never runs: each file must be reached through `mod` and `#[path]`
lines from a crate's `src/lib.rs` or from a test target, its own or another crate's.

A count cannot see bytes, CPU or minutes. Those are followed in #1593.

## Consequences

- A fault in a dependent crate shows in the merge queue, not before the push.
- Some tests of private details are deleted. Each deletion names the test that still catches the fault.
- Because nothing blocks, a cost can still grow. It is then listed until somebody removes it or the owner
  raises the bound.
- #1619 removes the feature switches of [ADR 0026](0026-cascade-runtime-compiler-seam.md); its crate
  boundary stays.
