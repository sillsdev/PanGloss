#!/usr/bin/env python3
"""End-to-end tests of ci-preflight.py through its command line: stdout keys, stderr skip lines, fail-closed paths.
Run: python3 -I rust/tools/test_ci_preflight.py   (the `changes` job runs it before trusting the script)."""
import os
import subprocess
import sys
import tempfile
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
SCRIPT = os.path.join(HERE, "ci-preflight.py")


def run(paths, map_path=None, extra=()):
    cmd = [sys.executable, "-I", SCRIPT, *extra]
    if map_path:
        cmd += ["--map", map_path]
    p = subprocess.run(cmd, input="\n".join(paths) + "\n", capture_output=True, text=True)
    kv = dict(line.split("=", 1) for line in p.stdout.splitlines() if "=" in line)
    return p.returncode, kv, p.stderr


class PreflightCli(unittest.TestCase):
    def test_docs_only_skips_every_job_and_logs_rule_and_paths(self):
        rc, kv, err = run(["docs/design/a.md", "changes/unreleased/9-x.md"])
        self.assertEqual(rc, 0)
        self.assertEqual(kv["scope"], "docs-only")
        for job in ("lint", "test", "fst", "conformance", "containment", "wasm", "windows"):
            self.assertEqual(kv[job], "false", job)
            self.assertIn(f"skipped: {job} (docs-only, rule docs-only); matched paths: docs/design/a.md", err)
        self.assertEqual(kv["skip_reason"], "docs-only (rule docs-only)")

    def test_a_crate_change_skips_nothing(self):
        rc, kv, err = run(["rust/crates/pg-parse/src/lib.rs", "docs/a.md"])
        self.assertEqual((rc, kv["scope"]), (0, "all"))
        self.assertNotIn("skipped:", err)
        self.assertNotIn("lint", kv)

    def test_divergences_and_schemas_are_code(self):
        for p in ("docs/divergences/x.md", "docs/divergences/evidence/e.json", "docs/pangloss-retire.schema.json",
                  "docs/formats/a.md", "CLAUDE.md", "AGENTS.md", ".claude/skills/x/SKILL.md", "CHANGELOG.md",
                  "THIRD_PARTY_NOTICES.md", "rust/crates/pg-cli/src/make_report_golden.md", "rust/tools/pg.ps1"):
            self.assertEqual(run([p])[1]["scope"], "all", p)

    def test_a_deleted_or_renamed_doc_runs_everything(self):
        # docs/design/agent-doc-gates.md is named by CLAUDE.md; agent_docs_resolve_gate reads that it exists.
        rc, kv, err = run(["removed\tdocs/design/agent-doc-gates.md"])
        self.assertEqual((rc, kv["scope"], kv["rule"]), (0, "all", "removed-or-renamed-doc"))
        self.assertIn("agent-doc-gates.md", err)
        self.assertEqual(run(["renamed\tdocs/design/new.md", "removed\tdocs/design/old.md"])[1]["scope"], "all")
        self.assertEqual(run(["added\tdocs/design/new.md", "modified\tdocs/design/old.md"])[1]["scope"], "docs-only")

    def test_mixed_docs_and_code_runs_everything(self):
        self.assertEqual(run(["docs/a.md", "rust/Cargo.lock"])[1]["scope"], "all")

    def test_no_paths_is_an_error_so_the_caller_runs_everything(self):
        rc, _, err = run([])
        self.assertNotEqual(rc, 0)
        self.assertIn("no changed paths", err)

    def test_self_test(self):
        p = subprocess.run([sys.executable, "-I", SCRIPT, "--self-test"], capture_output=True, text=True)
        self.assertEqual(p.returncode, 0, p.stderr)


class MapCli(unittest.TestCase):
    MAP = "rules:\n  - id: t\n    why: no crate reads it\n    paths:\n      - rust/tools/a.ps1\n    jobs: [lint, windows]\n"

    def with_map(self, text):
        d = tempfile.mkdtemp()
        path = os.path.join(d, "m.yml")
        with open(path, "w") as f:
            f.write(text)
        return path

    def test_mapped_paths_run_only_their_jobs(self):
        rc, kv, err = run(["rust/tools/a.ps1"], self.with_map(self.MAP))
        self.assertEqual((kv["scope"], kv["lint"], kv["windows"], kv["test"], kv["fst"]), ("mapped", "true", "true", "false", "false"))
        self.assertIn("skipped: test (mapped, rule t); matched paths: rust/tools/a.ps1", err)

    def test_unmapped_path_beside_a_mapped_one_runs_everything(self):
        _, kv, err = run(["rust/tools/a.ps1", "rust/tools/new.ps1"], self.with_map(self.MAP))
        self.assertEqual(kv["scope"], "all")
        self.assertIn("rust/tools/new.ps1", err)

    def test_a_broken_map_turns_mapped_skips_off(self):
        _, kv, err = run(["rust/tools/a.ps1"], self.with_map("rules:\n  - id: t\n    jobs: [nope]\n"))
        self.assertEqual(kv["scope"], "all")
        self.assertIn("mapped skips are off", err)

    def test_the_real_map_agrees_with_pyyaml_when_available(self):
        try:
            import yaml
        except ImportError:
            self.skipTest("PyYAML not installed")
        path = os.path.join(HERE, "..", "..", ".github", "ci-path-map.yml")
        if not os.path.exists(path):
            self.skipTest("no map in this tree")
        spec_dir = HERE
        sys.path.insert(0, spec_dir)
        import importlib.util
        spec = importlib.util.spec_from_file_location("pf", SCRIPT)
        pf = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(pf)
        text = open(path).read()
        theirs = yaml.safe_load(text)["rules"]
        ours = pf.parse_map(text)
        self.assertEqual([(r["id"], r["paths"], r["jobs"]) for r in ours], [(r["id"], r["paths"], r["jobs"]) for r in theirs])


class GuardCli(unittest.TestCase):
    GUARD = os.path.join(HERE, "ci-path-map-guard.py")

    def guard(self, map_text, files):
        root = tempfile.mkdtemp()
        for f in files:
            os.makedirs(os.path.dirname(os.path.join(root, f)), exist_ok=True)
            open(os.path.join(root, f), "w").close()
        path = os.path.join(root, "m.yml")
        with open(path, "w") as fh:
            fh.write(map_text)
        p = subprocess.run([sys.executable, "-I", self.GUARD, "--map", path, "--root", root], capture_output=True, text=True)
        return p.returncode, p.stdout

    OK = "rules:\n  - id: t\n    why: w\n    paths:\n      - rust/tools/a.ps1\n    jobs: [lint]\n"

    def test_sound_map_passes(self):
        self.assertEqual(self.guard(self.OK, ["rust/tools/a.ps1"])[0], 0)

    def test_a_mapped_path_that_does_not_exist_fails(self):
        rc, out = self.guard(self.OK, ["rust/tools/other.ps1"])
        self.assertEqual(rc, 1)
        self.assertIn("matches no file", out)

    def test_a_rule_over_a_run_everything_path_fails(self):
        rc, out = self.guard(self.OK.replace("rust/tools/a.ps1", "rust/Cargo.lock"), ["rust/Cargo.lock"])
        self.assertEqual(rc, 1)
        self.assertIn("always runs everything", out)

    def test_deleting_a_mapped_file_fails_the_guard_so_everything_runs(self):
        # `changes` fails when the guard fails, and a failed `changes` runs every job (fail closed).
        rc, out = self.guard(self.OK, [])
        self.assertEqual(rc, 1)
        self.assertIn("matches no file", out)

    def test_the_repository_map_passes(self):
        root = os.path.abspath(os.path.join(HERE, "..", ".."))
        if not os.path.exists(os.path.join(root, ".github", "ci-path-map.yml")):
            self.skipTest("no map in this tree")
        p = subprocess.run([sys.executable, "-I", self.GUARD, "--root", root, "--map", os.path.join(root, ".github", "ci-path-map.yml")], capture_output=True, text=True)
        self.assertEqual(p.returncode, 0, p.stdout)


if __name__ == "__main__":
    unittest.main()
