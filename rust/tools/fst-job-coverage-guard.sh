#!/usr/bin/env bash
# Every test the cascade/screen feature set builds must run in the default job or the FST job (`--profile ci-fst`).
# The ci-fst profile drops the pg-cli tests the default job already runs by name pattern, so a new
# foma-tools-only pg-cli test that matches no pattern would run nowhere. The guard fails and names each such test.
# Listing needs only compiled test binaries, so CI lists inside the jobs that already built them:
#   default-ids <out-dir>   in the build + test job: writes default.ids
#   fst-ids <out-dir>       in the FST job: writes full.ids (all FST-feature tests) and fst.ids (the ci-fst set)
#   compare <dir> [junit-dir]
#                           in a small job given both artifacts in <dir>: fails on any test in neither.
#                           With the FST run's JUnit report under <junit-dir>, it also fails unless that one report
#                           records exactly the ci-fst list, each test once, and then applies the fuzz sweeps'
#                           whole-sweep coverage floors to their parts (fuzz-part-floors.py)
#   all                     all three in order (a local run builds both feature sets)
# Run from rust/.
set -euo pipefail
pkgs=(-p pg-foma -p pg-cascade-gates -p pg-cli -p pg-service -p pg-ffi -p pg-wasm --features pg-cli/foma-tools,pg-ffi/screen,pg-wasm/screen)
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

default_ids() {
  mkdir -p "$1"
  cargo nextest list "${common[@]}" | ids 0 >"$1/default.ids"
}
fst_ids() {
  mkdir -p "$1"
  local src=("${common[@]}" "${pkgs[@]}")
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
  orphans="$(sort "$1/full.ids" | comm -23 - <(sort "$1/default.ids") | comm -23 - <(sort "$1/fst.ids"))"
  echo "default $(wc -l <"$1/default.ids"), full FST feature set $(wc -l <"$1/full.ids"), ci-fst $(wc -l <"$1/fst.ids")"
  if [ -n "$orphans" ]; then
    echo "::error::$(echo "$orphans" | wc -l) test(s) run in neither the default job nor the FST job; extend the ci-fst filter in rust/.config/nextest.toml:"
    echo "$orphans" | sed 's/^/  /'
    exit 1
  fi
  echo "ok: every cascade/screen test runs in the default job or the FST job"
  if [ -n "${2:-}" ]; then fst_ran "$1" "$2"; fi
}
# The ci-fst list against what the run recorded. Reads the JUnit report the run wrote, not a second listing.
fst_ran() { # <dir with fst.ids> <dir with the run's junit.xml>
  local reports ran dup missing extra
  mapfile -t reports < <(find "$2" -name junit.xml | sort)
  [ "${#reports[@]}" -eq 1 ] || { echo "::error::coverage guard: expected one JUnit report under $2, found ${#reports[@]}"; exit 1; }
  ran="$(python3 -I -c '
import sys
import xml.etree.ElementTree as ET
for f in sys.argv[1:]:
    for c in ET.parse(f).getroot().iter("testcase"):
        print(c.get("classname") + " " + c.get("name"))' "${reports[@]}" | sort)"
  dup="$(uniq -d <<<"$ran")"
  missing="$(comm -23 <(sort "$1/fst.ids") <(sort -u <<<"$ran"))"
  extra="$(comm -13 <(sort "$1/fst.ids") <(sort -u <<<"$ran"))"
  echo "ci-fst list $(wc -l <"$1/fst.ids"), run $(wc -l <<<"$ran")"
  if [ -n "$dup" ] || [ -n "$missing" ] || [ -n "$extra" ]; then
    [ -z "$dup" ] || { echo "::error::tests that ran more than once:"; sed 's/^/  /' <<<"$dup"; }
    [ -z "$missing" ] || { echo "::error::tests in the ci-fst list that did not run:"; sed 's/^/  /' <<<"$missing"; }
    [ -z "$extra" ] || { echo "::error::tests that ran but are not in the ci-fst list:"; sed 's/^/  /' <<<"$extra"; }
    exit 1
  fi
  echo "ok: every ci-fst test ran once"
  # The W5/W6/W9 fuzz sweeps run as several tests; their whole-sweep floors are read from the whole run's report.
  python3 -I "$(dirname "${BASH_SOURCE[0]}")/fuzz-part-floors.py" --expect w5,w6,w9,conformance "$2"
}

case "${1:-all}" in
  default-ids) default_ids "${2:?out dir}" ;;
  fst-ids) fst_ids "${2:?out dir}" ;;
  compare) compare "${2:?dir}" "${3:-}" ;;
  all) d="$(mktemp -d)"; trap 'rm -rf "$d"' EXIT; default_ids "$d"; fst_ids "$d"; compare "$d" ;;
  *) echo "usage: $0 default-ids|fst-ids <dir> | compare <dir> [junit-dir] | all" >&2; exit 2 ;;
esac
