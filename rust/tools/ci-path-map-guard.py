#!/usr/bin/env python3
"""Validate .github/ci-path-map.yml; run in preflight (rust-ci.yml `changes`). A non-zero exit fails that job, so
every required job runs in full (a failed or cancelled `changes` fails closed).

Checks: the map parses in the accepted subset and names only known jobs; every mapped glob matches at least one
file in the repository (a stale entry that matches nothing would silently stop covering anything); no rule matches
a path the ALWAYS list reserves for run-everything; a path that is not in the map falls back to everything, and
so does a change set that mixes a mapped path with an unmapped one.

Usage: ci-path-map-guard.py [--map .github/ci-path-map.yml] [--root .]      ci-path-map-guard.py --self-test
"""
import importlib.util
import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
spec = importlib.util.spec_from_file_location("ci_preflight", os.path.join(HERE, "ci-preflight.py"))
pf = importlib.util.module_from_spec(spec)
spec.loader.exec_module(pf)


def repo_files(root):
    skip = {".git", "target", "node_modules", "conformance", "samples"}
    for base, dirs, files in os.walk(root):
        dirs[:] = [d for d in dirs if d not in skip]
        for f in files:
            yield os.path.relpath(os.path.join(base, f), root).replace(os.sep, "/")


def check(text, files):
    """Error messages for a map and the repository's file list (empty when the map is sound)."""
    try:
        rules = pf.parse_map(text)
    except ValueError as e:
        return [str(e)]
    errs = pf.validate_shape(rules)
    for r in rules:
        for g in r["paths"]:
            hit = [f for f in files if pf.matches(f, [g])]
            if not hit:
                errs.append(f"{r['id']}: {g} matches no file")
            for f in hit:
                if pf.matches(f, pf.ALWAYS):
                    errs.append(f"{r['id']}: {g} matches {f}, which always runs everything")
                    break
    probe = "__ci_path_map_probe__/unmapped.txt"
    if pf.classify([probe], rules)[0] != "all":
        errs.append("an unmapped path did not fall back to everything")
    if rules and rules[0]["paths"]:
        mapped = next((f for f in files if pf.matches(f, rules[0]["paths"])), None)
        if mapped and pf.classify([mapped, probe], rules)[0] != "all":
            errs.append("a mapped path mixed with an unmapped one did not fall back to everything")
    return errs


def self_test():
    ok = "rules:\n  - id: a\n    why: w\n    paths:\n      - rust/tools/a.ps1\n    jobs: [lint]\n"
    files = ["rust/tools/a.ps1", "rust/Cargo.lock", "rust/tools/b.ps1"]
    assert check(ok, files) == [], check(ok, files)
    assert any("matches no file" in e for e in check(ok, ["rust/tools/b.ps1"]))
    bad = ok.replace("rust/tools/a.ps1", "rust/Cargo.lock")
    assert any("always runs everything" in e for e in check(bad, files)), check(bad, files)
    assert check("nonsense\n", files), "an unparsable map must fail"
    assert check(ok.replace("[lint]", "[nope]"), files)
    print("ci-path-map-guard self-test: ok")


def main(argv):
    if argv[1:] == ["--self-test"]:
        self_test()
        return 0
    args = dict(zip(argv[1::2], argv[2::2]))
    map_path = args.get("--map", ".github/ci-path-map.yml")
    root = args.get("--root", ".")
    with open(map_path, encoding="utf-8") as f:
        errs = check(f.read(), list(repo_files(root)))
    for e in errs:
        print(f"::error::ci-path-map: {e}")
    if errs:
        return 1
    print(f"ci-path-map-guard: {map_path} ok")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
