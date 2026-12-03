#!/usr/bin/env bash
# Runs the engine-agnostic morphological-parser conformance suite (the `conformance` clone at the
# commit conformance.commit names, or the directory HC_CONFORMANCE_SUITE points at,
# sillsdev/fieldworks-parser-conformance — see docs/hermitcrab-rust-port-audit.md section 5
# and conformance/PROTOCOL.md) against this repo's own `pangloss` engine, via the C# driver the
# `machine` submodule builds (the oracle pin) in "adapter" mode (no fixture-parsing/comparison
# logic duplicated here — that's exactly
# what the driver already does, correctly, for every engine that implements the adapter contract).
#
# `pangloss batch <grammar> <words> --out <output>` already speaks that exact contract (5-column
# idx/word/ms/status/signature TSV, `--start` resumption) — nothing engine-side needed to run this.
#
# Usage: rust/tools/run-conformance.sh [--include-pathological] [--skip-build] [--engine=default|foma] [--tree=<subdir>]
#
# `PANGLOSS_BIN=<path>` grades that `pangloss` binary instead of building a release one: the `build + test`
# job passes the pg-test-opt binary nextest already compiled, saving the separate release build. The driver is
# still built. `--tree=stress` grades conformance/stress (the slow-by-design trees fpc runs with
# --include-pathological in its own CI) instead of the whole suite; the nightly workflow uses both.
#
# `--engine=foma` (P3, docs/fst-plan/foma-fst-plan.md 3b): passes `--engine=foma` through to every
# `pangloss batch` invocation the driver makes, so the SAME script runs the conformance suite against
# either the default full-search engine (the pre-existing behavior, unchanged) or the
# `pg_foma::composite::FomaAnalyzer` propose->confirm path -- run it twice (once per engine) to
# compare pass/fail sets; the gate requires them identical (zero NEW divergences on the foma run
# beyond known-conformance-divergences.txt).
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
engine="default"
for arg in "$@"; do
  case "$arg" in
    --include-pathological) include_pathological="--include-pathological" ;;
    --skip-build) skip_build="1" ;;
    --engine=*) engine="${arg#--engine=}" ;;
    --tree=*) tree="${arg#--tree=}" ;;
    *)
      echo "unknown argument: $arg" >&2
      echo "usage: $0 [--include-pathological] [--skip-build] [--engine=default|foma] [--tree=<subdir>]" >&2
      exit 2
      ;;
  esac
done
case "$engine" in
  default|foma) ;;
  *)
    echo "invalid --engine: $engine (expected default|foma)" >&2
    exit 2
    ;;
esac
engine_flag=""
if [ "$engine" = "foma" ]; then
  engine_flag="--engine=foma"
fi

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
  dotnet build "$conformance_project" -v quiet
fi

pangloss_bin="${PANGLOSS_BIN:-$repo_root/rust/target/release/pangloss}"
if [ ! -x "$pangloss_bin" ] && [ -x "$pangloss_bin.exe" ]; then
  pangloss_bin="$pangloss_bin.exe"
fi
if [ ! -x "$pangloss_bin" ]; then
  echo "error: pangloss binary not found at $pangloss_bin(.exe) -- build it first or drop --skip-build" >&2
  exit 2
fi

# Capabilities pangloss declares: every `requires:` value used anywhere under conformance/ is
# "phonology" (or empty) as of the pinned commit (see docs/hermitcrab-rust-port-audit.md section 5)
# -- phonological rewrite rules (both Iterative and Simultaneous) are fully ported, so declaring it
# means no fixture is skipped for a capability PanGloss actually has.
out="$(mktemp)"
trap 'rm -f "$out"' EXIT
set +e
echo "[run-conformance] engine=$engine" >&2
dotnet run --no-build --project "$conformance_project" -- \
  --fixtures "$fixtures_dir" \
  --adapter "$pangloss_bin batch {grammar} {words} --out {output} $engine_flag" \
  --capabilities phonology \
  $include_pathological | tee "$out"
driver_exit="${PIPESTATUS[0]}"
set -e

if [ "$driver_exit" != "1" ]; then
  # 0 (all passed) or 2 (harness error) -- nothing for the known-divergences filter to do.
  exit "$driver_exit"
fi

known_file="$(dirname "${BASH_SOURCE[0]}")/known-conformance-divergences.txt"
known_ids="$(grep -v '^\s*#' "$known_file" | grep -v '^\s*$' || true)"

failed_ids="$(sed -n 's/^\[FAIL\] \([^[:space:]]*\).*/\1/p' "$out" || true)"
unexpected=""
for id in $failed_ids; do
  if ! grep -qxF "$id" <<<"$known_ids"; then
    unexpected="$unexpected $id"
  fi
done

if [ -z "$unexpected" ]; then
  echo
  echo "[run-conformance] every failure is a documented known divergence -- treating as pass." >&2
  exit 0
else
  echo
  echo "[run-conformance] UNEXPECTED failure(s), not in $known_file:$unexpected" >&2
  exit 1
fi
