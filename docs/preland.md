# Preland: light default, `-Full` for the queue-owned gates

`pg.ps1 -Mode preland` is required before landing on main. The merge queue (`merge_group` Rust CI) reruns the
heavy gates on every PR, and six parallel full prelands once took 30-80 minutes waiting for build slots (#715),
so the default runs only what CI cannot do for you earlier. Details: `rust/tools/preland.ps1`.

## Default

`fmt` (`cargo fmt --check`), `clippy` (CI's features, comment hygiene), the pg-cli source guards, every
`rust/tools/tests/*.tests.ps1` in parallel, and `focused-tests`: the crates the diff touches plus their
reverse dependencies (the `-Affected` resolver of `pg.ps1`), minus the FST crates (`pg-foma*`).
A change to the workspace `Cargo.toml`, `Cargo.lock`, toolchain or `rust/.config` selects every default member.
Fixture and data paths (`samples/data/`, `conformance-staging/`, `docs/divergences/`, `docs/formats/`,
`rust/tools/fixtures/`) add the crates that read them and conformance.
`conformance` and `wordmaker-parity` also run when the diff touches an analysis crate (`pg-parse`, `pg-rules`,
`pg-grammar`, `pg-grammar-model`, `pg-featstruct`, `pg-shape`, `pg-fst`, `pg-analyzer`, `pg-cost`) or the `machine` pin.

## Order, and stopping early

Tool tests start first and run beside the other steps. Then, in order: `fmt`, `clippy`, `ci-doc-gate`,
`source-guards`, `stats-manifest`, `motif-contract`, `wasm-api`, `wasm-size`, `pg-cli-gates`,
`conformance-fixtures-gate`, `wordmaker-parity`, `conformance`, and last `focused-tests`.

`focused-tests` does not start once a step has failed or timed out. The summary then has the row
`NOT RUN  focused-tests  NOT RUN: <step> failed` and an `INCOMPLETE` line, the exit code is the failure's (42, or
43 for a timeout alone) and no pass receipt is written. Tool tests still running at that point are not waited
for, so their verdict does not stop `focused-tests`. `pg-cli-gates` (`-Full`) still runs after a failure.

A `fmt` failure also stops every step that compiles: they show `NOT RUN: fmt failed`, and only the tool tests
still report.

A conformance run needs .NET for the C# driver. `DOTNET_ROOT` is used when set, else the folder of the `dotnet` on
`PATH`, else `~/.dotnet`; when none holds a runtime, preland exits 42 before any step (#1570).

## Killed is not failed

A step whose child exits 137, or whose compiler was killed, or which was refused for low memory or for lack of RAM
for the test temp root, shows `KILLED`. Passing the temp root's cap is a `FAIL`.
The run exits 137 (when nothing failed or timed out) and is not a pass.

## Retries reuse passed steps

A step that passed is not run again for 24 hours while all of these are unchanged: a clean tree at the same
`HEAD`, the base ref and its commit, `preland.ps1` and `pg.ps1`, `-Full`, `-All` and the build environment: every
set variable named `PANGLOSS_*`, `PG_*`, `HC_*`, `CARGO_*`, `RUST*`, `DOTNET_*`, `NEXTEST_*` or `SCCACHE_*`, except
the few listed with their reasons in `_preland-receipt.ps1`; only a hash of the values is stored. The other tool
scripts are part of the tree. A step that ends in anything but a pass loses its saved pass, and a failed run also
loses the receipt an earlier pass left. Failed, killed, timed-out and skipped steps always run again, as does
`fmt`. Its row reads `reused: passed <time> on this tree`, and the last line names every reused step. `-Force`
reruns everything; `PANGLOSS_PRELAND_RECEIPTS=off` disables reuse.

`-KeepGoing` runs every step whatever failed before it, including the builds after a failed `clippy`, for one
run that reports every failure. A clean run takes the same steps with or without it.

## `-Full` and `-All`

`-Full` adds the queue-owned gates, path-gated on the diff from `origin/main`: `pg-cli-gates` (the FST test
set), `stats-manifest`, and conformance for `pg-cli` and the shared build inputs. `-All` runs
everything regardless. Use `-Full` when the change moves analyses or work counters, touches the FST crates, or
before a release. A light preland that passes can still fail in the queue; that is the trade.

## Step to CI map

| Preland step | CI job that runs it | Default |
|---|---|---|
| `fmt` | `lint`, `cargo fmt --all -- --check` | runs |
| `clippy` | `lint` (and FST, Windows), same features | runs |
| `source-guards` | `build + test` nextest | runs |
| `focused-tests` | `build + test` nextest, workspace-wide | changed crates and rdeps |
| `tool-tests` | Windows job, `tools/tests/run-all.ps1` (CI runs all of them) | diff touches a path a script reads: `rust/tools/`, `.github/`, root docs, crate manifests and `tests/` (`PrelandToolTestRoots`); the slow `release-*.tests.ps1` only for `release.ps1`, a release test or the harness |
| `wordmaker-parity` | `build + test` nextest (a pg-analyzer test) | analysis or pin diff |
| `conformance` | `build + test`, `run-conformance.sh` | analysis, fixture or pin diff |
| `motif-contract` | the `motif_contract` test of `FST build + test (required)`, which needs `pg-cli/foma-tools` | by default when pg-cli or pg-service changed and `pg-cli-gates` does not run (#1346) |
| `wasm-api` | `HC-only WASM JS smoke (required)`, `check-wasm-api.js` | by default when `rust/crates/pg-wasm/` or `rust/tools/check-wasm-api.js` changed (#1353) |
| `wasm-size` | `HC-only WASM JS smoke (required)`, `wasm-size-budget.sh check` | by default when the `pg-wasm` wasm32 dependency closure or wasm packaging/size-budget scripts change, not counting `.rs` test files (`pg-service/engine-test-files.txt`) (#1421) |
| `pg-cli-gates` | `FST build + test (required)`, always in merge_group | `-Full`; `conformance_fixtures_gate` also runs by default on a conformance pin or fixture diff (#796) |
| `stats-manifest` | `build + test` and FST nextest | `-Full` |

`ci-doc-gate` always runs `rust/tools/ci-doc-gate.sh`. Locally it builds in the test profile through sccache;
CI uses the dev profile. The test profile has `debug_assertions` off, so an item under `cfg(debug_assertions)`
is documented in CI only.

On a default PR, CI runs `lint`, `Linux containment`, `HC-only WASM JS smoke`, and path-filtered `Windows`, and
defers `build + test`, `FST`, and `conformance` to `merge_group` (add `[full-ci]` to the PR title or the `full-ci`
label before pushing to run `build + test` and path-filtered `FST`/`conformance` on the PR). In the merge queue,
`lint`, `build + test`, `FST`, `conformance`, `containment`, `WASM`, and path/OS-pattern-filtered `Windows` run.
The one local-only check is that `conformance` sits at the staged pin.

## Measured

Tools-only diff, load 60: light 579 s wall (fmt 11 s, clippy 169 s, source guards 224 s, tool tests 577 s in
parallel); `-Full` 2585 s (FST gates 1388 s). Observations, not a bound.

## Failures are visible (#1346)

`pg.ps1 -Mode preland` passes the inner `stile run` output through to its own output, so a redirected run holds the
failed check's `FAIL` row. The full report is also saved to `~/.cache/pangloss/preland-reports/preland-<head8>-<time>.log`
(newest 20 kept, `latest.log` the newest; `PANGLOSS_PRELAND_REPORTS=<dir>` moves it; no environment, secrets masked).
The last line of the outer process names the exit code (42 a check failed, 43 a wait timed out, 137 a step was
killed), the failed, timed-out or killed checks and that path.
