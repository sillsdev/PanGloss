#!/usr/bin/env bash
# Every test the FST feature set builds must run in the default job or the FST job (`--profile ci-fst`).
# The ci-fst profile drops the pg-cli tests the default job already runs by name pattern, so a new
# foma-tools-only pg-cli test that matches no pattern would run nowhere. The guard fails and names each such test.
# Listing needs only compiled test binaries, so CI lists inside the jobs that already built them:
#   default-ids <out-dir>   in the build + test job: writes default.ids
#   fst-ids <out-dir>       in the FST build job: writes full.ids (all FST-feature tests) and fst.ids (the ci-fst set);
#                           with FST_ARCHIVE=<nextest archive> it lists from the archive instead of the build tree
#   compare <dir>           in a small job given both artifacts in <dir>: fails on any test in neither
#   all                     all three in order (a local run builds both feature sets)
# Run from rust/.
set -euo pipefail
pkgs=(-p pg-foma -p pg-foma-runtime -p pg-foma-backend -p pg-cli --features pg-cli/foma-tools)
common=(--cargo-profile pg-test-opt --locked --message-format json)

ids() { # <only matching: 0|1> reads nextest list JSON on stdin, prints "binary test" lines
  python3 -I -c '
import json, sys
only = sys.argv[1] == "1"
out = set()
for binary, suite in json.load(sys.stdin)["rust-suites"].items():
    for test, case in suite["testcases"].items():
        if case.get("ignored") or (only and case["filter-match"]["status"] != "matches"):
            continue
        out.add(f"{binary} {test}")
print("\n".join(sorted(out)))' "$1"
}

default_ids() { mkdir -p "$1"; cargo nextest list "${common[@]}" | ids 0 >"$1/default.ids"; }
fst_ids() {
  mkdir -p "$1"
  local src=("${common[@]}" "${pkgs[@]}")
  if [ -n "${FST_ARCHIVE:-}" ]; then src=(--archive-file "$FST_ARCHIVE" --workspace-remap . --message-format json); fi
  cargo nextest list "${src[@]}" | ids 0 >"$1/full.ids"
  cargo nextest list --profile ci-fst "${src[@]}" | ids 1 >"$1/fst.ids"
}
compare() {
  # A broken listing step must fail here, not read as "0 orphans": each list has a floor well below its real size.
  for spec in default:1000 full:1000 fst:500; do
    f="${spec%%:*}"; floor="${spec##*:}"
    [ -f "$1/$f.ids" ] || { echo "::error::coverage guard: $1/$f.ids is missing"; exit 1; }
    n="$(wc -l <"$1/$f.ids")"
    [ "$n" -ge "$floor" ] || { echo "::error::coverage guard: $1/$f.ids has $n lines, fewer than the floor of $floor; the listing step is broken"; exit 1; }
  done
  orphans="$(sort "$1/full.ids" | comm -23 - <(sort "$1/default.ids") | comm -23 - <(sort "$1/fst.ids"))"
  echo "default $(wc -l <"$1/default.ids"), full FST feature set $(wc -l <"$1/full.ids"), ci-fst $(wc -l <"$1/fst.ids")"
  if [ -n "$orphans" ]; then
    echo "::error::$(echo "$orphans" | wc -l) test(s) run in neither the default job nor the FST job; extend the ci-fst filter in rust/.config/nextest.toml:"
    echo "$orphans" | sed 's/^/  /'
    exit 1
  fi
  echo "ok: every FST-feature test runs in the default job or the FST job"
}

case "${1:-all}" in
  default-ids) default_ids "${2:?out dir}" ;;
  fst-ids) fst_ids "${2:?out dir}" ;;
  compare) compare "${2:?dir}" ;;
  all) d="$(mktemp -d)"; trap 'rm -rf "$d"' EXIT; default_ids "$d"; fst_ids "$d"; compare "$d" ;;
  *) echo "usage: $0 default-ids|fst-ids <dir> | compare <dir> | all" >&2; exit 2 ;;
esac
