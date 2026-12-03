#!/usr/bin/env bash
# Every test the FST feature set builds must run in the default job or the FST job (`--profile ci-fst`).
# The ci-fst profile drops the pg-cli tests the default job already runs by name pattern, so a new
# foma-tools-only pg-cli test that matches no pattern would run nowhere. This lists the three sets and
# fails, naming each such test. Run from rust/.
set -euo pipefail
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
pkgs=(-p pg-foma -p pg-foma-runtime -p pg-foma-backend -p pg-cli --features pg-cli/foma-tools)
common=(--cargo-profile pg-test-opt --locked --message-format json)
cargo nextest list "${common[@]}" >"$tmp/default.json"
cargo nextest list "${common[@]}" "${pkgs[@]}" >"$tmp/full.json"
cargo nextest list --profile ci-fst "${common[@]}" "${pkgs[@]}" >"$tmp/fst.json"
python3 -I - "$tmp" <<'PY'
import json, sys

d = sys.argv[1]

def tests(name, only_matching=False):
    out = set()
    for binary, suite in json.load(open(f"{d}/{name}.json"))["rust-suites"].items():
        for test, case in suite["testcases"].items():
            if case.get("ignored"):
                continue
            if only_matching and case["filter-match"]["status"] != "matches":
                continue
            out.add(f"{binary} {test}")
    return out

default, full, fst = tests("default"), tests("full"), tests("fst", True)
orphans = sorted(full - default - fst)
print(f"default {len(default)}, full FST feature set {len(full)}, ci-fst {len(fst)}, run in both {len((default & fst))}")
if orphans:
    print(f"::error::{len(orphans)} test(s) run in neither the default job nor the FST job; extend the ci-fst filter in rust/.config/nextest.toml:")
    for t in orphans:
        print(f"  {t}")
    sys.exit(1)
print("ok: every FST-feature test runs in the default job or the FST job")
PY
