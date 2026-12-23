#!/usr/bin/env bash
# Every test the CI test job built must have run, once, and the fuzz sweeps must reach their floors.
#   list <out-dir>             in the test job, after its build: writes all.ids, the tests of every member
#   compare <dir> <junit-dir>  in a small job given both artifacts: the one JUnit report must record exactly that
#                              list, each test once; then the fuzz sweeps' whole-sweep floors are applied to their
#                              parts (fuzz-part-floors.py)
# Run from rust/.
set -euo pipefail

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

list() {
  mkdir -p "$1"
  cargo nextest list --profile ci --workspace --locked --message-format json | ids 1 >"$1/all.ids"
}
# The built list against what the run recorded. Reads the JUnit report the run wrote, not a second listing.
compare() { # <dir with all.ids> <dir with the run's junit.xml>
  local reports ran dup missing extra n
  # A broken listing step must fail here, not read as "nothing missing": the floor is well below the real size.
  [ -f "$1/all.ids" ] || { echo "::error::coverage guard: $1/all.ids is missing"; exit 1; }
  n="$(wc -l <"$1/all.ids")"
  [ "$n" -ge 4000 ] || { echo "::error::coverage guard: $1/all.ids has $n lines, fewer than the floor of 4000; the listing step is broken"; exit 1; }
  mapfile -t reports < <(find "$2" -name junit.xml | sort)
  [ "${#reports[@]}" -eq 1 ] || { echo "::error::coverage guard: expected one JUnit report under $2, found ${#reports[@]}"; exit 1; }
  ran="$(python3 -I -c '
import sys
import xml.etree.ElementTree as ET
for f in sys.argv[1:]:
    for c in ET.parse(f).getroot().iter("testcase"):
        print(c.get("classname") + " " + c.get("name"))' "${reports[@]}" | sort)"
  dup="$(uniq -d <<<"$ran")"
  missing="$(comm -23 <(sort "$1/all.ids") <(sort -u <<<"$ran"))"
  extra="$(comm -13 <(sort "$1/all.ids") <(sort -u <<<"$ran"))"
  echo "built list $(wc -l <"$1/all.ids"), run $(wc -l <<<"$ran")"
  if [ -n "$dup" ] || [ -n "$missing" ] || [ -n "$extra" ]; then
    [ -z "$dup" ] || { echo "::error::tests that ran more than once:"; sed 's/^/  /' <<<"$dup"; }
    [ -z "$missing" ] || { echo "::error::tests in the built list that did not run:"; sed 's/^/  /' <<<"$missing"; }
    [ -z "$extra" ] || { echo "::error::tests that ran but are not in the built list:"; sed 's/^/  /' <<<"$extra"; }
    exit 1
  fi
  echo "ok: every built test ran once"
  # The W5/W6/W9 fuzz sweeps run as several tests; their whole-sweep floors are read from the whole run's report.
  python3 -I "$(dirname "${BASH_SOURCE[0]}")/fuzz-part-floors.py" --expect w5,w6,w9,conformance "$2"
}

case "${1:-}" in
  list) list "${2:?out dir}" ;;
  compare) compare "${2:?dir}" "${3:?junit dir}" ;;
  *) echo "usage: $0 list <dir> | compare <dir> <junit-dir>" >&2; exit 2 ;;
esac
