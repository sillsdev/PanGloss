#!/usr/bin/env bash
# Runs the engine-agnostic morphological-parser conformance suite (the `conformance` clone at the
# commit conformance.commit names, or the directory HC_CONFORMANCE_SUITE points at,
# sillsdev/fieldworks-parser-conformance — see docs/hermitcrab-rust-port-audit.md section 5
# and conformance/PROTOCOL.md) against this repo's own `pangloss` engine, via the C# driver the
# `machine` submodule builds (the oracle pin) in "adapter" mode (no fixture-parsing/comparison
# logic duplicated here — that's exactly
# what the driver already does, correctly, for every engine that implements the adapter contract).
#
# `pangloss batch <grammar> <words> --out <output> --morpher-settings {morpher}` speaks that exact
# contract (5-column idx/word/ms/status/signature TSV, `--start` resumption, and PROTOCOL.md
# section 8 `morpher-settings` JSON passed via `{morpher}`).
#
# Usage: rust/tools/run-conformance.sh [--include-pathological] [--skip-build] [--tree=<subdir>]
#
# `PANGLOSS_BIN=<path>` grades that `pangloss` binary instead of building a release one: the `build + test`
# job passes the dev-profile binary nextest already compiled, saving the separate release build. The driver is
# still built. `--tree=stress` grades conformance/stress (the slow-by-design trees fpc runs with
# --include-pathological in its own CI) instead of the whole suite; the nightly workflow uses both.
#
# Exit code: 0 = every attempted fixture passed OR every failure is a documented, known divergence
# (see known-conformance-divergences.txt, next to this script); 1 = at least one UNEXPECTED
# failure; 2 = a harness-level error (bad args, no fixtures found, malformed fixture metadata --
# the driver's own exit code, passed straight through).
set -euo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
conformance_dir="${HC_CONFORMANCE_SUITE:-$repo_root/conformance}"
machine_dir="$repo_root/machine"
conformance_project="$machine_dir/src/SIL.Machine.Morphology.HermitCrab.Conformance"

include_pathological=""
skip_build=""
tree=""
for arg in "$@"; do
  case "$arg" in
    --include-pathological) include_pathological="--include-pathological" ;;
    --skip-build) skip_build="1" ;;
    --tree=*) tree="${arg#--tree=}" ;;
    *)
      echo "unknown argument: $arg" >&2
      echo "usage: $0 [--include-pathological] [--skip-build] [--tree=<subdir>]" >&2
      exit 2
      ;;
  esac
done
if [ ! -f "$conformance_dir/PROTOCOL.md" ]; then
  echo "error: $conformance_dir has no conformance suite -- run 'pwsh rust/tools/conformance.ps1' first (or point HC_CONFORMANCE_SUITE at a checkout)" >&2
  exit 2
fi
# pg.ps1 does not initialize `machine`: the driver is built from its source, a full checkout.
if [ ! -f "$conformance_project/SIL.Machine.Morphology.HermitCrab.Conformance.csproj" ]; then
  echo "error: $conformance_project is missing -- run 'git submodule update --init machine' first (the driver is built from the oracle pin's source)" >&2
  exit 2
fi

fixtures_dir="$conformance_dir"
if [ -n "$tree" ]; then
  case "$tree" in
    stress) ;;
    *)
      echo "invalid --tree: $tree (expected stress; calibration/ is never run as conformance)" >&2
      exit 2
      ;;
  esac
  fixtures_dir="$conformance_dir/$tree"
  if [ ! -d "$fixtures_dir" ]; then
    echo "error: $fixtures_dir does not exist in the pinned conformance suite" >&2
    exit 2
  fi
fi

if [ "$skip_build" != "1" ]; then
  if [ -n "${PANGLOSS_BIN:-}" ]; then
    echo "[run-conformance] using PANGLOSS_BIN=$PANGLOSS_BIN (no pangloss build)" >&2
  else
    echo "[run-conformance] building pangloss (release)..." >&2
    (cd "$repo_root/rust" && cargo build --release -p pg-cli)
  fi
  echo "[run-conformance] building the conformance driver..." >&2
  dotnet build "$conformance_project" -v quiet \
    "-p:CustomAfterMicrosoftCommonTargets=$repo_root/rust/tools/conformance-driver-overrides.targets"
fi

target_dir="${CARGO_TARGET_DIR:-$repo_root/rust/target}"
case "$target_dir" in
  /*) ;;
  *) target_dir="$repo_root/rust/$target_dir" ;;
esac
pangloss_bin="${PANGLOSS_BIN:-$target_dir/release/pangloss}"
if [ ! -x "$pangloss_bin" ] && [ -x "$pangloss_bin.exe" ]; then
  pangloss_bin="$pangloss_bin.exe"
fi
if [ ! -x "$pangloss_bin" ]; then
  echo "error: pangloss binary not found at $pangloss_bin(.exe) -- build it first or drop --skip-build" >&2
  exit 2
fi

# Capabilities pangloss declares: every `requires:` value used anywhere under conformance/ is
# "phonology" or "morpher-settings" (or empty) -- phonological rewrite rules (both Iterative and
# Simultaneous) are fully ported, and `pangloss batch --morpher-settings {morpher}` applies the
# five PROTOCOL.md section 8 settings, so no fixture is skipped for a capability PanGloss has.
out="$(mktemp)"
trap 'rm -f "$out"' EXIT
set +e
dotnet run --no-build --project "$conformance_project" -- \
  --fixtures "$fixtures_dir" \
  --adapter "$pangloss_bin batch {grammar} {words} --out {output} --morpher-settings {morpher}" \
  --capabilities phonology,morpher-settings \
  $include_pathological | tee "$out"
driver_exit="${PIPESTATUS[0]}"
set -e

if [ "$driver_exit" != "0" ] && [ "$driver_exit" != "1" ]; then
  # Pass through harness errors (2) and crashes/signals (e.g. 127, 134, 137, 139, 143).
  exit "$driver_exit"
fi

known_file="$(dirname "${BASH_SOURCE[0]}")/known-conformance-divergences.txt"
python3 - "$out" "$known_file" "$driver_exit" <<'PY'
import re
import sys

out_path, known_path, driver_exit_str = sys.argv[1:4]
driver_exit = int(driver_exit_str)

ENTRY_RE = re.compile(r"^(\S+(?: \[variant [^\]]+\])?)(?:\s+(\S+))?$")
LINE_RE = re.compile(r"^\[(PASS|FAIL)\] (.+?) \(\d+ms\)(?: (.*))?$")
MISMATCH_RE = re.compile(r"^(\d+)/(\d+) word\(s\) mismatched\b")
EXPECT_CRASH_REASON = "expected crash, engine produced output"

known = {}
with open(known_path, encoding="utf-8") as f:
    for lineno, raw in enumerate(f, 1):
        line = raw.strip()
        if not line or line.startswith("#"):
            continue
        m = ENTRY_RE.match(line)
        if not m:
            print(f"[run-conformance] error: malformed entry in {known_path}:{lineno}: {line!r}", file=sys.stderr)
            sys.exit(2)
        run_id, count_tok = m.group(1), m.group(2)
        if run_id in known:
            print(f"[run-conformance] error: duplicate entry in {known_path}:{lineno}: {run_id!r}", file=sys.stderr)
            sys.exit(2)
        if count_tok is None:
            known[run_id] = None
        elif re.fullmatch(r"[1-9][0-9]*", count_tok):
            known[run_id] = int(count_tok)
        else:
            print(
                f"[run-conformance] error: expected positive integer mismatch count in {known_path}:{lineno}: {line!r}",
                file=sys.stderr,
            )
            sys.exit(2)

fails = []
passes = []
with open(out_path, encoding="utf-8", errors="replace") as f:
    for raw in f:
        line = raw.rstrip("\r\n")
        m = LINE_RE.match(line)
        if not m:
            continue
        status, run_id, reason = m.group(1), m.group(2), (m.group(3) or "").strip()
        if status == "FAIL":
            fails.append((run_id, reason))
        else:
            passes.append(run_id)

if driver_exit == 1 and not fails:
    print(f"[run-conformance] error: driver exited 1 but no [FAIL] lines were parsed from driver output", file=sys.stderr)
    sys.exit(2)

problems = []
for run_id, reason in fails:
    if run_id not in known:
        problems.append(f"  UNEXPECTED failure (not in {known_path}): {run_id} ({reason})")
        continue
    expected = known[run_id]
    if expected is None:
        if reason != EXPECT_CRASH_REASON:
            problems.append(
                f"  UNEXPECTED failure reason for uncounted/expect_crash entry {run_id}: {reason!r} "
                f"(expected {EXPECT_CRASH_REASON!r}; record mismatch count if intended)"
            )
        continue
    mm = MISMATCH_RE.match(reason)
    if not mm:
        problems.append(
            f"  UNEXPECTED failure reason for {run_id}: {reason!r} (expected {expected} word mismatch(es))"
        )
        continue
    actual = int(mm.group(1))
    if actual > expected:
        problems.append(
            f"  REGRESSION {run_id}: got {actual} word(s) mismatched, expected {expected}"
        )
    elif actual < expected:
        problems.append(
            f"  STALE COUNT {run_id}: got {actual} word(s) mismatched, expected {expected}; "
            f"tighten {known_path}"
        )

for run_id in passes:
    if run_id in known and known[run_id] is not None:
        problems.append(
            f"  STALE COUNT {run_id}: passed with 0 word(s) mismatched, expected {known[run_id]}; "
            f"remove or update {known_path}"
        )

if problems:
    print(file=sys.stderr)
    print(f"[run-conformance] conformance divergence check failed:", file=sys.stderr)
    for p in problems:
        print(p, file=sys.stderr)
    sys.exit(1)

if driver_exit == 1:
    print(file=sys.stderr)
    print("[run-conformance] every failure matches its documented known divergence -- treating as pass.", file=sys.stderr)
PY

if [ -z "$tree" ]; then
  echo "[run-conformance] checking declined rules (compare_declined.py)..." >&2
  python3 "$conformance_dir/scripts/compare_declined.py" --capabilities phonology -- "$pangloss_bin"
fi
