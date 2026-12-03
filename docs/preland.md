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

## `-Full` and `-All`

`-Full` adds the queue-owned gates, path-gated on the diff from `origin/main`: `pg-cli-gates` (the FST test
set), `scoreboard`, `stats-manifest`, and conformance for `pg-cli` and the shared build inputs. `-All` runs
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
| `pg-cli-gates`, `scoreboard` | `FST build + test (required)`, always in merge_group | `-Full`; `scoreboard` and `conformance_fixtures_gate` also run by default on a conformance pin or fixture diff (#796) |
| `stats-manifest` | `build + test` and FST nextest | `-Full` |

On a PR, CI path-filters its gates; in the merge queue all run. The one local-only check is that `conformance`
sits at the staged pin.

## Measured

Tools-only diff, load 60: light 579 s wall (fmt 11 s, clippy 169 s, source guards 224 s, tool tests 577 s in
parallel); `-Full` 2585 s (FST gates 1388 s). Observations, not a bound.
