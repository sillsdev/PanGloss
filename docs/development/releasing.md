# Releasing PanGloss

Releases use numeric `vX.Y.Z` tags. Prereleases are unsupported.

## Cut a version

A release is two steps and a PR; nothing commits to local `main`. Release notes are fragments:
each pull request adds one file under `changes/unreleased/` (see its README) and does not edit
`CHANGELOG.md`.

For an end-to-end single-command wrapper around `release.ps1` (prepare, mark PR ready and enqueue
auto-merge, wait for merge, tag and push, watch `release.yml`, and clean up the worktree), use
`rust/tools/publish-release.ps1` (`pwsh -NoProfile -File rust/tools/publish-release.ps1 -Version X.Y.Z -Phase All`,
or individual `-Phase` values `Prepare`, `Enqueue`, `Tag`, `Watch`, `Cleanup` with optional `-DryRun`).

1. Prepare. From a clean worktree on any branch:

   ```powershell
   pwsh -NoProfile -File rust/tools/release.ps1 -Prepare -Version 0.10.0
   ```

   The script fetches `origin/main` and creates `release/v0.10.0` from it (your HEAD need not be
   `main`). It checks the working tree, the version, and that no `v0.10.0` tag or release branch
   exists. It writes `## 0.10.0` followed by `Released <today>.`: a legacy `## Unreleased` section is
   renamed to it, and the fragments in `changes/unreleased/` are appended in file-name order and
   deleted (an existing `## 0.10.0` section is kept as is and fragments stay; with no fragments, no
   `## Unreleased` and no `## 0.10.0` it refuses). It stamps
   `[workspace.package].version` and `packages/client/package.json`'s `version`, refreshes `Cargo.lock` offline through managed
   `pg.ps1 -Mode lock-refresh`, verifies that only local workspace-member version lines changed, runs
   the locked `pg.ps1 -Mode check`, commits `release: v0.10.0`, pushes the branch, and opens the PR
   with `gh pr create`. `-NoPush` stops after the local commit; `-DryRun` runs the preflight only.

   Before it commits, Prepare runs the lane-corpus sample check when a lane config exists: the last
   release (downloaded from GitHub into `~/.cache/pangloss/release-bin/`, keeps the last 5 releases) and the new build
   (`pg.ps1 -Mode build -Package pg-cli`) parse a fixed sample of about 500 words per lane grammar, and
   `rust/tools/release-corpus-check.ps1` compares readings with `parse_compare.py`, the compare
   `sweep.ps1` uses. A word that loses or gains a reading fails the step (exit 36) unless
   `-DeclaredDifferences <file>` lists it (`lane<TAB>word` lines). A fragment with `semantics: true`
   front matter (`changes/unreleased/README.md`) is listed under "Parse results may change", after
   any `breaking: true` fragments, which lead under "Breaking and format changes". The check reads `$PANGLOSS_RELEASE_CORPUS`, else
   `~/.config/pangloss/release-corpus.toml`; with neither it prints `skipped: no lane config` and
   continues (CI, other machines), so the lead who tags runs it. Config format and options are in the
   header of `rust/tools/release-corpus-check.ps1`. Run it alone with `-DryRun` to list the lanes.

   Data rules (owner licensing rule, binding):
   - Lane data is private and never enters the repo, CI, a fixture or a PR. Public lanes (tam, swh,
     sme) print their differing words; every other lane prints counts only.
   - etu is read only in place under `/home/johnm/work/sw-lanes/etu-20261207`. No etu word or grammar
     is copied anywhere else, and its sample list is not written outside that directory: give the
     etu lane a `work_dir` there (the sample and run files live in it, run files are deleted after).
   - sme uses only the corpus that grammars-rig `tools/coverage-lanes.json` names for sme. The three
     restricted sme corpora stay out entirely.
   - The sample is chosen once (seeded) and kept in the config's directory; sme's includes the
     compound repro words and the #888 loss list (only words present in the allowed corpus).

2. Squash-merge the PR after Rust CI is green.

3. Tag. After the merge, from any checkout:

   ```powershell
   pwsh -NoProfile -File rust/tools/release.ps1 -Tag -Version 0.10.0 -Push
   ```

   The script fetches `origin/main`, requires its tip to carry workspace version 0.10.0, and tags
   the release commit: the oldest first-parent commit in the run that carries that version, which is
   the squash commit of the release PR even if other PRs merged after it. It requires the
   `## 0.10.0` section at that commit, refuses an existing tag, creates the annotated `v0.10.0`
   there without checking anything out, and pushes it with `-Push`. Without `-Push` it prints
   `git push origin v0.10.0` instead. `-DryRun` previews the tag.

Exit codes: 30 dirty tree, 31 origin/main or release-branch problem, 32 managed check failed, 33
version or changelog refusal, 34 existing tag, 35 push or PR failure, 36 lane-corpus check failed.

If `-Prepare` fails after it created `release/vX.Y.Z` (exit 32 or 33), the tree may be dirty on that branch.
Restore it, switch back (`git switch -`), and delete the local branch (`git branch -D release/vX.Y.Z`) before re-running.

The merge queue runs Rust CI on the commit that lands on `main` (there is no separate run on the push). The tag push
starts `.github/workflows/release.yml`, which requires that run to be green (a `merge_group` run, or a `push` run for a commit
that bypassed the queue) and polls only while it is still going. Release does not re-run lint, build + test or FST on that commit. Before building, release preflight confirms the tag commit is reachable
from `origin/main`, the tag is annotated and matches the workspace version and `packages/client/package.json`, `Cargo.lock` passes
locked metadata validation, and the changelog has the version section. The workflow then runs
`rust-gates.yml` with release gates only (version, WordMaker parity and conformance), builds and smoke-checks six platform binaries (each runs `--version` and a tiny parse of a committed grammar) and the browser bundle, checks the release files and their values, and publishes a GitHub release on the existing tag. The release has these files alongside `THIRD_PARTY_NOTICES.md`, `pangloss-service.schema.json` (from `docs/formats/pangloss-service.schema.json`), and `pangloss-service-types.d.ts` (from `packages/service-types/index.d.ts`):

| File | Target | GitHub-hosted runner |
|---|---|---|
| `pangloss-win-x64.exe` | `x86_64-pc-windows-msvc` | `windows-latest` |
| `pangloss-linux-x64` | `x86_64-unknown-linux-gnu` | `ubuntu-22.04` |
| `pangloss-linux-arm64` | `aarch64-unknown-linux-gnu` | `ubuntu-22.04-arm` |
| `pangloss-osx-arm64` | `aarch64-apple-darwin` | `macos-15` |
| `pangloss-osx-x64` | `x86_64-apple-darwin` | `macos-15` (cross-compiled, Rosetta 2) |
| `pangloss-win-arm64.exe` | `aarch64-pc-windows-msvc` | `windows-11-arm` (native) |
| `pangloss-wasm-web.tar.gz` | `wasm32-unknown-unknown` | `ubuntu-24.04` |
| `pangloss-client.tgz` | `@pangloss/client` (Node/Web) | `ubuntu-24.04` |

These are the 64-bit Windows, Linux (glibc) and macOS platforms; Alpine and 32-bit Arm are not published. No `.sha256` files are published: GitHub shows a SHA-256
digest for every release asset (`gh release view <tag> --json assets`). Inside the run, each build job sends a `.sha256` beside its
binary and `publish` checks it, then drops it.

`pangloss-wasm-web.tar.gz` holds the `web` ES module package of `pg-wasm` (a `web/` folder), built with the `pack-gzip`
feature so it reads compressed packs. Rust CI builds, smoke-tests and size-budgets the default-feature package, not this one,
see [wasm size budget](wasm-size-budget.md).

Downloads are not executable and the macOS files are unsigned: run `chmod +x`, and on macOS
`xattr -d com.apple.quarantine <file>` after a browser download. `macos-smoke.yml` builds both macOS targets once per night (when `main`
moved in the last day) and on manual `workflow_dispatch` — never on PRs, pushes, or the merge queue, because macOS runners cost money. The release needs every leg: one failed or unavailable runner (for example, `macos-smoke.yml` still uses the `macos-15-intel` image, which is due to be retired) fails `build` and blocks `publish`; retry the failed job, or re-run the workflow, and publish resumes safely. Run an
`assets_only` rehearsal on a branch before tagging a change to platform-specific code. All runners are free for this public repository; the arm64 Linux
runner keeps the glibc 2.35 baseline of the x64 one. CI never commits to `main` or creates or moves a tag.

Rust CI's shared gates include explicit FST tests and doctests for `pg-foma`, `pg-cascade-gates`,
and `pg-cli`'s screen tests, in addition to the default-member suite (`pg-foma-runtime` was
retired; see [ADR 0026](../adr/0026-cascade-runtime-compiler-seam.md)).
The FST job exercises the scoreboard, faithfulness, capability and seam regression gates.

The GitHub release body includes the authored changelog section, the coverage that passed, and the
statement that gitignored real-language corpora are excluded from release gates. Tag annotations
identify the version; they do not claim which checks passed.

## Rehearse a release

Use Actions → Release → Run workflow with an explicit `ref` and `version`. The ref must resolve to a
commit on `origin/main`, its workspace version and changelog must match the requested version, and
it must pass the same preflight, gates and platform builds. A rehearsal verifies every release file but never publishes a GitHub release.

To try a workflow or build change on an unmerged branch, tick `assets_only` (and give the branch as `ref` and the
current version): the run skips the gates, the Windows gate and the origin/main ancestry check, and builds, smoke-tests and
inventories every asset. It still never publishes, and a tag push ignores the input.

A ref older than the browser bundle has no wasm release support. Without `rust/tools/wasm-package.sh` the run fails at
`build-wasm`; with a copy of that script that ignores `PG_WASM_FEATURES`, `build-wasm` passes but the bundle lacks
`pack-gzip`, so do not take the bundle from such a run.

## Third-party notices

`THIRD_PARTY_NOTICES.md` (repository root) lists every crate that links into the shipped binaries
with its licence text, and carries the MPL-2.0 source notice for Spellbook. The release publishes it
beside the executables. After a dependency change, regenerate it with
`pwsh rust/tools/third-party-notices.ps1` (run `cargo fetch --locked` in `rust/` first); the lint
gate runs `-Mode Check` and fails on a stale file.
