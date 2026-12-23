#!/usr/bin/env python3
"""CI preflight: which jobs a change set needs, and the rule behind every skip.

Reads changed paths on stdin, one per line, as `<status><TAB><path>` (status as the GitHub files API gives it:
added, modified, removed, renamed ...) or a bare path (taken as modified), and prints `key=value` lines on stdout (for $GITHUB_OUTPUT) and one
human line per skipped job on stderr: `skipped: <job> (<rule>); matched paths: ...`.

Three scopes, decided per changed path:
  always   a path no skip may cover (manifests, lock, toolchain, nextest config, crates, conformance pins, the
           workflows that define the jobs, this script and the map). Any one of them runs everything.
  docs     inert prose: nothing the build or any test reads (rule `docs-only`). Only an ADDED or MODIFIED file
           counts: tests and lints read whether a doc exists (agent_docs_resolve_gate, comment hygiene
           `docs-link-broken`), so a removed or renamed doc, or the old name of a rename, runs everything.
  mapped   a path declared in .github/ci-path-map.yml with the jobs that exercise it (rule = the map rule id).
  (none)   any other path. An unmapped path runs everything: a new path is never silently dropped.
A change set of docs and mapped paths runs the union of the mapped jobs; docs alone runs none; anything else runs
everything (`scope=all`, and the caller applies its own finer filters, which only ever narrow a PR run).

Jobs: lint, test, fst, conformance, containment, wasm, windows. `conformance` is a step of `test`.

Usage: ci-preflight.py [--map .github/ci-path-map.yml] < paths      ci-preflight.py --self-test
The map is parsed here, not with PyYAML, so the runner needs nothing installed; only the subset shown in the map's
own header is accepted and any other line is an error (the caller then runs everything).
"""
import contextlib
import io
import os
import re
import sys
import tempfile

JOBS = ("lint", "test", "fst", "conformance", "containment", "wasm", "windows")

# A match here runs everything, whatever the map says.
ALWAYS = (
    "rust/Cargo.toml",
    "rust/Cargo.lock",
    "rust/rust-toolchain.toml",
    "rust-toolchain",
    "rust-toolchain.toml",
    "rust/.config/**",
    "rust/.cargo/**",
    ".cargo/**",
    "rust/crates/**",
    "CHANGELOG.md",
    "conformance.commit",
    "conformance-staging/**",
    "machine",
    "samples/**",
    ".github/ci-path-map.yml",
    ".github/actions/**",
    ".github/workflows/rust-ci.yml",
    ".github/workflows/rust-gates.yml",
    ".github/workflows/windows-gates.yml",
    "rust/tools/ci-*.py",
)

# Prose a test or a lint reads is code. docs-only is every other *.md, docs/media, changes/ and LICENSE*.
# (The schemas under docs/ are .json, so they never match *.md.)
READ_BY_TESTS = (
    "CLAUDE.md",
    "AGENTS.md",
    "THIRD_PARTY_NOTICES.md",
    ".claude/**",
    "docs/divergences/**",
    "docs/diagnostics/**",
    "docs/fst-plan/**",
    "docs/research/subrecipes/**",
    "docs/formats/**",
    "docs/research/optimization/README.md",  # ledger-check.tests.ps1 reads it
    "docs/grammar-facts-format.md",
    "docs/grammar-diagnostics-reference.md",
    "rust/**",
)
DOCS_ONLY = ("**/*.md", "*.md", "docs/media/**", "changes/**", "LICENSE*")


def glob_re(pattern):
    """`*` stays inside a path segment, `**` crosses them, `?` is one non-slash character."""
    out, i = [], 0
    while i < len(pattern):
        c = pattern[i]
        if pattern.startswith("**/", i):
            out.append("(?:.*/)?")
            i += 3
        elif pattern.startswith("**", i):
            out.append(".*")
            i += 2
        elif c == "*":
            out.append("[^/]*")
            i += 1
        elif c == "?":
            out.append("[^/]")
            i += 1
        else:
            out.append(re.escape(c))
            i += 1
    return re.compile("^" + "".join(out) + "$")


def matches(path, patterns):
    return any(glob_re(p).match(path) for p in patterns)


def is_docs_only(path):
    return matches(path, DOCS_ONLY) and not matches(path, READ_BY_TESTS)


def parse_map(text):
    """The map's rules as [{id, why, paths, jobs}]. Raises ValueError on anything outside the accepted subset."""
    rules, cur, key = [], None, None
    for n, raw in enumerate(text.splitlines(), 1):
        line = raw.split(" #")[0].rstrip() if not raw.lstrip().startswith("#") else ""
        if not line.strip():
            continue
        where = f"line {n}: {raw.strip()!r}"
        if line == "rules:":
            continue
        m = re.match(r"^  - id: ([a-z0-9-]+)$", line)
        if m:
            cur = {"id": m.group(1), "why": "", "paths": [], "jobs": None}
            rules.append(cur)
            key = None
            continue
        if cur is None:
            raise ValueError(f"{where}: expected `rules:` then `  - id: <name>`")
        m = re.match(r"^    why: (.+)$", line)
        if m:
            cur["why"] = m.group(1).strip().strip('"')
            key = None
            continue
        if line == "    paths:":
            key = "paths"
            continue
        m = re.match(r"^    jobs: \[([a-z, ]*)\]$", line)
        if m:
            cur["jobs"] = [j.strip() for j in m.group(1).split(",") if j.strip()]
            key = None
            continue
        m = re.match(r"^      - ([^\s#]+)$", line)
        if m and key == "paths":
            cur["paths"].append(m.group(1))
            continue
        raise ValueError(f"{where}: not in the accepted subset")
    return rules


def validate_shape(rules):
    """Shape errors that need no file system; returns a list of messages."""
    errs, seen = [], set()
    if not rules:
        errs.append("the map has no rules")
    for r in rules:
        rid = r["id"]
        if rid in seen:
            errs.append(f"{rid}: duplicate rule id")
        seen.add(rid)
        if not r["paths"]:
            errs.append(f"{rid}: no paths")
        if r["jobs"] is None:
            errs.append(f"{rid}: no jobs line")
            continue
        for j in r["jobs"]:
            if j not in JOBS:
                errs.append(f"{rid}: unknown job {j!r} (known: {', '.join(JOBS)})")
        if "conformance" in r["jobs"] and "test" not in r["jobs"]:
            errs.append(f"{rid}: conformance is a step of test; list test too")
        if not r["why"]:
            errs.append(f"{rid}: no `why:` naming what reads these paths")
    return errs


# A doc that still exists with new content cannot break an existence check.
KEPT = ("added", "modified", "changed")


def split_entry(line):
    status, tab, path = line.partition("\t")
    return (status, path) if tab else ("modified", line)


def classify(entries, rules):
    """(scope, rule_label, jobs or None, evidence). scope is docs-only, mapped or all.
    `entries` are (status, path) pairs; bare strings count as modified."""
    entries = [e if isinstance(e, tuple) else ("modified", e) for e in entries]
    paths = [p for _, p in entries]
    always = [p for p in paths if matches(p, ALWAYS)]
    if always:
        return "all", "always-everything", None, always
    gone = [p for st, p in entries if st not in KEPT and is_docs_only(p)]
    if gone:
        return "all", "removed-or-renamed-doc", None, gone
    unmapped, docs, hits = [], [], {}
    for p in paths:
        if is_docs_only(p):
            docs.append(p)
            continue
        rule = next((r for r in rules if matches(p, r["paths"])), None)
        if rule is None:
            unmapped.append(p)
        else:
            hits.setdefault(rule["id"], []).append(p)
    if unmapped:
        return "all", "unmapped-path", None, unmapped
    if not hits:
        return "docs-only", "docs-only", [], docs
    jobs = sorted({j for r in rules if r["id"] in hits for j in r["jobs"]}, key=JOBS.index)
    evidence = [p for ps in hits.values() for p in ps]
    return "mapped", ",".join(hits), jobs, evidence


def report(paths, rules):
    scope, rule, jobs, evidence = classify(paths, rules)
    out, log = [f"scope={scope}", f"rule={rule}"], []
    if scope == "all":
        log.append(f"preflight: everything runs (rule {rule}); decided by: {fmt(evidence)}")
        out.append("skip_reason=")
        return out, log
    for j in JOBS:
        out.append(f"{j}={'true' if j in jobs else 'false'}")
        if j not in jobs:
            log.append(f"skipped: {j} ({scope}, rule {rule}); matched paths: {fmt(evidence)}")
    out.append(f"skip_reason={scope} (rule {rule})")
    return out, log


def fmt(paths):
    shown = " ".join(paths[:8])
    return shown + (f" ... ({len(paths)} in all)" if len(paths) > 8 else "")


def self_test():
    rules = parse_map(
        "rules:\n  - id: tools-a\n    why: read by nothing\n    paths:\n      - rust/tools/a-*.ps1\n"
        "      - rust/tools/tests/a.tests.ps1\n    jobs: [lint, windows]\n"
        "  - id: wf\n    why: own trigger\n    paths:\n      - .github/workflows/macos-smoke.yml\n    jobs: [lint]\n"
    )
    assert validate_shape(rules) == [], validate_shape(rules)
    cases = [
        (["docs/design/x.md"], "docs-only", []),
        (["README.md", "changes/unreleased/1-x.md", "docs/media/p.jpg", "LICENSE"], "docs-only", []),
        (["docs/research/optimization/notes.md"], "docs-only", []),
        (["docs/research/optimization/README.md"], "all", None),
        # Deleting docs/design/agent-doc-gates.md (named by CLAUDE.md) must not skip: agent_docs_resolve_gate
        # reads that it exists. Same for a rename, whose old name arrives as a removal.
        ([("removed", "docs/design/agent-doc-gates.md")], "all", None),
        ([("renamed", "docs/design/new.md"), ("removed", "docs/design/agent-doc-gates.md")], "all", None),
        ([("renamed", "docs/design/new.md")], "all", None),
        ([("added", "docs/design/new.md"), ("modified", "docs/design/old.md")], "docs-only", []),
        ([("removed", "rust/tools/a-one.ps1")], "mapped", ["lint", "windows"]),
        (["docs/divergences/x.md"], "all", None),
        (["docs/formats/a.md"], "all", None),
        (["docs/pangloss-retire.schema.json"], "all", None),
        (["CLAUDE.md"], "all", None),
        (["THIRD_PARTY_NOTICES.md"], "all", None),
        (["rust/crates/pg-parse/README.md"], "all", None),
        (["rust/Cargo.lock", "docs/a.md"], "all", None),
        (["CHANGELOG.md"], "all", None),
        (["conformance-staging/x/STAGING.md"], "all", None),
        (["rust/tools/a-one.ps1"], "mapped", ["lint", "windows"]),
        (["rust/tools/a-one.ps1", "docs/a.md"], "mapped", ["lint", "windows"]),
        (["rust/tools/a-one.ps1", ".github/workflows/macos-smoke.yml"], "mapped", ["lint", "windows"]),
        (["rust/tools/a-one.ps1", "rust/tools/pg.ps1"], "all", None),
        (["rust/tools/b-new.ps1"], "all", None),
        ([".github/workflows/rust-ci.yml"], "all", None),
        (["rust/tools/ci-preflight.py"], "all", None),
        (["rust/tools/a-sub/x.ps1"], "all", None),
        ([".github/workflows/macos-smoke.yml"], "mapped", ["lint"]),
        (["totally/new/path.txt"], "all", None),
    ]
    for paths, scope, jobs in cases:
        got = classify(paths, rules)
        assert got[0] == scope and (jobs is None or got[2] == jobs), (paths, got)
    assert split_entry("removed\tdocs/a.md") == ("removed", "docs/a.md") and split_entry("docs/a.md") == ("modified", "docs/a.md")
    out, log = report(["docs/a.md"], rules)
    assert "lint=false" in out and "skip_reason=docs-only (rule docs-only)" in out, out
    assert len(log) == len(JOBS) and all("docs/a.md" in l and "rule docs-only" in l for l in log), log
    out, log = report(["rust/tools/pg.ps1"], rules)
    assert out[0] == "scope=all" and "unmapped-path" in log[0] and "pg.ps1" in log[0], (out, log)
    for bad in ("rules:\n  - id: X\n", "rules:\n  - id: a\n    jobs: lint\n", "garbage\n"):
        try:
            parse_map(bad)
        except ValueError:
            continue
        raise AssertionError(f"accepted {bad!r}")
    assert any("unknown job" in e for e in validate_shape(parse_map("rules:\n  - id: a\n    why: w\n    paths:\n      - x\n    jobs: [nope]\n")))
    assert any("conformance" in e for e in validate_shape(parse_map("rules:\n  - id: a\n    why: w\n    paths:\n      - x\n    jobs: [conformance]\n")))
    assert glob_re("rust/tools/_calibration-*.ps1").match("rust/tools/_calibration-set.ps1")
    assert not glob_re("rust/tools/*.ps1").match("rust/tools/tests/a.ps1")
    assert glob_re("rust/tools/**").match("rust/tools/tests/a.ps1")
    with open(os.path.join(os.path.dirname(os.path.abspath(__file__)), "../../.github/ci-path-map.yml"), encoding="utf-8") as f:
        real = parse_map(f.read())
    assert validate_shape(real) == [], validate_shape(real)
    for path in ("rust/tools/pg.ps1", "rust/tools/_common.ps1", "rust/tools/tests/run-all.ps1"):
        assert classify([path], real)[0] == "all", f"a rule in ci-path-map.yml is too broad: it skips jobs for {path}"
    with tempfile.NamedTemporaryFile("w", suffix=".yml") as bad:
        bad.write("rules:\n  - id: a\n    why: w\n    paths:\n      - x\n    jobs: [lint, nope]\n")
        bad.flush()
        out, err = io.StringIO(), io.StringIO()
        stdin, sys.stdin = sys.stdin, io.StringIO("x\n")
        try:
            with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
                main(["ci-preflight.py", "--map", bad.name])
        finally:
            sys.stdin = stdin
        assert "scope=all" in out.getvalue() and "mapped skips are off" in err.getvalue(), (out.getvalue(), err.getvalue())
    stdin, sys.stdin = sys.stdin, io.StringIO("")
    try:
        main(["ci-preflight.py"])
    except SystemExit as e:
        assert "no changed paths" in str(e), e
    else:
        raise AssertionError("accepted an empty path list")
    finally:
        sys.stdin = stdin
    print("ci-preflight self-test: ok")


def main(argv):
    if argv[1:] == ["--self-test"]:
        self_test()
        return 0
    map_path = ".github/ci-path-map.yml"
    if argv[1:2] == ["--map"]:
        map_path = argv[2]
    try:
        if os.path.exists(map_path):
            with open(map_path, encoding="utf-8") as f:
                rules = parse_map(f.read())
            errs = validate_shape(rules)
        else:
            rules, errs = [], []  # no map: only docs-only skips
    except (OSError, ValueError) as e:
        rules, errs = [], [str(e)]
    if errs:
        # An unreadable map means no path is mapped: every non-docs path runs everything.
        print(f"::warning::ci-path-map unusable, mapped skips are off: {'; '.join(errs)}", file=sys.stderr)
        rules = []
    paths = [split_entry(line.rstrip("\n")) for line in sys.stdin if line.strip()]
    if not paths:
        raise SystemExit("error: no changed paths on stdin; the caller must run everything instead")
    out, log = report(paths, rules)
    print("\n".join(out))
    print("\n".join(log), file=sys.stderr)
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
