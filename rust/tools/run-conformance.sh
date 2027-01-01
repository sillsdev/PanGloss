#!/usr/bin/env bash
# Runs the engine-agnostic morphological-parser conformance suite (the `conformance` clone at the
# commit conformance.commit names, or the directory HC_CONFORMANCE_SUITE points at,
# sillsdev/fieldworks-parser-conformance — see docs/hermitcrab-rust-port-audit.md section 5
# and conformance/PROTOCOL.md) against this repo's own `pangloss` engine, via the C# driver the
# `machine` submodule builds (the oracle pin) in "adapter" mode (no fixture-parsing/comparison
# logic duplicated here — that's exactly
# what the driver already does, correctly, for every engine that implements the adapter contract).
#
# `pangloss batch <grammar> <words> --out <output> --morpher-settings {morpher}` speaks that exact
# contract (5-column idx/word/ms/status/signature TSV, `--start` resumption, and PROTOCOL.md
# section 8 `morpher-settings` JSON passed via `{morpher}`).
#
# Usage: rust/tools/run-conformance.sh [--include-pathological] [--skip-build] [--tree=<subdir>]
#
# `PANGLOSS_BIN=<path>` grades that `pangloss` binary instead of building a release one: the `build + test`
# job passes the dev-profile binary nextest already compiled, saving the separate release build. The driver is
# still built. `--tree=stress` grades conformance/stress (the slow-by-design trees fpc runs with
# --include-pathological in its own CI) instead of the whole suite; the nightly workflow uses both.
#
# Exit code: 0 = every attempted fixture passed OR every failure is covered by conformance/status.yaml
# reference-defect rows, fixture expect_crash: true metadata, or a local PanGloss-only exception in
# known-conformance-divergences.txt; 1 = at least one UNEXPECTED failure; 2 = a harness-level error
# (bad args, no fixtures found, malformed fixture metadata -- the driver's own exit code, passed
# straight through).
set -euo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
conformance_dir="${HC_CONFORMANCE_SUITE:-$repo_root/conformance}"
machine_dir="$repo_root/machine"
conformance_project="$machine_dir/src/SIL.Machine.Morphology.HermitCrab.Conformance"

include_pathological=""
skip_build=""
tree=""
for arg in "$@"; do
  case "$arg" in
    --include-pathological) include_pathological="--include-pathological" ;;
    --skip-build) skip_build="1" ;;
    --tree=*) tree="${arg#--tree=}" ;;
    *)
      echo "unknown argument: $arg" >&2
      echo "usage: $0 [--include-pathological] [--skip-build] [--tree=<subdir>]" >&2
      exit 2
      ;;
  esac
done
if [ ! -f "$conformance_dir/PROTOCOL.md" ]; then
  echo "error: $conformance_dir has no conformance suite -- run 'pwsh rust/tools/conformance.ps1' first (or point HC_CONFORMANCE_SUITE at a checkout)" >&2
  exit 2
fi
# pg.ps1 does not initialize `machine`: the driver is built from its source, a full checkout.
if [ ! -f "$conformance_project/SIL.Machine.Morphology.HermitCrab.Conformance.csproj" ]; then
  echo "error: $conformance_project is missing -- run 'git submodule update --init machine' first (the driver is built from the oracle pin's source)" >&2
  exit 2
fi

fixtures_dir="$conformance_dir"
if [ -n "$tree" ]; then
  case "$tree" in
    stress) ;;
    *)
      echo "invalid --tree: $tree (expected stress; calibration/ is never run as conformance)" >&2
      exit 2
      ;;
  esac
  fixtures_dir="$conformance_dir/$tree"
  if [ ! -d "$fixtures_dir" ]; then
    echo "error: $fixtures_dir does not exist in the pinned conformance suite" >&2
    exit 2
  fi
fi

if [ "$skip_build" != "1" ]; then
  if [ -n "${PANGLOSS_BIN:-}" ]; then
    echo "[run-conformance] using PANGLOSS_BIN=$PANGLOSS_BIN (no pangloss build)" >&2
  else
    echo "[run-conformance] building pangloss (release)..." >&2
    (cd "$repo_root/rust" && cargo build --release -p pg-cli)
  fi
  echo "[run-conformance] building the conformance driver..." >&2
  dotnet build "$conformance_project" -v quiet \
    "-p:CustomAfterMicrosoftCommonTargets=$repo_root/rust/tools/conformance-driver-overrides.targets"
fi

target_dir="${CARGO_TARGET_DIR:-$repo_root/rust/target}"
case "$target_dir" in
  /*) ;;
  *) target_dir="$repo_root/rust/$target_dir" ;;
esac
pangloss_bin="${PANGLOSS_BIN:-$target_dir/release/pangloss}"
if [ ! -x "$pangloss_bin" ] && [ -x "$pangloss_bin.exe" ]; then
  pangloss_bin="$pangloss_bin.exe"
fi
if [ ! -x "$pangloss_bin" ]; then
  echo "error: pangloss binary not found at $pangloss_bin(.exe) -- build it first or drop --skip-build" >&2
  exit 2
fi

# Capabilities pangloss declares: every `requires:` value used anywhere under conformance/ is
# "phonology" or "morpher-settings" (or empty) -- phonological rewrite rules (both Iterative and
# Simultaneous) are fully ported, and `pangloss batch --morpher-settings {morpher}` applies the
# five PROTOCOL.md section 8 settings, so no fixture is skipped for a capability PanGloss has.
out="$(mktemp)"
trap 'rm -f "$out"' EXIT
set +e
dotnet run --no-build --project "$conformance_project" -- \
  --fixtures "$fixtures_dir" \
  --adapter "$pangloss_bin batch {grammar} {words} --out {output} --max-words all --morpher-settings {morpher}" \
  --capabilities phonology,morpher-settings \
  $include_pathological | tee "$out"
driver_exit="${PIPESTATUS[0]}"
set -e

if [ "$driver_exit" != "0" ] && [ "$driver_exit" != "1" ]; then
  # Pass through harness errors (2) and crashes/signals (e.g. 127, 134, 137, 139, 143).
  exit "$driver_exit"
fi

known_file="$(dirname "${BASH_SOURCE[0]}")/known-conformance-divergences.txt"
status_file="$conformance_dir/status.yaml"
python3 - "$out" "$known_file" "$driver_exit" "$status_file" "$fixtures_dir" <<'PY'
import json
import os
import re
import sys

out_path, known_path, driver_exit_str, status_path, fixtures_dir = sys.argv[1:6]
driver_exit = int(driver_exit_str)

ENTRY_RE = re.compile(r"^(\S+(?: \[variant [^\]]+\])?)(?:\s+(\S+))?$")
RUN_ID_RE = re.compile(r"^(\S+)(?: \[variant ([^\]]+)\])?$")
LINE_RE = re.compile(r"^\[(PASS|FAIL)\] (.+?) \(\d+ms\)(?: (.*))?$")
MISMATCH_RE = re.compile(r"^(\d+)/(\d+) word\(s\) mismatched\b")
EXPECT_CRASH_RE = re.compile(r"expect_crash:\s*true(?:\s+#.*)?")
EXPECT_CRASH_REASON = "expected crash, engine produced output"


def unquote_yaml_scalar(val):
    val = val.strip()
    if len(val) >= 2 and val[0] == '"' and val[-1] == '"':
        return json.loads(val)
    if len(val) >= 2 and val[0] == "'" and val[-1] == "'":
        return val[1:-1].replace("''", "'")
    return val


def load_status_reference_defect_counts(path):
    """Returns {(case, variant_or_none): count} of reference-defect rows in status.yaml."""
    if not os.path.isfile(path):
        return {}
    counts = {}
    items = []
    cur = None
    in_exc = False
    last_key = None
    with open(path, encoding="utf-8") as f:
        for raw in f:
            line = raw.rstrip("\r\n")
            if line.startswith("exceptions:"):
                in_exc = True
                continue
            if in_exc and line and not line[0].isspace() and not line.startswith("#"):
                break
            if not in_exc or not line.strip() or line.lstrip().startswith("#"):
                continue
            m = re.match(r"^  - ([a-z_]+):\s*(.*)$", line)
            if m:
                if cur is not None:
                    items.append(cur)
                last_key = m.group(1)
                cur = {last_key: unquote_yaml_scalar(m.group(2))}
                continue
            m = re.match(r"^    ([a-z_]+):\s*(.*)$", line)
            if m and cur is not None:
                last_key = m.group(1)
                cur[last_key] = unquote_yaml_scalar(m.group(2))
                continue
            if cur is not None and last_key is not None and line.startswith("      "):
                cur[last_key] = (cur[last_key] + " " + line.strip()).strip()
    if cur is not None:
        items.append(cur)
    for item in items:
        if item.get("kind") != "reference-defect":
            continue
        case = item.get("case")
        if not case:
            continue
        variant = item.get("variant") or None
        key = (case, variant)
        counts[key] = counts.get(key, 0) + 1
    return counts


def fixture_declares_expect_crash(root, case):
    """True when the fixture's words.yaml front matter declares expect_crash: true."""
    words_path = os.path.join(root, case, "words.yaml")
    if not os.path.isfile(words_path):
        return False
    with open(words_path, encoding="utf-8") as f:
        for raw in f:
            line = raw.rstrip("\r\n")
            if line.startswith("words:"):
                return False
            if EXPECT_CRASH_RE.fullmatch(line):
                return True
    return False


known = {}
if os.path.isfile(known_path):
    with open(known_path, encoding="utf-8") as f:
        for lineno, raw in enumerate(f, 1):
            line = raw.strip()
            if not line or line.startswith("#"):
                continue
            m = ENTRY_RE.match(line)
            if not m:
                print(
                    f"[run-conformance] error: malformed entry in {known_path}:{lineno}: {line!r}",
                    file=sys.stderr,
                )
                sys.exit(2)
            run_id, count_tok = m.group(1), m.group(2)
            if run_id in known:
                print(
                    f"[run-conformance] error: duplicate entry in {known_path}:{lineno}: {run_id!r}",
                    file=sys.stderr,
                )
                sys.exit(2)
            if count_tok is None:
                known[run_id] = None
            elif re.fullmatch(r"[1-9][0-9]*", count_tok):
                known[run_id] = int(count_tok)
            else:
                print(
                    f"[run-conformance] error: expected positive integer mismatch count in {known_path}:{lineno}: {line!r}",
                    file=sys.stderr,
                )
                sys.exit(2)

status_counts = load_status_reference_defect_counts(status_path)

fails = []
passes = []
with open(out_path, encoding="utf-8", errors="replace") as f:
    for raw in f:
        line = raw.rstrip("\r\n")
        m = LINE_RE.match(line)
        if not m:
            continue
        status, run_id, reason = m.group(1), m.group(2), (m.group(3) or "").strip()
        if status == "FAIL":
            fails.append((run_id, reason))
        else:
            passes.append(run_id)

if driver_exit == 1 and not fails:
    print(f"[run-conformance] error: driver exited 1 but no [FAIL] lines were parsed from driver output", file=sys.stderr)
    sys.exit(2)

problems = []
for run_id, reason in fails:
    rm = RUN_ID_RE.match(run_id)
    case, variant = (rm.group(1), rm.group(2)) if rm else (run_id, None)

    if reason == EXPECT_CRASH_REASON:
        if fixture_declares_expect_crash(fixtures_dir, case):
            continue
        if run_id in known and known[run_id] is None:
            continue
        problems.append(
            f"  UNEXPECTED expect_crash failure (words.yaml has no expect_crash: true and not in {known_path}): {run_id}"
        )
        continue

    if run_id in known:
        expected = known[run_id]
        if expected is None:
            problems.append(
                f"  UNEXPECTED failure reason for uncounted/expect_crash entry {run_id}: {reason!r} "
                f"(expected {EXPECT_CRASH_REASON!r}; record mismatch count if intended)"
            )
            continue
        mm = MISMATCH_RE.match(reason)
        if not mm:
            problems.append(
                f"  UNEXPECTED failure reason for {run_id}: {reason!r} (expected {expected} word mismatch(es))"
            )
            continue
        actual = int(mm.group(1))
        if actual > expected:
            problems.append(
                f"  REGRESSION {run_id}: got {actual} word(s) mismatched, expected {expected}"
            )
        elif actual < expected:
            problems.append(
                f"  STALE COUNT {run_id}: got {actual} word(s) mismatched, expected {expected}; "
                f"tighten {known_path}"
            )
        continue

    if (case, variant) in status_counts:
        allowed = status_counts[(case, variant)]
        mm = MISMATCH_RE.match(reason)
        if not mm:
            problems.append(
                f"  UNEXPECTED failure reason for status.yaml reference-defect run {run_id}: {reason!r} "
                f"(only word mismatches up to {allowed} are excused)"
            )
            continue
        actual = int(mm.group(1))
        if actual > allowed:
            problems.append(
                f"  REGRESSION {run_id}: got {actual} word(s) mismatched, "
                f"status.yaml has only {allowed} reference-defect row(s)"
            )
        continue

    problems.append(
        f"  UNEXPECTED failure (not in {status_path} or {known_path}): {run_id} ({reason})"
    )

for run_id in passes:
    if run_id in known and known[run_id] is not None:
        problems.append(
            f"  STALE COUNT {run_id}: passed with 0 word(s) mismatched, expected {known[run_id]}; "
            f"remove or update {known_path}"
        )

if problems:
    print(file=sys.stderr)
    print(f"[run-conformance] conformance divergence check failed:", file=sys.stderr)
    for p in problems:
        print(p, file=sys.stderr)
    sys.exit(1)

if driver_exit == 1:
    print(file=sys.stderr)
    print(
        "[run-conformance] every failure matches status.yaml reference-defect rows, "
        "expect_crash metadata, or local known divergences -- treating as pass.",
        file=sys.stderr,
    )
PY

if [ -z "$tree" ]; then
  echo "[run-conformance] checking declined rules (compare_declined.py)..." >&2
  python3 "$conformance_dir/scripts/compare_declined.py" --capabilities phonology -- "$pangloss_bin"
  echo "[run-conformance] checking why-not rows (PROTOCOL.md section 11)..." >&2
  python3 - "$fixtures_dir" "$pangloss_bin" <<'PY'
import json
import os
import subprocess
import sys
import tempfile

fixtures_dir, pangloss_bin = sys.argv[1:3]


def strip_comment(line):
    q = None
    esc = False
    for i, ch in enumerate(line):
        if esc:
            esc = False
            continue
        if q == '"' and ch == "\\":
            esc = True
        elif q:
            if ch == q:
                q = None
        elif ch in ('"', "'"):
            q = ch
        elif ch == "#":
            return line[:i]
    return line


def split_top(text, sep=","):
    parts, buf, depth, q, esc = [], [], 0, None, False
    for ch in text:
        if esc:
            buf.append(ch)
            esc = False
            continue
        if q == '"' and ch == "\\":
            buf.append(ch)
            esc = True
        elif q:
            buf.append(ch)
            if ch == q:
                q = None
        elif ch in ('"', "'"):
            buf.append(ch)
            q = ch
        elif ch in "{[":
            depth += 1
            buf.append(ch)
        elif ch in "}]":
            depth -= 1
            buf.append(ch)
        elif ch == sep and depth == 0:
            parts.append("".join(buf))
            buf = []
        else:
            buf.append(ch)
    if buf:
        parts.append("".join(buf))
    return parts


def parse_scalar(s):
    s = s.strip()
    if s in ("null", "~", ""):
        return None
    if s == "true":
        return True
    if s == "false":
        return False
    if len(s) >= 2 and s[0] == '"' and s[-1] == '"':
        return json.loads(s)
    if len(s) >= 2 and s[0] == "'" and s[-1] == "'":
        return s[1:-1].replace("''", "'")
    if s.startswith("{") and s.endswith("}"):
        out = {}
        inner = s[1:-1].strip()
        if inner:
            for item in split_top(inner):
                k, v = split_top(item, ":")[0], item[len(split_top(item, ":")[0]) + 1 :]
                out[parse_scalar(k)] = parse_scalar(v)
        return out
    if s.startswith("[") and s.endswith("]"):
        inner = s[1:-1].strip()
        return [parse_scalar(x) for x in split_top(inner)] if inner else []
    try:
        return int(s)
    except ValueError:
        return s


def parse_whynot_yaml(path):
    raw_lines = []
    with open(path, encoding="utf-8") as f:
        for raw in f:
            cleaned = strip_comment(raw.rstrip("\r\n")).rstrip()
            if cleaned.strip():
                raw_lines.append((len(cleaned) - len(cleaned.lstrip(" ")), cleaned.lstrip(" ")))

    def parse_block(idx, indent):
        if idx >= len(raw_lines) or raw_lines[idx][0] < indent:
            return None, idx
        if raw_lines[idx][1].startswith("- ") or raw_lines[idx][1] == "-":
            items = []
            while idx < len(raw_lines) and raw_lines[idx][0] == indent and (
                raw_lines[idx][1].startswith("- ") or raw_lines[idx][1] == "-"
            ):
                rest = raw_lines[idx][1][1:].lstrip(" ")
                item_indent = raw_lines[idx][0] + 2
                if not rest:
                    val, idx = parse_block(idx + 1, item_indent)
                    items.append(val)
                elif ":" in rest and not rest.startswith(("{", "[", '"', "'")):
                    key, val_str = rest.split(":", 1)
                    obj = {}
                    idx = assign_key(obj, key.strip(), val_str.strip(), idx + 1, item_indent)
                    while idx < len(raw_lines) and raw_lines[idx][0] >= item_indent and not raw_lines[idx][1].startswith("- "):
                        k, v = raw_lines[idx][1].split(":", 1)
                        idx = assign_key(obj, k.strip(), v.strip(), idx + 1, raw_lines[idx][0] + 1)
                    items.append(obj)
                else:
                    items.append(parse_scalar(rest))
                    idx += 1
            return items, idx
        obj = {}
        while idx < len(raw_lines) and raw_lines[idx][0] == indent:
            k, v = raw_lines[idx][1].split(":", 1)
            idx = assign_key(obj, k.strip(), v.strip(), idx + 1, indent + 1)
        return obj, idx

    def assign_key(obj, key, val_str, next_idx, min_indent):
        if val_str in (">-", ">", "|-", "|"):
            parts = []
            while next_idx < len(raw_lines) and raw_lines[next_idx][0] >= min_indent:
                parts.append(raw_lines[next_idx][1])
                next_idx += 1
            obj[key] = (" " if val_str.startswith(">") else "\n").join(parts)
            return next_idx
        if val_str == "":
            if next_idx < len(raw_lines) and raw_lines[next_idx][0] >= min_indent:
                val, next_idx = parse_block(next_idx, raw_lines[next_idx][0])
            else:
                val = None
            obj[key] = val
            return next_idx
        obj[key] = parse_scalar(val_str)
        return next_idx

    data, _ = parse_block(0, 0)
    return (data or {}).get("rows", [])


def subset_dict(want, got):
    if not isinstance(got, dict):
        return False
    return all(k in got and got[k] == v for k, v in want.items())


def failure_matches(want, got):
    if not isinstance(got, dict) or got.get("kind") != want.get("kind"):
        return False
    for key in ("hc_reason", "stem_name"):
        if key in want and got.get(key) != want[key]:
            return False
    if "environment" in want and not subset_dict(want["environment"], got.get("environment")):
        return False
    if "morphs" in want:
        gm = got.get("morphs")
        if not isinstance(gm, list) or len(gm) != len(want["morphs"]):
            return False
        if not all(subset_dict(w, g) for w, g in zip(want["morphs"], gm)):
            return False
    if "features" in want:
        gf = got.get("features")
        if not isinstance(gf, list):
            return False
        got_set = {(x.get("path"), x.get("required"), x.get("actual")) for x in gf if isinstance(x, dict)}
        for w in want["features"]:
            if (w.get("path"), w.get("required"), w.get("actual")) not in got_set:
                return False
    return True


def row_key(word, expect):
    return (word, json.dumps(expect, sort_keys=True, separators=(",", ":")))


whynot_files = []
for root, dirs, files in os.walk(fixtures_dir):
    dirs[:] = sorted(d for d in dirs if d != "calibration")
    if "whynot.yaml" in files:
        whynot_files.append(os.path.join(root, "whynot.yaml"))

passed = failed = pending = 0
problems = []
for wf in sorted(whynot_files):
    case_dir = os.path.dirname(wf)
    case_id = os.path.relpath(case_dir, fixtures_dir)
    grammar = os.path.join(case_dir, "grammar.xml")
    rows = parse_whynot_yaml(wf)
    asserted = [r for r in rows if r.get("status") == "asserted"]
    pending += len(rows) - len(asserted)
    if not asserted:
        continue
    if not os.path.isfile(grammar):
        print(f"[run-conformance] error: missing {grammar} for {wf}", file=sys.stderr)
        sys.exit(2)
    with tempfile.TemporaryDirectory() as td:
        qpath = os.path.join(td, "queries.jsonl")
        opath = os.path.join(td, "output.jsonl")
        with open(qpath, "w", encoding="utf-8") as qf:
            for r in asserted:
                qf.write(json.dumps({"word": r["word"], "expect": r["expect"]}) + "\n")
        res = subprocess.run([pangloss_bin, "why-not", grammar, qpath, opath], capture_output=True, text=True)
        if res.returncode != 0:
            print(f"[run-conformance] error: why-not exited {res.returncode} on {case_id}: {res.stderr.strip()}", file=sys.stderr)
            sys.exit(2)
        with open(opath, encoding="utf-8") as of:
            got_rows = [json.loads(line) for line in of if line.strip()]
    by_key = {}
    for g in got_rows:
        by_key[row_key(g.get("word"), g.get("expect", []))] = g
    for r in asserted:
        key = row_key(r["word"], r["expect"])
        got = by_key.get(key)
        if got is None:
            failed += 1
            problems.append(f"  MISSING {case_id} {r['word']}: no output row")
        elif got.get("result") == "unknown":
            failed += 1
            stop = got.get("stop") or {}
            problems.append(f"  UNKNOWN {case_id} {r['word']}: {stop.get('reason')} ({stop.get('note', '')})")
        elif got.get("result") != r.get("result"):
            failed += 1
            problems.append(f"  FAIL {case_id} {r['word']}: expected {r.get('result')}, got {got.get('result')}")
        elif r.get("result") == "rejected":
            wants = r["failure_any_of"] if "failure_any_of" in r else [r["failure"]]
            if any(failure_matches(w, got.get("failure")) for w in wants):
                passed += 1
            else:
                failed += 1
                problems.append(f"  FAIL {case_id} {r['word']}: failure mismatch\n    want: {wants}\n    got:  {got.get('failure')}")
        else:
            passed += 1

print(f"[run-conformance] why-not: {passed} passed, {failed} failed, {pending} pending", file=sys.stderr)
if problems:
    for p in problems:
        print(p, file=sys.stderr)
    sys.exit(1)
PY
fi
