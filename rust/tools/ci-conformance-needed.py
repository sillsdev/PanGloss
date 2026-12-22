#!/usr/bin/env python3
"""Whether a pull request's changed paths can move what the conformance suite grades.

Reads changed paths on stdin, one per line, and prints `true` or `false`; the first path that decides it goes to
stderr. The suite grades the `pangloss` binary (package pg-cli) with the C# driver, so a path matters when it is
build input of that binary or an input of the suite itself. The binary's crates are computed from Cargo.lock,
the closure of pg-cli over workspace packages, so a new dependency edge widens the filter without anyone editing
a list. The lock does not separate dev from normal or optional dependencies, so the closure errs wide: sound.

A crate's tests/, examples/ and benches/ never reach the binary and do not count; its src/, build.rs, manifest
and any other file do. Everything outside the crates is judged by CONFORMANCE_INPUTS.

Usage: ci-conformance-needed.py [--lock rust/Cargo.lock] < paths      ci-conformance-needed.py --self-test
"""
import re
import sys

ROOT_PACKAGE = "pg-cli"
CRATE_DIR = "rust/crates/"
# Not a build input of the binary: test, example and bench trees of a crate.
NON_BUILD_DIRS = ("tests/", "examples/", "benches/")
# Workspace-wide build inputs, the suite pins, the script and divergence list, and CI itself.
CONFORMANCE_INPUTS = (
    "rust/Cargo.toml",
    "rust/Cargo.lock",
    "rust/rust-toolchain.toml",
    "rust-toolchain",
    "rust-toolchain.toml",
    ".cargo/",
    "rust/.cargo/",
    "machine",
    "conformance.commit",
    "conformance-staging/",
    "rust/tools/run-conformance.sh",
    "rust/tools/conformance-driver-overrides.targets",
    "rust/tools/known-conformance-divergences.txt",
    "rust/tools/ci-conformance-needed.py",
    ".github/",
    # include_str! and runtime reads from the crates' src (docs the binary embeds or checks).
    "docs/formats/",
    "docs/diagnostics/",
    "docs/grammar-facts-format.md",
    "docs/grammar-diagnostics-reference.md",
)


def lock_closure(lock_text, root=ROOT_PACKAGE):
    """Workspace package names reachable from `root` through Cargo.lock dependency lists."""
    deps = {}
    for block in lock_text.split("[[package]]"):
        name = re.search(r'^name = "([^"]+)"', block, re.M)
        if not name:
            continue
        listed = re.search(r"^dependencies = \[(.*?)^\]", block, re.M | re.S)
        names = re.findall(r'"([^" ]+)(?: [^"]*)?"', listed.group(1)) if listed else []
        deps[name.group(1)] = names
    if root not in deps:
        raise SystemExit(f"error: {root} is not in the lock file; the conformance filter cannot be computed")
    seen, todo = set(), [root]
    while todo:
        n = todo.pop()
        if n in seen:
            continue
        seen.add(n)
        todo.extend(d for d in deps.get(n, []) if d in deps)
    # Workspace members are the ones whose directory exists under rust/crates; third-party names never match.
    return seen


def decide(path, crates):
    """The reason the path matters, or None."""
    for prefix in CONFORMANCE_INPUTS:
        if path == prefix or (prefix.endswith("/") and path.startswith(prefix)):
            return f"suite or build input {prefix}"
    if path.startswith(CRATE_DIR):
        crate, _, rest = path[len(CRATE_DIR):].partition("/")
        if crate in crates and not rest.startswith(NON_BUILD_DIRS):
            return f"{crate} is in the pangloss closure"
    return None


def needed(paths, crates):
    for p in paths:
        reason = decide(p, crates)
        if reason:
            return True, f"{p}: {reason}"
    return False, "no changed path reaches the pangloss crates or the conformance inputs"


def self_test():
    lock = (
        '[[package]]\nname = "pg-cli"\ndependencies = [\n "pg-parse",\n "serde 1.0.1",\n]\n\n'
        '[[package]]\nname = "pg-parse"\ndependencies = [\n "pg-shape",\n]\n\n'
        '[[package]]\nname = "pg-shape"\n\n'
        '[[package]]\nname = "pg-wasm"\ndependencies = [\n "pg-parse",\n]\n\n'
        '[[package]]\nname = "serde"\nversion = "1.0.1"\n'
    )
    crates = lock_closure(lock)
    assert crates == {"pg-cli", "pg-parse", "pg-shape", "serde"}, crates
    cases = {
        "rust/crates/pg-shape/src/lib.rs": True,
        "rust/crates/pg-shape/Cargo.toml": True,
        "rust/crates/pg-shape/tests/a.rs": False,
        "rust/crates/pg-parse/examples/e.rs": False,
        "rust/crates/pg-wasm/src/lib.rs": False,
        "rust/tools/pg.ps1": False,
        "docs/research/x.md": False,
        "conformance.commit": True,
        "machine": True,
        "rust/Cargo.lock": True,
        ".github/workflows/rust-ci.yml": True,
        "rust/tools/run-conformance.sh": True,
    }
    for path, want in cases.items():
        got = decide(path, crates) is not None
        assert got == want, f"{path}: wanted {want}, got {got}"
    assert needed([], crates)[0] is False
    print("ci-conformance-needed self-test: ok")


def main(argv):
    if argv[1:] == ["--self-test"]:
        self_test()
        return 0
    lock = "rust/Cargo.lock"
    if argv[1:2] == ["--lock"]:
        lock = argv[2]
    with open(lock, encoding="utf-8") as f:
        crates = lock_closure(f.read())
    paths = [line.strip() for line in sys.stdin if line.strip()]
    ok, reason = needed(paths, crates)
    print(reason, file=sys.stderr)
    print("true" if ok else "false")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
