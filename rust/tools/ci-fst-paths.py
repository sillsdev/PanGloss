#!/usr/bin/env python3
"""Print the crate directories whose change can alter an FST-job test, one per line.

The FST job (`rust-gates.yml`, `-p pg-foma -p pg-foma-runtime -p pg-foma-backend -p pg-cascade-gates -p pg-cli`) tests those
five crates, and a test of one of them can fail because of any crate it depends on. This prints the
five roots plus their transitive workspace dependencies (normal, dev, build and target-specific), as
repo-relative `rust/crates/<name>/` prefixes, read from the Cargo manifests. `rust-ci.yml`'s `changes`
job matches pull-request paths against them, so a crate added to the closure joins the filter without
anyone editing a list. Reads manifests only: no cargo, no network.

Usage: python3 -I rust/tools/ci-fst-paths.py   (run from the repository root)
"""
import sys
import tomllib
from pathlib import Path

ROOTS = ("pg-foma", "pg-foma-runtime", "pg-foma-backend", "pg-cascade-gates", "pg-cli")
SECTIONS = ("dependencies", "dev-dependencies", "build-dependencies")


def dependency_tables(manifest):
    for name in SECTIONS:
        yield manifest.get(name, {})
    for target in manifest.get("target", {}).values():
        for name in SECTIONS:
            yield target.get(name, {})


def closure(repo):
    rust = repo / "rust"
    members = {}
    for entry in tomllib.loads((rust / "Cargo.toml").read_text(encoding="utf-8"))["workspace"]["members"]:
        manifest = tomllib.loads((rust / entry / "Cargo.toml").read_text(encoding="utf-8"))
        members[manifest["package"]["name"]] = (entry, manifest)
    missing = [r for r in ROOTS if r not in members]
    if missing:
        sys.exit(f"ci-fst-paths: root crate(s) not in the workspace: {', '.join(missing)}")
    seen, todo = set(), list(ROOTS)
    while todo:
        name = todo.pop()
        if name in seen:
            continue
        seen.add(name)
        for table in dependency_tables(members[name][1]):
            for dep, spec in table.items():
                # `pkg = { package = "real-name" }` renames; a workspace crate is named by its package.
                real = spec.get("package", dep) if isinstance(spec, dict) else dep
                if real in members:
                    todo.append(real)
    return sorted(f"rust/{members[n][0]}/" for n in seen)


if __name__ == "__main__":
    print("\n".join(closure(Path(__file__).resolve().parents[2])))
