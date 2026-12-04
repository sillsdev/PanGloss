#!/usr/bin/env python3
"""Apply the cascade fuzz sweeps' whole-sweep coverage floors to their split parts.

The W5, W6 and W9 fuzz sweeps run as several tests, one per seed range (`..._seeds_000_066`, ...), possibly on
different CI shards. Each part checks agreement with HC itself; the floors (every feature exercised by enough
in-bound grammars and applied words, a T2 word ran, ...) need the whole sweep, so each part prints one
`FUZZ_PART {json}` line with its counters and the floors, and this script merges the lines of a sweep and checks
them. It also fails unless the parts of every sweep are present, once each, and tile the nominal 0..250 range.

  fuzz-part-floors.py [--expect w5,w6,w9,conformance,conformance:heavy] <junit.xml or directory of them>...

`--expect group:heavy` also requires the conformance heavy part, which reports the empty range 0..0 and so is invisible to the tiling check.
Reads the `system-out` of each test case in the JUnit reports (the nextest profiles keep it for these tests).
"""
import argparse
import json
import pathlib
import sys
import xml.etree.ElementTree as ET

FULL_SEEDS = 250
MARK = "FUZZ_PART "


def parts_in(paths):
    files = []
    for p in map(pathlib.Path, paths):
        files += sorted(p.rglob("junit.xml")) if p.is_dir() else [p]
    for f in files:
        for case in ET.parse(f).getroot().iter("testcase"):
            for out in case.iter("system-out"):
                for line in (out.text or "").splitlines():
                    if line.startswith(MARK):
                        yield case.get("name"), json.loads(line[len(MARK):])


def check_group(group, parts):
    errors = []
    ranges = sorted((p["lo"], p["hi"]) for p in parts)
    nxt = 0
    for lo, hi in ranges:
        if lo != nxt:
            errors.append(f"{group}: the parts do not tile 0..{FULL_SEEDS}: {ranges}")
            break
        nxt = hi
    else:
        if nxt != FULL_SEEDS:
            errors.append(f"{group}: the parts end at {nxt}, not {FULL_SEEDS}: {ranges}")
    first = parts[0]
    for p in parts:
        if (p["full"], p["window_seeds"]) != (first["full"], first["window_seeds"]):
            errors.append(f"{group}: parts disagree on the window: {p['lo']}..{p['hi']} vs {first['lo']}..{first['hi']}")
    total = lambda key: sum(p[key] for p in parts)
    floors = first["floors"]
    t2, window = total("t2_checked"), first["window_seeds"]
    if floors["sweep"] and t2 == 0 and window >= 20:
        errors.append(f"{group}: no T2 word ran")
    if not first["full"]:
        return errors  # a sample checks agreement alone; the floors hold for the full window only
    feature = lambda name: [sum(p["per_feature"].get(name, [0, 0])[i] for p in parts) for i in (0, 1)]
    for name, (min_in, min_applied) in floors["features"].items():
        inbound, applied = feature(name)
        if inbound < min_in or applied < min_applied:
            errors.append(f"{group}: {name}: {inbound} in-bound grammars, {applied} applied words (minimum {min_in}, {min_applied})")
    for s in floors["sums"]:
        n = sum(feature(name)[0] for name in s["features"])
        if n < s["min_inbound"]:
            errors.append(f"{group}: {n} in-bound grammars with {s['features']} (minimum {s['min_inbound']})")
    for name, minimum in floors["totals"].items():
        n = sum(p["counts"].get(name, 0) for p in parts)
        if n < minimum:
            errors.append(f"{group}: {name} is {n} over all parts (minimum {minimum})")
    if floors["sweep"] and (total("inbound") == 0 or total("words_with_analysis") == 0):
        errors.append(f"{group}: no in-bound grammar or no word with an analysis")
    if floors["private_rows_min"] is not None:
        private = sum(p["private_rows"] or 0 for p in parts)
        if private < floors["private_rows_min"]:
            errors.append(f"{group}: {private} grammars had an interior rule read a closure row beyond the table (minimum {floors['private_rows_min']})")
        else:
            print(f"{group}: grammars whose interior rules read a private closure row: {private}")
    return errors


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--expect", default="", help="comma-separated sweeps that must be present")
    ap.add_argument("paths", nargs="+")
    args = ap.parse_args()
    groups = {}
    seen = set()
    errors = []
    for test, part in parts_in(args.paths):
        key = (part["group"], part["lo"], part["hi"])
        if key in seen:
            errors.append(f"{key[0]} {key[1]}..{key[2]} ({test}) reported twice")
        seen.add(key)
        groups.setdefault(part["group"], []).append(part)
    for g in filter(None, args.expect.split(",")):
        group, _, kind = g.partition(":")
        if group not in groups:
            errors.append(f"{group}: no part of the sweep reported a FUZZ_PART line")
        elif kind == "heavy" and (group, 0, 0) not in seen:
            errors.append(f"{group}: the heavy part (range 0..0) did not report; the rest parts tile without it")
        elif kind not in ("", "heavy"):
            errors.append(f"--expect {g}: unknown part kind {kind!r}")
    for group, parts in sorted(groups.items()):
        errs = check_group(group, parts)
        errors += errs
        if not errs:
            print(f"ok: {group}: {len(parts)} parts tile 0..{FULL_SEEDS}, floors {'hold' if parts[0]['full'] else 'not applicable (sample)'}")
    for e in errors:
        print(f"::error::fuzz sweep floors: {e}")
    sys.exit(1 if errors else 0)


main()
