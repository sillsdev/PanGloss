#!/usr/bin/env python
"""PreToolUse hook: refuse a `Write` that overwrites an existing file of more than 500 lines.

WHY A HOOK
A whole-file Write of a large file re-emits every line, so one slip silently drops or rewrites code
the agent never meant to touch, and the diff buries the real change (#975). Edit replaces exactly
the text named; a file too big to edit in pieces is a file to split by concept. Product and test
files over the line limits are held down by rust/tools/oversized-gate.ps1; this hook keeps agents
from rewriting a big file in one call.

WHAT IS ALLOWED
A Write that creates a new file, and a Write that replaces a file of 500 lines or fewer, pass
through untouched. Only an existing file with more than 500 lines is refused.

ESCAPE HATCH
`PANGLOSS_ALLOW_LARGE_WRITE=1` in the environment allows any Write; it has to be set on purpose.
"""

import json
import os
import sys

MAX_LINES = 500


def _line_count(path: str) -> int:
    count = 0
    last = b""
    with open(path, "rb") as handle:
        for chunk in iter(lambda: handle.read(1 << 20), b""):
            count += chunk.count(b"\n")
            last = chunk[-1:]
    if last and last != b"\n":
        count += 1
    return count


def main() -> int:
    try:
        payload = json.load(sys.stdin)
    except Exception:
        # A hook that cannot parse its own input must not block real work.
        return 0

    if payload.get("tool_name") not in (None, "Write"):
        return 0
    path = (payload.get("tool_input") or {}).get("file_path") or ""
    if not path or os.environ.get("PANGLOSS_ALLOW_LARGE_WRITE") == "1":
        return 0
    if not os.path.isabs(path):
        path = os.path.join(payload.get("cwd") or os.getcwd(), path)
    try:
        if not os.path.isfile(path):
            return 0
        lines = _line_count(path)
    except OSError:
        return 0
    if lines <= MAX_LINES:
        return 0

    reason = (
        f"`Write` would overwrite {path}, an existing file of {lines} lines (limit {MAX_LINES}). "
        f"Rewriting a large file in one call re-emits every line and silently drops code you did "
        f"not mean to touch (#975).\n\n"
        f"Use `Edit` for a surgical replacement, or split the file by concept and write the new, "
        f"smaller files.\n\n"
        f"If a whole-file rewrite is genuinely required, set PANGLOSS_ALLOW_LARGE_WRITE=1 "
        f"deliberately and say why."
    )
    print(
        json.dumps(
            {
                "hookSpecificOutput": {
                    "hookEventName": "PreToolUse",
                    "permissionDecision": "deny",
                    "permissionDecisionReason": reason,
                }
            }
        )
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
