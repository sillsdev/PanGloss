# Agent build loop

Use a fresh PowerShell process for every managed Rust command:

```powershell
pwsh -NoProfile -File rust/tools/pg.ps1 -Mode check -Package <package>
```

Every compile mode fails up front on anything CI would refuse, before tests or a build start:
rustfmt is applied to the tree, a comment-hygiene violation exits 41, clippy with `-D warnings`
(the same command CI runs; `-Mode check` is that command followed by the `pg-repo-guards` tests) exits 40. Fix what they report and rerun;
do not switch to bare cargo to get past them. Run `-Mode check` before every commit.

Do not call `pg.ps1` with `&` from a reusable PowerShell host. The managed script sets build
environment variables for its child processes; process isolation prevents one worktree's target
directory or cache experiment from reaching the next invocation.

Run one PowerShell test file in a fresh process, or use the aggregator that already gives every
file its own process:

```powershell
pwsh -NoProfile -File rust/tools/tests/<name>.tests.ps1
pwsh -NoProfile -File rust/tools/tests/run-all.ps1
```

Running several `*.tests.ps1` scripts with `&` in one host contaminates later fixtures with global
functions and environment from earlier files. A combined-host failure is not a suite result.

CI runs the aggregator twice in `rust-ci.yml`: in the Windows gates, and in `linux-script-tests` for the cases that run
only on Linux. The Linux job runs when `rust/tools/`, `rust-ci.yml` or a composite action changes. It prints how many
cases ran and names each one that skipped. It fails on a skip its list does not expect, and the required Windows check
fails when it fails.

## Cost bounds

`pg-repo-guards` counts test programs, feature switches, profiles, CI jobs, script lines and a few more, and compares
them with the table in `rust/crates/pg-repo-guards/tests/cost_bounds.rs`
([ADR 0028](../adr/0028-build-and-test-cost-is-bounded.md)). Run it with
`pwsh -NoProfile -File rust/tools/pg.ps1 -Mode test -Package pg-repo-guards`. A count over its bound prints a warning
and passes; lower a bound when you make a saving. A `.rs` file under a crate's `tests/` that no program includes fails:
add a `#[path = "../name.rs"] mod name;` to a file in `tests/harnesses/`.

## Classify before retrying

`helper_unknown_error: setup refresh had errors` occurs before PowerShell starts. It is a workspace
launcher failure, not a Cargo, test, or repository failure. Retry the exact command once with the
execution tool's `require_escalated` sandbox permission. Give delegated agents that recovery in
their task. If the escalated retry also fails, run the diagnostic itself with the execution tool's
`require_escalated` permission. This read-only diagnosis needs access to the sandbox logs:

```powershell
pwsh -NoProfile -File rust/tools/sandbox-refresh-diagnostic.ps1
```

The diagnostic selects the newest `sandbox*.log` under `.codex/.sandbox` and reports the latest
direct runtime read/execute validation path, its character count, and a classification. Pass
`-CodexRoot <path>` or `-LogPath <path>` to inspect a fixture or a specific log. It only reads log
data and never moves or deletes files.

If the result identifies a long generated CUA Node pnpm cache path, verify the exact target exists,
is one hash-named cache entry, and has the same ACL as its parent; also confirm the entry is idle and
that neither the source nor quarantine parent chain contains a reparse point. Recheck those facts
immediately before moving the entry, because the diagnostic cannot prevent a later filesystem change.
Create a quarantine directory under `.codex/tmp`, then use the reported `Move-Item` command yourself
to move only that one directory outside the runtime tree. Keep it for recovery and do not delete it
or any parent directory. After the move, verify that a normal sandboxed command and an
`apply_patch` operation both work. If either still fails, move the quarantined directory back to
its original path and report the launcher failure with the diagnostic output. Do not start another
build or change a code hypothesis before resolving the pre-launch failure.

When a command returns a running session or times out after launch, inspect its Cargo, rustc,
linker, and slot descendants before retrying. A timeout never authorizes a duplicate build.

## Shared build state

Measure available physical memory, CPU load, and active Cargo trees before a build-heavy
handoff. Use `pg.ps1` for all Rust work and let its shared slots govern concurrency.

The sccache daemon is machine-wide. Before a stop, restart, configuration experiment, or cache
counter reset, verify that no managed build or run slot can be using it. If another slot is active,
wait or use an isolated server; do not disrupt the shared daemon. Preserve cache objects unless the
experiment explicitly requires eviction, and distinguish a warm Cargo target (zero compiler calls)
from an sccache hit.

A test run (`-Mode quick|test|conformance-test`) holds a build slot only while it compiles
(`cargo nextest run --no-run`), then takes a run-pool slot for the tests, so a long fuzz or `-Full` run does not
pin one of the two build slots; the doctest step runs under the run slot too. Heavy modes re-run themselves under `stile run --class <class> --name pg-<Mode>` (`-Class`, default normal). Do not wrap `pg.ps1` in `stile run` yourself: stile then records the run under the wrapper's name (`pwsh`), and `pg.ps1` can only say so. The wrap waits for host load, memory and the disk floor; free disk by hand with `pg.ps1 -Mode gc -Apply -DiskOnly -StaleWorktreeDays 2`. `-DiskOnly` deletes target-directory build output, plus `rust/target` of idle worktrees
with no process inside; it reaps no process or slot holder and removes no worktree. It prints each idle worktree with
its `stile worktree remove <path>` command for a human. A manual `-Mode gc -Apply -StaleWorktreeDays N` removes a
worktree only through `stile worktree remove` and refuses a detached HEAD, a branch with no upstream or unpushed
commits, a locked worktree and any process with its cwd or an open file inside.

Record the exact command, target directory, Cargo time, wrapper time, and relevant cache counters.
A mechanism is accepted only by its observed effect.

## Sharing build output across worktrees (#714)

Decision: every worktree keeps its own `CARGO_TARGET_DIR`; sccache is the shared layer and is on by
default whenever `sccache` is on PATH (`-NoSccache` is the emergency opt-out). Do not point two
worktrees at one target directory. Measured on 2026-12-02 (pg-cli, `pg-test-opt`, WSL2, machine at
load 55-90 on 20 cores, so wall times carry waiting; CPU seconds are user time):

| Case | Target dir | CPU s | Disk |
|---|---|---|---|
| Own target, no sccache, test build | 699 MB | 1016 | 699 MB per worktree |
| Own target, sccache cold | 760 MB | 457 | 760 MB + cache |
| Own target, sccache warm from another worktree | 766 MB | 455 | 766 MB + 126 MB shared cache |
| Shared target, second worktree | 760 MB | 875 | +61 MB |
| Two worktrees building at once, shared target | | wall 373 s | second build blocks on the build-dir lock |
| Two worktrees building at once, own targets + sccache | | wall 194-309 s | no target lock |

CPU seconds under this load vary by up to about 2x between identical runs (the cold sccache build used
less CPU than the uncached one); read the rows for direction, not for small differences.

What the numbers say:

- sccache saves compile time on third-party crates (223 Rust hits in the warm run). Workspace crates are
  keyed by path, so a new worktree recompiles them either way. It does not shrink a target dir.
- A shared target saves the disk (+61 MB for a second worktree) but not the workspace-crate compiles,
  because cargo's fingerprints include the checkout path. It also serializes concurrent builds on the
  build-dir lock, and it is unsafe: cargo uplifts `target/<profile>/pangloss` for every worktree, and
  integration tests find the binary through `CARGO_BIN_EXE_pangloss` at that uplifted path. After two
  worktrees built into one target, `deps/` held two different `pangloss` binaries (83 MB and 104 MB)
  and the uplifted one matched only one of them, so the other worktree's tests would run the wrong
  parser. That failure is silent, so the repo does not offer a shared target.
- pg.ps1 already limits builds to two slots machine-wide, so more build parallelism is not the lever.
  Disk is: a pg-cli build is 0.7 GB, the full workspace 4-7 GB. Keep finished worktrees short-lived and
  let `pg.ps1 -Mode gc` reclaim their targets.

Setting up sccache on Linux: install a release binary onto PATH (`sccache` 0.20.1,
`x86_64-unknown-linux-musl`, from github.com/mozilla/sccache/releases). With no `SCCACHE_DIR` or
`PANGLOSS_CARGO_CACHE_ROOT`, pg.ps1 uses `$XDG_CACHE_HOME/sccache` (else `~/.cache/sccache`), one cache
for every worktree of the user, capped at a tenth of the free space (20-150 GB). Keep the target
directory on a local filesystem: on a 9p mount (`/mnt/g`) sccache fails with
`failed to set permissions for file ... No such file or directory` while restoring a hit.
On Linux sccache is required. pg.ps1 fails with one error line, and never falls back to an uncached build
silently:
- exit 31: sccache is not installed (install it with the stile machine profile, my-skills#8, or a release
  binary on PATH).
- exit 32: the target is under `/mnt/<drive>/` (move `CARGO_TARGET_DIR` to the Linux filesystem).
- exit 13: the sccache probe fails (check `SCCACHE_DIR` permissions and disk, or reinstall), or the running daemon
  caches somewhere other than `SCCACHE_DIR` or not on a local disk. sccache has one server per port and a daemon
  left by an experiment keeps its own `SCCACHE_DIR`, so the check reads `sccache --show-stats` and prints the
  `sccache --stop-server` fix (stop it only when no build runs).
- exit 13 also covers the port: pg.ps1 uses the caller's `SCCACHE_SERVER_PORT` (it never sets it; a non-port value exits 13
  with a hint). When the variable is set, a server must already listen on that port (start it with
  `SCCACHE_SERVER_PORT=<port> SCCACHE_DIR=<dir> sccache --start-server`): pg.ps1 refuses to let a client auto-start one there. The daemon's "Cache location" is compared with `SCCACHE_DIR` on every platform, Windows included (slashes,
  case, trailing separators and 8.3 names normalised). That comparison is what catches a Windows client with the port
  unset reaching WSL's server on the default 4226. Before cargo, pg.ps1 also runs a throwaway `cargo check` (with
  `CARGO_INCREMENTAL=0`, `SCCACHE_RECACHE=1`, and `SCCACHE_CLIENT_SIDE` unset) the way every build spawns cargo (same
  spawn, environment, priority, rust-root cwd; fresh target dir) to force a server-side cache miss and requires that
  server's "Compile requests" counter to move, so a wrapper that sees another port, another environment, a dropped
  request, or a server whose temp folder was deleted stops the build at exit 13 with the port and an
  `sccache --stop-server` fix hint. This is best effort: another build's compile between the two counter reads can mask
  a dead client. Whenever pg.ps1 starts or probes the daemon (and before it switches `TMPDIR` to a per-run `pg-run-*`
  test folder on Linux), it resolves `TMPDIR`/`TEMP`/`TMP` outside `pg-run-*` so the shared daemon never keeps a deleted
  run directory. On a machine that runs WSL and
  Windows sccache, give Windows its own port (for example 4326) and `SCCACHE_DIR` in the build shell. Opt-outs are
  `-NoSccache` and `PANGLOSS_SCCACHE=off`.
- Cache errors the daemon counted before the run print a warning with the same fix. Errors that grow while a run
  compiles make that run exit 13.

pg.ps1 sets `SCCACHE_IDLE_TIMEOUT=0` and, when `stile` is on PATH, fills any unset `SCCACHE_DIR`, `SCCACHE_CACHE_SIZE` and `SCCACHE_SERVER_PORT` from `stile build-env --shell` (without stile sccache's own defaults apply) before it starts a daemon. The only ways around it are explicit: `-NoSccache`, or `PANGLOSS_SCCACHE=off` for a caller that
cannot pass a switch; the latter prints a warning line on every run. CI does not call pg.ps1 and keeps its
own cache.

## Build seeds: a new worktree starts from a built `rust/target`

A first build in a fresh worktree recompiles every workspace crate, proc-macro, build script and test binary,
because sccache serves only the third-party crates. A build seed is a copy-on-write (reflink) snapshot of a fully
built `rust/target` at one `origin/main` commit. `.stile/on-worktree-new` copies the seed for the new worktree's
commit, or the nearest ancestor's within 50 commits, into `rust/target`, then gives every tracked file that is
identical between the seed's commit and HEAD the mtime it had in the seed build. Cargo compares source mtimes with
its dep-info outputs, so only the files that differ, and their dependents, recompile. The seed's fingerprints name
the stable path (see above), so the copy is valid in any worktree. Measured at one commit: first build 145 s with
nothing compiled in 18.4 s (see the PR for the end-to-end run).

- Store: `<clone>/.git/pangloss-build-seed/<sha>/` (`target/`, `MANIFEST.json`, `mtimes.tsv`), at most
  `PANGLOSS_BUILD_SEED_CAP` seeds (default 3), least recently used evicted, and only after a new seed is saved.
- Producer: `stile follow-main PanGloss` keeps a detached `seed-main` worktree at the tip of `origin/main` and runs
  `pwsh -NoProfile -File rust/tools/build-seed.ps1 -Action produce`: each `pg.ps1` line in
  `rust/tools/build-seed-modes.txt` in order (edit that file to change what is built; today only `-Mode test -CompileOnly`; its clippy pass already produces the artifacts `-Mode check` reuses), then the save.
  `produce` sets `STILE_SEED_PRODUCER=1`, which makes that pg.ps1 run skip rustfmt and comment hygiene (CI gates both, and
  rustfmt would rewrite the tree the save needs clean) but keep clippy, whose artifacts every worktree run reuses. It logs a UTC
  timestamp per step; admit and slot waits are in the `pg-runs.jsonl` receipt. A seed is saved only from a clean worktree whose HEAD is on `origin/main` and whose
  target names no worktree path; a failed mode saves nothing. `-Action save` alone snapshots an existing build.
  `pg.ps1 -Mode test -CompileOnly` builds the test binaries and runs nothing.
- Which copies are kept: after its builds, `produce` runs each mode a second time (nothing left to compile) with cargo
  logging every unit it checks, and writes each one's profile directory and hash to `rust/target/.pg-seed-used`. Both
  prunes then keep those units, whatever they depend on, and anything built after the list, so a copy from an old
  profile, toolchain or dependency version goes. Without a list, or in a profile directory where it covers fewer than
  half of the unit names, the newest copy of each unit is kept instead, and the prune says so. A unit no line of
  `build-seed-modes.txt` builds is therefore not carried into the seed. The second pass runs only `-CompileOnly` lines;
  any other line means no list is written.
- Live prune: after a save, `produce` prunes `seed-main`'s own `rust/target` with the snapshot's rules, printing counts,
  sizes and the largest groups before it removes anything. It takes cargo's locks on each profile directory and skips
  if a build holds one. A failed prune is printed and leaves the run and the seed as they were.
  `build-seed.ps1 -Action prune -DryRun -RepoRoot <seed-main> [-ListFile <path>]` shows the list and removes nothing.
- Concurrency: a restore marks its seed `IN_USE.<pid>` and eviction skips a marked seed whose process is alive (the cap
  is then exceeded until the next save). The restore checks the copy has the entry count the manifest recorded and
  fails if not, so a seed removed mid-copy is never used short.
- Restore results: `build seed: hit exact|ancestor N back <sha> in <s>`, or `miss (<reason>)` with exit 0 (no seed,
  different toolchain, target already present). A restore that was attempted and failed (no reflinks, corrupt manifest,
  git or copy error, mtime restore) removes what it copied, exits non-zero with the cause and fails worktree creation;
  stile keeps the worktree. Each restore appends a line to `<store>/restore.log`; `build-seed.ps1 -Action list` shows it.
- `PANGLOSS_BUILD_SEED=0` skips save and restore. The store and `rust/target` must be on one reflink filesystem (btrfs,
  XFS). A toolchain change (`channel = "stable"` floats) makes old seeds a miss until the producer saves a new one.

## Run receipts

Each run also appends one JSON line (mode, worktree, HEAD, build-seed result, admit wait, slot wait, build, test and total seconds, exit code) to `~/.cache/pangloss/timings/pg-runs.jsonl`. `pwsh -NoProfile -File rust/tools/pg-timings.ps1 [-Mode test]` prints the median and p90 per mode. `PANGLOSS_TIMINGS_LOG=off` disables the log.

## Fast paths, profiles, and escape hatches

- **Local inner loop (Linux, not CI):** `check`/`quick`/`test`/`corpus-test`/`conformance-test` build with `pg-test-local` (non-incremental, `opt-level = 1`, deps at `3`); `build`/`release`/`doc`/`run` keep their profiles. CI and Windows keep `pg-test-opt`.
- **No debug info in local tests (#1561):** `pg-test-local` builds with `debug = false`, which keeps relinks small. A panic still names its file and line (`panicked at crates/...:12:5`), and a backtrace still names its functions. When the backtrace frames need line numbers too, set one variable for the run: `CARGO_PROFILE_PG_TEST_LOCAL_DEBUG=line-tables-only pwsh -NoProfile -File rust/tools/pg.ps1 -Mode test -Package <package>` with `RUST_BACKTRACE=1`. It builds separate copies of the workspace crates, so the first such run compiles them again and the default build stays usable afterwards.
- **Fresh fast path:** before admit, `pg.ps1` probes clippy and the compile-only step with a refusing rustc wrapper; if nothing would compile it skips admit and the build slot (`[pg] fresh: ...`).
- **Stable path:** with `bwrap`, those modes run cargo with the worktree mounted at `~/.cache/pangloss/stable-worktree`, so sccache hits across worktrees. A path under it in build output means the same path under your worktree.
- **Warm no-op path (Linux, not CI; `check`/`quick`/`test`):** a stamp in `~/.cache/pangloss/warm` records that this exact tree (git tree plus content hash of dirty and untracked files, toolchain, flags, profile, package) passed rustfmt, comment hygiene, and clippy and had nothing to compile. A repeat run skips those, the probe, and the verbose preflight and goes straight to the test runner, which always runs; cargo still decides freshness, and a changed `deps`/`.fingerprint` write time is a miss. The doctest step is skipped only when the filter is an identifier found in no library path and in no library file with a code fence. An uncontended run/build slot is taken without the holder listing.
- **Gate store (Linux, not CI):** the same content key (git tree, dirty and submodule content, every cargo config from the rust root up and in `CARGO_HOME`, all `CARGO_*`/`RUSTC*`/`RUSTFLAGS*`/`RUSTDOC*`/`RUSTUP_*`/`CLIPPY_*`/`PANGLOSS_*` env minus bookkeeping, rustc and clippy versions) names one file per passed gate in `~/.cache/pangloss/gates` (rustfmt, comment hygiene, each clippy command). A new worktree at an already-checked tree skips those gates. Only passes are recorded, only if the tree is unchanged when the gate finishes; tests are never cached. Gitignored or generated files that clippy reads (`include_str!` of an ignored file) are not in the key; `PANGLOSS_LINT_CACHE=off` forces a real run.
- **Run temp root (Linux):** `quick`/`test`/`conformance-test` run with `TMPDIR` set to one `pg-run-<pid>-*` directory that is removed afterwards. Where `/dev/shm` is a tmpfs and the run is not in CI, the directory is there, so test temp files stay in RAM; elsewhere (CI, Windows) it is on disk as before, and the run says so in one line.
  - Cap: 96 MB per run (`PANGLOSS_TEST_TMP_CAP_MB`). A run that passes it is stopped and exits 46. A full test run peaks at about 33 MB.
  - Admission: before a run starts, every live run is counted as if it will fill its cap; the run needs its own cap plus 4 GB of available RAM, the same cap free in the tmpfs, and, under a memory limit (a pane's or `stile run --memory-max`), the cap plus 2 GB left under it: the temp files count against that limit. A run whose processes the kernel kills for memory says so; after an exit 137 the next run removes what was left in RAM. It waits up to 600 s (`PANGLOSS_TEST_TMP_WAIT_SECONDS`), then exits 46. It never moves to disk on its own.
  - A killed run's directory is swept, in tmpfs and on disk, by the next run.
  - `PANGLOSS_RUN_TMP=off` or `PG_KEEP_TEST_TEMP=1` leaves the tests on the ordinary temp folder.
- **Tool tests (Linux):** `rust/tools/tests/run-all.ps1 [name ...]` gives its scripts one root of the same kind, with the same admission, guard and cleanup and the same cap. Each script's process gets `TMPDIR` there, and `XDG_CACHE_HOME` too, with the comment checker's store pinned to the real one; sccache keeps the folder the caller or stile names, else its own default through a link. A passed cap or no RAM exits 46. Each script runs through `test-write-runner.sh`; the run warns, and still passes, when the scripts send more than 2 MB to disk, naming the three largest; the `release-*` scripts are counted apart, against 10 MB. The total goes into the run log. Processes nobody reaps (daemons, `systemd-run` or `stile run` scopes) are not counted.
- **Disk writes per run:** where the temp root is in RAM, each run prints what its test phase sent to disk (`write_bytes`; tmpfs is not counted), and, per test process through `test-write-runner.sh` set as the cargo target runner, what the tests themselves sent; cargo's own compiling is only in the first figure. Neither figure has the sccache server's compiles and cache writes, filesystem metadata, or anything written after the reading. Test processes over 2 MB get a one-line warning naming the megabytes, the limit and the largest writers; the run still passes, and the run log keeps the byte count (`test_write_bytes`). Where writes are not measured (CI, Windows, macOS, `PANGLOSS_RUN_TMP=off`, `PG_KEEP_TEST_TEMP=1`, a cargo target runner already set), a passing run says in one line that the limit was not checked.
- **Escape hatches:** `PANGLOSS_LINT_CACHE=off` (never read or write the cross-worktree gate store), `PANGLOSS_CONFORMANCE_MIRROR=off` (otherwise the conformance suite is cloned from a per-user bare mirror under `~/.cache/pangloss`, rebuilt from the remote when missing or corrupt), `PANGLOSS_WARM=off`, `PANGLOSS_DOCTEST_SKIP=off`, `PANGLOSS_FRESH_PROBE=off`, `PANGLOSS_TEST_PROFILE=pg-test-opt`, `PANGLOSS_STABLE_PATH=off`, `PANGLOSS_INCREMENTAL_MIN_FREE_GB` (default 30; below it the incremental dir is deleted before compiling).
