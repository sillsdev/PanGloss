#!/usr/bin/env python3
"""Enforce the owner rule that macOS tests never run on PRs/pushes/merge_group and run at most once per night.

Scans every workflow under `.github/workflows/*.yml` (and `*.yaml`):
- Any workflow containing a macOS runner (other than `release.yml`, which builds release assets on
  `v*` tags and manual `workflow_dispatch`) MUST have ONLY `schedule` and/or `workflow_dispatch`
  triggers, and at most one `schedule` cron entry, with that cron firing at most once per day
  (fixed single minute and fixed single hour — no `*`, `/`, `,`, or `-`).
- `release.yml` MUST trigger ONLY on `push.tags` (`v*`) and/or `workflow_dispatch` (never
  `pull_request`, `pull_request_target`, `merge_group`, `schedule`, or `push.branches`).

Usage:
  ci-macos-workflow-guard.py [--dir .github/workflows]
  ci-macos-workflow-guard.py --self-test
"""
import os
import re
import sys

MACOS_TOKEN_RE = re.compile(r"\bmacos(?:-[a-z0-9._-]+)?\b", re.IGNORECASE)
MACOS_INPUT_DEFAULT_RE = re.compile(r"\bmacos-(?:\d[\w.-]*|latest|intel|arm\w*)\b", re.IGNORECASE)
BLOCK_SCALAR_RE = re.compile(r"(?:^|:\s*|-\s+)[|>][+-]?\d*[+-]?$")
KEY_LINE_RE = re.compile(r"""^(['"]?)([A-Za-z0-9_.-]+)\1\s*:(.*)$""")
ALLOWED_MACOS_TRIGGERS = frozenset(("schedule", "workflow_dispatch"))
ALLOWED_RELEASE_TRIGGERS = frozenset(("push", "workflow_dispatch"))


def strip_yaml_comment(line):
    """Strip an unquoted YAML `# ...` comment while preserving `#` inside quotes."""
    in_single = False
    in_double = False
    i = 0
    while i < len(line):
        ch = line[i]
        if in_single:
            if ch == "'":
                if i + 1 < len(line) and line[i + 1] == "'":
                    i += 2
                    continue
                in_single = False
        elif in_double:
            if ch == "\\":
                i += 2
                continue
            if ch == '"':
                in_double = False
        else:
            if ch == "'":
                in_single = True
            elif ch == '"':
                in_double = True
            elif ch == "#" and (i == 0 or line[i - 1].isspace()):
                return line[:i]
        i += 1
    return line


def iter_yaml_lines(text):
    """Yield `(lineno, indent, content)` for structural YAML lines, skipping comments and block scalars."""
    block_parent_indent = None
    for lineno, raw in enumerate(text.splitlines(), 1):
        no_cr = raw.rstrip("\r")
        stripped_ws = no_cr.lstrip(" ")
        if not stripped_ws or stripped_ws.startswith("#"):
            continue
        indent = len(no_cr) - len(stripped_ws)
        if block_parent_indent is not None:
            if indent > block_parent_indent:
                continue
            block_parent_indent = None
        cleaned = strip_yaml_comment(no_cr).rstrip()
        content = cleaned.lstrip(" ")
        if not content:
            continue
        yield lineno, indent, content
        if BLOCK_SCALAR_RE.search(content):
            block_parent_indent = indent


def unquote(value):
    s = value.strip()
    if len(s) >= 2 and s[0] == "'" and s[-1] == "'":
        return s[1:-1].replace("''", "'")
    if len(s) >= 2 and s[0] == '"' and s[-1] == '"':
        return s[1:-1]
    return s


def split_top_level(text, sep=","):
    """Split `text` on `sep` outside quotes and nested brackets/braces."""
    items = []
    buf = []
    in_single = False
    in_double = False
    depth = 0
    i = 0
    while i < len(text):
        ch = text[i]
        if in_single:
            buf.append(ch)
            if ch == "'":
                if i + 1 < len(text) and text[i + 1] == "'":
                    buf.append("'")
                    i += 2
                    continue
                in_single = False
        elif in_double:
            buf.append(ch)
            if ch == "\\":
                if i + 1 < len(text):
                    buf.append(text[i + 1])
                i += 2
                continue
            if ch == '"':
                in_double = False
        else:
            if ch == "'":
                in_single = True
                buf.append(ch)
            elif ch == '"':
                in_double = True
                buf.append(ch)
            elif ch in "[{":
                depth += 1
                buf.append(ch)
            elif ch in "]}":
                depth = max(0, depth - 1)
                buf.append(ch)
            elif ch == sep and depth == 0:
                items.append("".join(buf).strip())
                buf = []
                i += 1
                continue
            else:
                buf.append(ch)
        i += 1
    tail = "".join(buf).strip()
    if tail:
        items.append(tail)
    return items


def parse_inline_list(value):
    s = value.strip()
    if not (s.startswith("[") and s.endswith("]")):
        return []
    inner = s[1:-1].strip()
    if not inner:
        return []
    return [unquote(x) for x in split_top_level(inner) if unquote(x)]


def parse_inline_mapping(value):
    s = value.strip()
    if not (s.startswith("{") and s.endswith("}")):
        return {}
    inner = s[1:-1].strip()
    out = {}
    for entry in split_top_level(inner):
        m = KEY_LINE_RE.match(entry)
        if m:
            out[m.group(2)] = m.group(3).strip()
    return out


def _empty_trigger():
    return {
        "crons": [],
        "push_subkeys": set(),
        "push_tags": [],
        "push_branches": [],
    }


def _consume_inline_schedule(inline, trigger_info):
    if inline.startswith("[") and inline.endswith("]"):
        for item in split_top_level(inline[1:-1]):
            item = item.strip()
            if item.startswith("{") and item.endswith("}"):
                mapping = parse_inline_mapping(item)
                if "cron" in mapping:
                    trigger_info["crons"].append(unquote(mapping["cron"]))
            else:
                m = re.match(r"^cron\s*:\s*(.+)$", item)
                if m:
                    trigger_info["crons"].append(unquote(m.group(1)))


def _consume_inline_push(inline, trigger_info):
    if inline.startswith("{") and inline.endswith("}"):
        mapping = parse_inline_mapping(inline)
        for k, v in mapping.items():
            trigger_info["push_subkeys"].add(k)
            if k == "tags":
                vals = parse_inline_list(v) if v.startswith("[") else ([unquote(v)] if v else [])
                trigger_info["push_tags"].extend(vals)
            elif k in ("branches", "branches-ignore"):
                vals = parse_inline_list(v) if v.startswith("[") else ([unquote(v)] if v else [])
                trigger_info["push_branches"].extend(vals)


def parse_workflow(text):
    """Extract trigger metadata and macOS runner presence from a GitHub Actions workflow YAML."""
    triggers = {}
    macos_reasons = []

    top_key = None
    on_trigger_indent = None
    current_trigger = None
    push_sub_indent = None
    current_push_subkey = None
    workflow_call_inputs = False
    runs_on_indent = None
    matrix_indent = None
    with_indent = None
    steps_indent = None

    for lineno, indent, content in iter_yaml_lines(text):
        if indent == 0:
            runs_on_indent = None
            matrix_indent = None
            with_indent = None
            steps_indent = None
            on_trigger_indent = None
            current_trigger = None
            push_sub_indent = None
            current_push_subkey = None
            workflow_call_inputs = False
            m = KEY_LINE_RE.match(content)
            if not m:
                top_key = None
                continue
            top_key = m.group(2)
            rest = m.group(3).strip()
            if top_key == "on" and rest:
                if rest.startswith("[") and rest.endswith("]"):
                    for t in parse_inline_list(rest):
                        triggers.setdefault(t, _empty_trigger())
                elif rest.startswith("{") and rest.endswith("}"):
                    for k, v in parse_inline_mapping(rest).items():
                        info = triggers.setdefault(k, _empty_trigger())
                        if k == "schedule":
                            _consume_inline_schedule(v, info)
                        elif k == "push":
                            _consume_inline_push(v, info)
                else:
                    triggers.setdefault(unquote(rest), _empty_trigger())
            continue

        if top_key == "on":
            if on_trigger_indent is None:
                on_trigger_indent = indent
            if indent <= on_trigger_indent and not (
                indent == on_trigger_indent and current_trigger == "schedule" and content.startswith("-")
            ):
                on_trigger_indent = indent
                push_sub_indent = None
                current_push_subkey = None
                workflow_call_inputs = False
                m = KEY_LINE_RE.match(content)
                if m:
                    current_trigger = m.group(2)
                    rest = m.group(3).strip()
                    info = triggers.setdefault(current_trigger, _empty_trigger())
                    if current_trigger == "schedule" and rest:
                        _consume_inline_schedule(rest, info)
                    elif current_trigger == "push" and rest:
                        _consume_inline_push(rest, info)
                continue

            if current_trigger == "schedule":
                m = re.match(r"^(?:-\s+)?cron\s*:\s*(.+)$", content)
                if m:
                    triggers[current_trigger]["crons"].append(unquote(m.group(1)))
            elif current_trigger == "push":
                if push_sub_indent is None:
                    push_sub_indent = indent
                if indent <= push_sub_indent:
                    push_sub_indent = indent
                    m = KEY_LINE_RE.match(content)
                    if m:
                        current_push_subkey = m.group(2)
                        rest = m.group(3).strip()
                        info = triggers[current_trigger]
                        info["push_subkeys"].add(current_push_subkey)
                        if current_push_subkey == "tags" and rest:
                            vals = parse_inline_list(rest) if rest.startswith("[") else [unquote(rest)]
                            info["push_tags"].extend(vals)
                        elif current_push_subkey in ("branches", "branches-ignore") and rest:
                            vals = parse_inline_list(rest) if rest.startswith("[") else [unquote(rest)]
                            info["push_branches"].extend(vals)
                elif current_push_subkey == "tags" and content.startswith("-"):
                    val = unquote(content[1:].strip())
                    if val:
                        triggers[current_trigger]["push_tags"].append(val)
                elif current_push_subkey in ("branches", "branches-ignore") and content.startswith("-"):
                    val = unquote(content[1:].strip())
                    if val:
                        triggers[current_trigger]["push_branches"].append(val)
            elif current_trigger == "workflow_call":
                m = KEY_LINE_RE.match(content)
                if m and m.group(2) == "inputs":
                    workflow_call_inputs = True
                elif workflow_call_inputs and m and m.group(2) == "default":
                    if MACOS_INPUT_DEFAULT_RE.search(m.group(3)):
                        macos_reasons.append(f"line {lineno}: workflow_call input default {m.group(3).strip()}")
            continue

        if top_key == "jobs":
            if runs_on_indent is not None and (
                indent < runs_on_indent or (indent == runs_on_indent and not content.startswith("-"))
            ):
                runs_on_indent = None
            if matrix_indent is not None and indent <= matrix_indent:
                matrix_indent = None
            if with_indent is not None and indent <= with_indent:
                with_indent = None
            if steps_indent is not None and indent <= steps_indent:
                steps_indent = None

            m = KEY_LINE_RE.match(content)
            active_block = (
                "runs-on" if runs_on_indent is not None and indent > runs_on_indent
                else "matrix" if matrix_indent is not None and indent > matrix_indent
                else "with" if with_indent is not None and indent > with_indent
                else None
            )
            if m:
                key, rest = m.group(2), m.group(3).strip()
                if active_block is not None:
                    if rest and MACOS_TOKEN_RE.search(rest):
                        macos_reasons.append(f"line {lineno}: {active_block} {key}: {rest}")
                elif key in ("runs-on", "runs_on"):
                    if rest:
                        if MACOS_TOKEN_RE.search(rest):
                            macos_reasons.append(f"line {lineno}: {key}: {rest}")
                    else:
                        runs_on_indent = indent
                elif key == "matrix":
                    if rest:
                        if MACOS_TOKEN_RE.search(rest):
                            macos_reasons.append(f"line {lineno}: matrix: {rest}")
                    else:
                        matrix_indent = indent
                elif key == "with" and steps_indent is None:
                    if rest:
                        if MACOS_TOKEN_RE.search(rest):
                            macos_reasons.append(f"line {lineno}: with: {rest}")
                    else:
                        with_indent = indent
                elif key == "steps":
                    steps_indent = indent
                elif key in ("runner", "os") and rest and MACOS_TOKEN_RE.search(rest):
                    macos_reasons.append(f"line {lineno}: {key}: {rest}")
            elif active_block is not None or (runs_on_indent is not None and content.startswith("-")):
                block_name = active_block or "runs-on"
                if MACOS_TOKEN_RE.search(content):
                    macos_reasons.append(f"line {lineno}: {block_name} item {content}")

    return {
        "triggers": triggers,
        "has_macos": bool(macos_reasons),
        "macos_reasons": macos_reasons,
    }


def validate_daily_cron(cron_expr):
    """Return an error message if `cron_expr` can fire more than once per day, else None."""
    fields = cron_expr.split()
    if len(fields) != 5:
        return f"cron '{cron_expr}' must have exactly 5 fields"
    minute, hour = fields[0], fields[1]
    for label, field, upper in (("minute", minute, 59), ("hour", hour, 23)):
        if any(c in field for c in "*/,-"):
            return f"cron '{cron_expr}' has non-fixed {label} field '{field}' (must fire at most once per day)"
        if not re.fullmatch(r"\d{1,2}", field) or not (0 <= int(field) <= upper):
            return f"cron '{cron_expr}' has invalid {label} field '{field}'"
    return None


def check_workflow(filename, text):
    """Return a list of policy violation strings for one workflow file."""
    parsed = parse_workflow(text)
    triggers = parsed["triggers"]
    errs = []

    if filename == "release.yml":
        if not triggers:
            return [f"{filename}: missing `on:` triggers"]
        bad = sorted(set(triggers) - ALLOWED_RELEASE_TRIGGERS)
        if bad:
            errs.append(f"{filename}: forbidden trigger(s) {bad}; release.yml may only trigger on push.tags (v*) and workflow_dispatch")
        if "push" in triggers:
            push = triggers["push"]
            if "branches" in push["push_subkeys"] or "branches-ignore" in push["push_subkeys"]:
                errs.append(f"{filename}: push trigger must not use branches or branches-ignore")
            if "tags" not in push["push_subkeys"] or not push["push_tags"]:
                errs.append(f"{filename}: push trigger must specify tags (e.g. ['v*'])")
            else:
                non_v = [t for t in push["push_tags"] if not t.startswith("v")]
                if non_v:
                    errs.append(f"{filename}: push.tags must only match v* tags, found {non_v}")
        return errs

    if not parsed["has_macos"]:
        return []

    if not triggers:
        return [f"{filename}: uses a macOS runner ({parsed['macos_reasons'][0]}) but has no `on:` triggers"]

    bad = sorted(set(triggers) - ALLOWED_MACOS_TRIGGERS)
    if bad:
        errs.append(
            f"{filename}: uses a macOS runner ({parsed['macos_reasons'][0]}) so it may ONLY trigger on "
            f"`schedule` and/or `workflow_dispatch`; found forbidden trigger(s): {', '.join(bad)}"
        )

    if "schedule" in triggers:
        crons = triggers["schedule"]["crons"]
        if len(crons) == 0:
            errs.append(f"{filename}: `schedule` trigger has no `cron` entry")
        elif len(crons) > 1:
            errs.append(f"{filename}: macOS workflow may have at most one `schedule` cron entry, found {len(crons)}")
        else:
            cron_err = validate_daily_cron(crons[0])
            if cron_err:
                errs.append(f"{filename}: {cron_err}")

    return errs


def check_directory(workflows_dir):
    """Scan all `*.yml` / `*.yaml` files in `workflows_dir` and return error strings."""
    if not os.path.isdir(workflows_dir):
        return [f"workflows directory not found: {workflows_dir}"]
    files = sorted(f for f in os.listdir(workflows_dir) if f.endswith((".yml", ".yaml")))
    if not files:
        return [f"no workflow files found in {workflows_dir}"]
    errs = []
    for name in files:
        path = os.path.join(workflows_dir, name)
        with open(path, encoding="utf-8") as fh:
            errs.extend(check_workflow(name, fh.read()))
    return errs


def self_test():
    valid_macos = (
        "on:\n"
        "  schedule:\n"
        "    - cron: '47 6 * * *'\n"
        "  workflow_dispatch:\n"
        "jobs:\n"
        "  smoke:\n"
        "    runs-on: macos-15\n"
    )
    assert check_workflow("macos-smoke.yml", valid_macos) == [], check_workflow("macos-smoke.yml", valid_macos)
    bad_pr = valid_macos.replace("on:\n", "on:\n  pull_request:\n    branches: [main]\n")
    assert check_workflow("macos-smoke.yml", bad_pr), "pull_request on macOS workflow must fail"
    bad_cron = valid_macos.replace("47 6 * * *", "0 */6 * * *")
    assert check_workflow("macos-smoke.yml", bad_cron), "multi-run daily cron must fail"
    valid_release = (
        "on:\n"
        "  push:\n"
        "    tags: ['v*']\n"
        "  workflow_dispatch:\n"
        "jobs:\n"
        "  build:\n"
        "    strategy:\n"
        "      matrix:\n"
        "        include:\n"
        "          - runner: macos-15\n"
        "    runs-on: ${{ matrix.runner }}\n"
    )
    assert check_workflow("release.yml", valid_release) == [], check_workflow("release.yml", valid_release)
    assert check_workflow("release.yml", valid_release.replace("tags: ['v*']", "branches: [main]")), "push.branches on release.yml must fail"
    print("ci-macos-workflow-guard self-test: ok")


def main(argv):
    if argv[1:] == ["--self-test"]:
        self_test()
        return 0
    workflows_dir = ".github/workflows"
    if len(argv) == 3 and argv[1] == "--dir":
        workflows_dir = argv[2]
    elif len(argv) != 1:
        print("usage: ci-macos-workflow-guard.py [--dir .github/workflows | --self-test]", file=sys.stderr)
        return 2
    errs = check_directory(workflows_dir)
    for e in errs:
        print(f"::error::macos-workflow-guard: {e}", file=sys.stderr)
    if errs:
        return 1
    print(f"ci-macos-workflow-guard: {workflows_dir} ok")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
