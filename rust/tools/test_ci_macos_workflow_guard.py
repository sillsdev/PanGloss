#!/usr/bin/env python3
"""Unit and CLI tests for ci-macos-workflow-guard.py."""
import importlib.util
import os
import subprocess
import sys
import tempfile
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
SCRIPT = os.path.join(HERE, "ci-macos-workflow-guard.py")

spec = importlib.util.spec_from_file_location("ci_macos_workflow_guard", SCRIPT)
guard = importlib.util.module_from_spec(spec)
spec.loader.exec_module(guard)


class MacosWorkflowGuardTests(unittest.TestCase):
    VALID_MACOS = """\
name: macOS smoke
on:
  schedule:
    - cron: '47 6 * * *'
  workflow_dispatch:
jobs:
  smoke:
    strategy:
      matrix:
        include:
          - target: aarch64-apple-darwin
            runner: macos-15
    runs-on: ${{ matrix.runner }}
"""

    VALID_RELEASE = """\
name: Release
on:
  push:
    tags: ['v*']
  workflow_dispatch:
    inputs:
      version:
        type: string
jobs:
  build:
    strategy:
      matrix:
        include:
          - runner: macos-15
    runs-on: ${{ matrix.runner }}
"""

    def test_valid_macos_nightly_and_dispatch_passes(self):
        self.assertEqual(guard.check_workflow("macos-smoke.yml", self.VALID_MACOS), [])

    def test_valid_macos_dispatch_only_passes(self):
        wf = "on:\n  workflow_dispatch:\njobs:\n  s:\n    runs-on: macos-15\n"
        self.assertEqual(guard.check_workflow("manual-macos.yml", wf), [])

    def test_non_macos_workflow_can_use_pull_request_and_push(self):
        wf = """\
name: Rust CI
on:
  pull_request:
    branches: [main]
  push:
    branches: [main]
  merge_group:
jobs:
  test:
    runs-on: ubuntu-latest
    steps:
      - name: Mention macOS in a comment and echo
        run: |
          # macos-15 in a run block is not a runner
          echo "macos-15"
"""
        self.assertEqual(guard.check_workflow("rust-ci.yml", wf), [])

    def test_rejects_pull_request_on_macos_workflow(self):
        wf = self.VALID_MACOS.replace(
            "on:\n",
            "on:\n  pull_request:\n    paths:\n      - .github/workflows/macos-smoke.yml\n",
        )
        errs = guard.check_workflow("macos-smoke.yml", wf)
        self.assertTrue(errs)
        self.assertIn("pull_request", errs[0])

    def test_rejects_push_merge_group_and_inline_triggers_on_macos_workflow(self):
        for on_block in (
            "on: push\n",
            "on: [schedule, pull_request]\n",
            "on:\n  merge_group:\n",
            "on:\n  pull_request_target:\n",
            "on:\n  workflow_call:\n",
        ):
            wf = on_block + "jobs:\n  s:\n    runs-on: macos-latest\n"
            errs = guard.check_workflow("other.yml", wf)
            self.assertTrue(errs, f"expected failure for {on_block!r}")

    def test_detects_macos_in_runs_on_list_or_matrix(self):
        for jobs_block in (
            "jobs:\n  s:\n    runs-on: [self-hosted, macOS]\n",
            "jobs:\n  s:\n    runs-on:\n      - self-hosted\n      - macos-arm64\n",
            "jobs:\n  s:\n    strategy:\n      matrix:\n        os: [ubuntu-latest, macos-14]\n    runs-on: ${{ matrix.os }}\n",
        ):
            wf = "on:\n  pull_request:\n" + jobs_block
            errs = guard.check_workflow("sneaky.yml", wf)
            self.assertTrue(errs, f"expected detection for {jobs_block!r}")

    def test_detects_macos_in_multiline_runs_on_mapping(self):
        for jobs_block in (
            "jobs:\n  s:\n    runs-on:\n      group: my-runners\n      labels:\n        - macos-15\n",
            "jobs:\n  s:\n    runs-on:\n      group: my-runners\n      labels: [self-hosted, macos-15]\n",
            "jobs:\n  s:\n    runs-on:\n      group: macos-runners\n",
            "jobs:\n  s:\n    runs-on:\n    - self-hosted\n    - macos-15\n",
        ):
            wf = "on:\n  pull_request:\n" + jobs_block
            errs = guard.check_workflow("sneaky.yml", wf)
            self.assertTrue(errs, f"expected detection for {jobs_block!r}")

        ubuntu_group = (
            "on:\n  pull_request:\njobs:\n  s:\n    runs-on:\n"
            "      group: ubuntu-runners\n      labels:\n        - ubuntu-latest\n"
        )
        self.assertEqual(guard.check_workflow("ubuntu-group.yml", ubuntu_group), [])

    def test_detects_macos_in_workflow_call_with_arbitrary_keys(self):
        for jobs_block in (
            "jobs:\n  call:\n    uses: ./.github/workflows/callee.yml\n    with:\n      platform: macos-15\n",
            (
                "jobs:\n  call:\n    uses: ./.github/workflows/callee.yml\n    with:\n"
                "      targets:\n        - ubuntu-latest\n        - macos-arm64\n"
            ),
            "jobs:\n  call:\n    uses: ./.github/workflows/callee.yml\n    with: { custom-host: macos-14 }\n",
        ):
            wf = "on:\n  pull_request:\n" + jobs_block
            errs = guard.check_workflow("caller.yml", wf)
            self.assertTrue(errs, f"expected detection for {jobs_block!r}")

        ubuntu_caller = (
            "on:\n  pull_request:\njobs:\n  call:\n    uses: ./.github/workflows/callee.yml\n"
            "    with:\n      platform: ubuntu-latest\n"
        )
        self.assertEqual(guard.check_workflow("ubuntu-caller.yml", ubuntu_caller), [])

        step_with_only = (
            "on:\n  pull_request:\njobs:\n  build:\n    runs-on: ubuntu-latest\n"
            "    steps:\n      - uses: actions/upload-artifact@v4\n"
            "        with:\n          name: macos-15-notes\n"
        )
        self.assertEqual(guard.check_workflow("step-with.yml", step_with_only), [])

        step_then_caller = (
            step_with_only
            + "  call:\n    uses: ./.github/workflows/callee.yml\n    with:\n      platform: macos-15\n"
        )
        self.assertTrue(guard.check_workflow("step-then-caller.yml", step_then_caller))

    def test_unindented_schedule_cron_still_enforces_daily_limit(self):
        valid_unindented = (
            "on:\n"
            "  schedule:\n"
            "  - cron: '47 6 * * *'\n"
            "  workflow_dispatch:\n"
            "jobs:\n"
            "  smoke:\n"
            "    runs-on: macos-15\n"
        )
        self.assertEqual(guard.check_workflow("macos-smoke.yml", valid_unindented), [])
        bad_unindented = valid_unindented.replace("47 6 * * *", "0 */6 * * *")
        errs = guard.check_workflow("macos-smoke.yml", bad_unindented)
        self.assertTrue(errs)
        self.assertIn("non-fixed", errs[0])

    def test_rejects_multiple_cron_entries_or_subdaily_cron(self):
        two_crons = self.VALID_MACOS.replace(
            "    - cron: '47 6 * * *'\n",
            "    - cron: '47 6 * * *'\n    - cron: '47 18 * * *'\n",
        )
        errs = guard.check_workflow("macos-smoke.yml", two_crons)
        self.assertTrue(errs)
        self.assertIn("at most one", errs[0])

        for bad_cron in (
            "0 * * * *",
            "*/30 6 * * *",
            "0 */6 * * *",
            "0 6,18 * * *",
            "0 6-12 * * *",
            "0,30 6 * * *",
            "1-5 6 * * *",
            "60 6 * * *",
            "0 24 * * *",
            "0 6 * *",
        ):
            wf = self.VALID_MACOS.replace("47 6 * * *", bad_cron)
            errs = guard.check_workflow("macos-smoke.yml", wf)
            self.assertTrue(errs, f"expected cron failure for {bad_cron!r}")

    def test_release_yml_rules(self):
        self.assertEqual(guard.check_workflow("release.yml", self.VALID_RELEASE), [])
        self.assertTrue(
            guard.check_workflow(
                "release.yml",
                self.VALID_RELEASE.replace("on:\n", "on:\n  pull_request:\n"),
            )
        )
        self.assertTrue(
            guard.check_workflow(
                "release.yml",
                self.VALID_RELEASE.replace("on:\n", "on:\n  merge_group:\n"),
            )
        )
        self.assertTrue(
            guard.check_workflow(
                "release.yml",
                self.VALID_RELEASE.replace("tags: ['v*']", "branches: [main]"),
            )
        )
        self.assertTrue(
            guard.check_workflow(
                "release.yml",
                self.VALID_RELEASE.replace("tags: ['v*']", "tags: ['release-*']"),
            )
        )

    def test_repo_workflows_pass_cli_and_self_test(self):
        self_test = subprocess.run([sys.executable, "-I", SCRIPT, "--self-test"], capture_output=True, text=True)
        self.assertEqual(self_test.returncode, 0, self_test.stderr)
        workflows_dir = os.path.abspath(os.path.join(HERE, "..", "..", ".github", "workflows"))
        if os.path.isdir(workflows_dir):
            run = subprocess.run(
                [sys.executable, "-I", SCRIPT, "--dir", workflows_dir],
                capture_output=True,
                text=True,
            )
            self.assertEqual(run.returncode, 0, run.stderr)

    def test_cli_fails_on_directory_with_synthetic_violation(self):
        with tempfile.TemporaryDirectory() as tmp:
            with open(os.path.join(tmp, "bad-macos.yml"), "w", encoding="utf-8") as fh:
                fh.write("on:\n  pull_request:\njobs:\n  test:\n    runs-on: macos-15\n")
            run = subprocess.run(
                [sys.executable, "-I", SCRIPT, "--dir", tmp],
                capture_output=True,
                text=True,
            )
            self.assertNotEqual(run.returncode, 0)
            self.assertIn("bad-macos.yml", run.stderr)


if __name__ == "__main__":
    unittest.main()
