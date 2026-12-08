#!/usr/bin/env bash
# Every test the cascade/screen feature set builds must run in the default job or the FST job (`--profile ci-fst`).
# The ci-fst profile drops the pg-cli tests the default job already runs by name pattern, so a new
# foma-tools-only pg-cli test that matches no pattern would run nowhere. The guard fails and names each such test.
# The quarantined proposer (`old-fst`, ADR 0019) is not in this feature set; the guard also fails if one of its test
# binaries shows up, which would mean CI started compiling it again.
# Listing needs only compiled test binaries, so CI lists inside the jobs that already built them:
#   default-ids <out-dir>   in the build + test job: writes default.ids
#   fst-ids <out-dir>       in the FST build job: writes full.ids (all FST-feature tests) and fst.ids (the ci-fst set);
#                           with FST_ARCHIVE=<nextest archive> it lists from the archive instead of the build tree
#   compare <dir> [junit-dir]
#                           in a small job given both artifacts in <dir>: fails on any test in neither.
#                           With FST_SHARDS=<n> and the shards' JUnit reports under <junit-dir>, it also fails unless
#                           exactly n reports exist and the tests they record as run are exactly the ci-fst list,
#                           each once: a shard that ran nothing, a duplicate, or a test no shard ran is a failure;
#                           it then applies the fuzz sweeps' whole-sweep coverage floors to their parts (fuzz-part-floors.py)
#   all                     all three in order (a local run builds both feature sets)
# Run from rust/.
set -euo pipefail
pkgs=(-p pg-foma -p pg-foma-runtime -p pg-foma-backend -p pg-cascade-gates -p pg-cli -p pg-service -p pg-ffi -p pg-wasm --features pg-cli/foma-tools,pg-ffi/screen,pg-wasm/screen)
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
  for spec in default:1000 full:1000 fst:400; do
    f="${spec%%:*}"; floor="${spec##*:}"
    [ -f "$1/$f.ids" ] || { echo "::error::coverage guard: $1/$f.ids is missing"; exit 1; }
    n="$(wc -l <"$1/$f.ids")"
    [ "$n" -ge "$floor" ] || { echo "::error::coverage guard: $1/$f.ids has $n lines, fewer than the floor of $floor; the listing step is broken"; exit 1; }
  done
  quarantined="$(grep -E '^(pg-foma::foma|pg-foma::process_global|pg-foma-backend::typology_speedup|pg-cli::recipe_optimize_timeout|pg-foma-backend::example/predict_census) ' "$1/full.ids" || true)"
  if [ -n "$quarantined" ]; then
    echo "::error::the cascade/screen feature set contains $(echo "$quarantined" | wc -l) test(s) of the quarantined proposer (the old-fst feature must stay off):"
    echo "$quarantined" | head -20 | sed 's/^/  /'
    exit 1
  fi
  orphans="$(sort "$1/full.ids" | comm -23 - <(sort "$1/default.ids") | comm -23 - <(sort "$1/fst.ids"))"
  echo "default $(wc -l <"$1/default.ids"), full FST feature set $(wc -l <"$1/full.ids"), ci-fst $(wc -l <"$1/fst.ids")"
  if [ -n "$orphans" ]; then
    echo "::error::$(echo "$orphans" | wc -l) test(s) run in neither the default job nor the FST job; extend the ci-fst filter in rust/.config/nextest.toml:"
    echo "$orphans" | sed 's/^/  /'
    exit 1
  fi
  echo "ok: every cascade/screen test runs in the default job or the FST job"
  if [ -n "${FST_SHARDS:-}" ]; then shards_ran "$1" "${2:?junit dir (FST_SHARDS is set)}"; fi
}
# The ci-fst list against what the shards recorded as run. Reads the JUnit reports the shards wrote, not a second
# listing, so a partition that dropped or doubled a test shows up here whatever the partition scheme is.
shards_ran() { # <dir with fst.ids> <dir with one junit.xml per shard>
  local reports ran dup missing extra
  mapfile -t reports < <(find "$2" -name junit.xml | sort)
  [ "${#reports[@]}" -eq "$FST_SHARDS" ] || { echo "::error::coverage guard: expected $FST_SHARDS shard JUnit reports under $2, found ${#reports[@]}"; exit 1; }
  ran="$(python3 -I -c '
import sys
import xml.etree.ElementTree as ET
for f in sys.argv[1:]:
    for c in ET.parse(f).getroot().iter("testcase"):
        print(c.get("classname") + " " + c.get("name"))' "${reports[@]}" | sort)"
  dup="$(uniq -d <<<"$ran")"
  missing="$(comm -23 <(sort "$1/fst.ids") <(sort -u <<<"$ran"))"
  extra="$(comm -13 <(sort "$1/fst.ids") <(sort -u <<<"$ran"))"
  echo "ci-fst list $(wc -l <"$1/fst.ids"), run by the $FST_SHARDS shards $(wc -l <<<"$ran")"
  if [ -n "$dup" ] || [ -n "$missing" ] || [ -n "$extra" ]; then
    [ -z "$dup" ] || { echo "::error::tests that ran in more than one shard:"; sed 's/^/  /' <<<"$dup"; }
    [ -z "$missing" ] || { echo "::error::tests in the ci-fst list that no shard ran:"; sed 's/^/  /' <<<"$missing"; }
    [ -z "$extra" ] || { echo "::error::tests a shard ran that are not in the ci-fst list:"; sed 's/^/  /' <<<"$extra"; }
    exit 1
  fi
  echo "ok: every ci-fst test ran in exactly one of the $FST_SHARDS shards"
  # The W5/W6/W9 fuzz sweeps run as several tests; their whole-sweep floors can only be read from all the shards' reports.
  python3 -I "$(dirname "${BASH_SOURCE[0]}")/fuzz-part-floors.py" --expect w5,w6,w9,conformance,conformance:heavy "$2"
}

case "${1:-all}" in
  default-ids) default_ids "${2:?out dir}" ;;
  fst-ids) fst_ids "${2:?out dir}" ;;
  compare) compare "${2:?dir}" "${3:-}" ;;
  all) d="$(mktemp -d)"; trap 'rm -rf "$d"' EXIT; default_ids "$d"; fst_ids "$d"; compare "$d" ;;
  *) echo "usage: $0 default-ids|fst-ids <dir> | compare <dir> [junit-dir] | all" >&2; exit 2 ;;
esac
