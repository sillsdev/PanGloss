#!/usr/bin/env python3
"""Screen-ready scoreboard: one row per grammar against the screen bar.

Usage:
  python3 rust/tools/screen-scoreboard.py --config <grammars.json> --binary <pangloss> \
      [--out-dir <dir>] [--only name[,name]] [--timeout-s N] [--query-bytes-per-word N]

The config is a private file kept outside the repository. It lists the grammars, their
word-type sources and optional query files; nothing in this script names a grammar path.

  {
    "workdir": "/path/for/samples-and-raw-output",
    "timeout_s": 600,
    "memory_max": "8G",                       (optional, systemd-run MemoryMax)
    "grammars": [
      {"name": "tam", "role": "lane",        ("lane" or "vern")
       "grammar": "/path/tam.fwdata",
       "types": ["/path/a.weights.json", "/path/b.tsv"],  (json object keys, tsv column 1, or txt lines)
       "sample": 2000,                       (omit or 0: all types)
       "guess_false": false,                 (default false; true passes --guess=false, only for binaries before #1146)
       "query": "/path/queries.json",        (lane grammars: a pangloss.screen-queries file)
       "timeout_s": 600}                     (optional per-grammar override)
    ]
  }

Per grammar it runs, each under nice/ionice, an optional systemd-run memory cap and a hard
timeout (the whole process group is killed on expiry):
  1. plain `pangloss screen` (--threads 1): verdict counts, build and run seconds, peak RSS;
  2. `pangloss screen --query` when a query file is given: query status, refusals, output bytes;
  3. `pangloss batch` on the same words: soundness (a screen `no` on a word HermitCrab accepts);
  4. `pangloss serve` with one-word `screen` requests: per-word mean and p99 (the screen CLI
     writes no per-word timings; the serve session builds the screen once and keeps it).

Bar (docs: _briefs/pangloss/screen-ready-gate.md):
  1 Sound   0 `no` on words HermitCrab accepts
  2 Builds  build.status built (no whole-grammar refusal)
  3 Decides undecided <= 1% of words, shape.invalid excluded
  4 Fast    mean <= 1 ms, p99 <= 50 ms per word, build <= 5 s
  5 Small   peak RSS <= 1 GB
  6 Queries no budget.query-carriers / budget.query-answers, output <= --query-bytes-per-word
Precision (yes where HermitCrab rejects) is reported, not gated.
"""
import argparse
import json
import os
import resource  # noqa: F401  (wait4 returns rusage)
import signal
import subprocess
import sys
import time

MB = 1024 * 1024
BAR = {"undecided_frac": 0.01, "mean_ms": 1.0, "p99_ms": 50.0, "build_s": 5.0, "rss_mb": 1024.0}
QUERY_BUDGET_CODES = ("budget.query-carriers", "budget.query-answers")


def run_cmd(cmd, timeout_s, cwd, stdout_path=None, memory_max=None, stdin_data=None):
    """Run cmd under nice/ionice with a hard timeout. Returns dict(rc, wall_s, rss_mb, timed_out, err)."""
    wrapped = ["nice", "-n", "10", "ionice", "-c", "3"]
    if memory_max:
        wrapped = ["systemd-run", "--user", "--scope", "-q", "-p", f"MemoryMax={memory_max}"] + wrapped
    wrapped += cmd
    out = open(stdout_path, "wb") if stdout_path else subprocess.DEVNULL
    errp = os.path.join(cwd, "stderr.tmp")
    start = time.monotonic()
    with open(errp, "wb") as errf:
        p = subprocess.Popen(wrapped, cwd=cwd, stdout=out, stderr=errf, start_new_session=True)
        timed_out = False
        status = None
        ru = None
        while True:
            pid, status, ru = os.wait4(p.pid, os.WNOHANG)
            if pid:
                break
            if time.monotonic() - start > timeout_s:
                timed_out = True
                try:
                    os.killpg(p.pid, signal.SIGKILL)
                except ProcessLookupError:
                    pass
                _, status, ru = os.wait4(p.pid, 0)
                break
            time.sleep(0.05)
    if stdout_path:
        out.close()
    wall = time.monotonic() - start
    rc = os.waitstatus_to_exitcode(status)
    with open(errp, "rb") as f:
        err = f.read()[-400:].decode("utf-8", "replace")
    return {"rc": rc, "wall_s": wall, "rss_mb": ru.ru_maxrss / 1024.0, "timed_out": timed_out, "err": err}


def load_types(paths):
    seen, out = set(), []
    for path in paths:
        if path.endswith(".json"):
            with open(path, encoding="utf-8") as f:
                words = list(json.load(f).keys())
        else:
            words = []
            with open(path, encoding="utf-8") as f:
                for line in f:
                    line = line.rstrip("\n")
                    if line:
                        words.append(line.split("\t")[0])
        for w in words:
            if w and w not in seen:
                seen.add(w)
                out.append(w)
    return out


def sample(words, n):
    if not n or len(words) <= n:
        return words
    return [words[(i * len(words)) // n] for i in range(n)]


def read_summary(path):
    try:
        with open(path, encoding="utf-8") as f:
            return json.load(f)
    except (OSError, ValueError):
        return None


def serve_timing(binary, g, words, timeout_s, workdir, memory_max):
    """One-word screen requests against a resident serve session; client-side wall clock per word."""
    cmd = ["nice", "-n", "10", "ionice", "-c", "3", binary, "serve", "--project", g["grammar"]]
    if g.get("guess_false", False):  # legacy: --guess=false only for binaries before #1146
        cmd.append("--guess=false")
    if memory_max:
        cmd = ["systemd-run", "--user", "--scope", "-q", "-p", f"MemoryMax={memory_max}"] + cmd
    deadline = time.monotonic() + timeout_s
    p = subprocess.Popen(cmd, cwd=workdir, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                         stderr=subprocess.DEVNULL, start_new_session=True, text=True, bufsize=1)
    per_word, first_s, refused, error = [], None, None, None
    timed_out = False
    # A watchdog on the process group enforces the deadline even while a request blocks.
    import threading
    def kill():
        nonlocal timed_out
        timed_out = True
        try:
            os.killpg(p.pid, signal.SIGKILL)
        except ProcessLookupError:
            pass
    timer = threading.Timer(max(1.0, deadline - time.monotonic()), kill)
    timer.start()
    try:
        ready = p.stdout.readline()
        if '"ready"' not in ready:
            error = "serve did not start: " + ready.strip()[:200]
        else:
            for i, w in enumerate(words):
                t0 = time.monotonic()
                p.stdin.write(json.dumps({"id": str(i), "op": "screen", "words": [w]}) + "\n")
                line = p.stdout.readline()
                dt = time.monotonic() - t0
                if not line:
                    break
                ans = json.loads(line)
                if ans.get("type") != "result":
                    error = "serve answered " + line[:200]
                    break
                if i == 0:
                    first_s = dt
                    if ans.get("build", {}).get("status") != "built":
                        refused = ans.get("build", {}).get("reason") or ans.get("build", {}).get("status")
                        break
                else:
                    per_word.append(dt)
            try:
                p.stdin.write(json.dumps({"id": "x", "op": "shutdown"}) + "\n")
                p.stdin.close()
            except (BrokenPipeError, ValueError):
                pass
    finally:
        timer.cancel()
        try:
            os.killpg(p.pid, 0)
            alive = True
        except ProcessLookupError:
            alive = False
        if alive:
            time.sleep(1.0)
            try:
                os.killpg(p.pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
    try:
        _, _, ru = os.wait4(p.pid, 0)
        rss = ru.ru_maxrss / 1024.0
    except ChildProcessError:
        rss = None
    return {"first_s": first_s, "per_word_s": per_word, "refused": refused, "error": error,
            "timed_out": timed_out, "rss_mb": rss}


def pct(sorted_vals, q):
    if not sorted_vals:
        return None
    return sorted_vals[min(len(sorted_vals) - 1, int(q * len(sorted_vals)))]


def measure(binary, g, defaults, out_dir, args):
    name = g["name"]
    timeout_s = args.timeout_s or g.get("timeout_s") or defaults.get("timeout_s", 600)
    memory_max = defaults.get("memory_max")
    wd = os.path.join(out_dir, name)
    os.makedirs(wd, exist_ok=True)
    words = sample(load_types(g["types"]), g.get("sample", 2000))
    types_tsv = os.path.join(wd, "types.tsv")
    words_txt = os.path.join(wd, "words.txt")
    with open(types_tsv, "w", encoding="utf-8") as f:
        f.writelines(f"{w}\t1\n" for w in words)
    with open(words_txt, "w", encoding="utf-8") as f:
        f.writelines(f"{w}\n" for w in words)
    guess = ["--guess=false"] if g.get("guess_false", False) else []  # legacy: binaries before #1146 only
    r = {"name": name, "role": g.get("role", "vern"), "n": len(words), "timeout_s": timeout_s}

    # 1. plain screen
    rows, summ = os.path.join(wd, "rows.jsonl"), os.path.join(wd, "summary.json")
    for p in (rows, summ):
        if os.path.exists(p):
            os.remove(p)
    r["screen_run"] = run_cmd([binary, "screen", g["grammar"], types_tsv, "--threads", "1", *guess,
                               "--out", rows, "--summary-out", summ], timeout_s, wd, memory_max=memory_max)
    s = read_summary(summ)
    r["summary"] = s

    # 2. queries
    if g.get("query"):
        qrows, qsumm = os.path.join(wd, "rows-q.jsonl"), os.path.join(wd, "summary-q.json")
        for p in (qrows, qsumm):
            if os.path.exists(p):
                os.remove(p)
        r["query_run"] = run_cmd([binary, "screen", g["grammar"], types_tsv, "--threads", "1", *guess,
                                  "--query", g["query"], "--out", qrows, "--summary-out", qsumm],
                                 timeout_s, wd, memory_max=memory_max)
        r["query_summary"] = read_summary(qsumm)
        r["query_bytes"] = os.path.getsize(qrows) if os.path.exists(qrows) else None

    # 3. batch soundness
    btsv = os.path.join(wd, "batch.tsv")
    if os.path.exists(btsv):
        os.remove(btsv)
    r["batch_run"] = run_cmd([binary, "batch", g["grammar"], words_txt, *guess, "--threads", "4",
                              "--word-timeout-ms", "30000", "--out", btsv], timeout_s, wd, memory_max=memory_max)
    r["soundness"] = compare(rows, btsv, words)

    # 4. per-word timing
    t = serve_timing(binary, g, words, timeout_s, wd, memory_max)
    sv = sorted(t["per_word_s"])
    r["timing"] = {"first_s": t["first_s"], "timed_words": len(sv), "error": t["error"],
                   "timed_out": t["timed_out"], "refused": t["refused"],
                   "mean_ms": (sum(sv) / len(sv) * 1000) if sv else None,
                   "p99_ms": (pct(sv, 0.99) * 1000) if sv else None,
                   "max_ms": (sv[-1] * 1000) if sv else None}
    return r


def compare(rows_path, batch_path, words):
    if not (os.path.exists(rows_path) and os.path.exists(batch_path)):
        return None
    try:
        rows = [json.loads(l) for l in open(rows_path, encoding="utf-8")]
        batch = [l.rstrip("\n").split("\t") for l in open(batch_path, encoding="utf-8")]
    except (OSError, ValueError):
        return None
    if len(rows) != len(batch):
        return None
    viol = yes_rejected = yes = accepted = 0
    for r, b in zip(rows, batch):
        ok = len(b) > 4 and b[3] == "ok" and b[4] not in ("", "-")
        accepted += ok
        if r["outcome"] == "no" and ok:
            viol += 1
        if r["outcome"] == "yes":
            yes += 1
            yes_rejected += (not ok)
    return {"violations": viol, "yes": yes, "yes_but_hc_rejects": yes_rejected, "hc_accepted": accepted}


def judge(r, args):
    """PASS/FAIL/n-a per bar item plus the reasons."""
    s, g = r["summary"], {}
    items, why = {}, {}
    run = r["screen_run"]
    n = r["n"]
    built = bool(s) and s.get("build", {}).get("status") == "built"
    counts = (s or {}).get("counts", {})
    shape_invalid = (s or {}).get("noByReason", {}).get("shape.invalid", 0)
    undecided = counts.get("undecided", 0)
    decidable = max(1, n - shape_invalid)

    snd = r["soundness"]
    if snd is None:
        items[1], why[1] = "UNK", "batch gave no comparable output (rc=%s%s)" % (
            r["batch_run"]["rc"], ", timed out" if r["batch_run"]["timed_out"] else "")
    else:
        items[1] = "PASS" if snd["violations"] == 0 else "FAIL"
        why[1] = f"{snd['violations']} no on HC-accepted"
    if not s:
        items[2], why[2] = "FAIL", "no summary (rc=%s%s)" % (run["rc"], ", timed out" if run["timed_out"] else "")
    elif built:
        items[2], why[2] = "PASS", ""
    else:
        items[2], why[2] = "FAIL", "refused " + str(s.get("build", {}).get("reason"))
    frac = undecided / decidable
    if not s:
        items[3], why[3] = "FAIL", "no summary"
    else:
        items[3] = "PASS" if frac <= BAR["undecided_frac"] else "FAIL"
        why[3] = f"{undecided} undecided ({frac:.1%})"
        reasons = (s or {}).get("undecidedByReason", {})
        if reasons:
            why[3] += " " + ",".join(f"{k}={v}" for k, v in sorted(reasons.items(), key=lambda kv: -kv[1])[:3])
    t = r["timing"]
    build_s = ((s or {}).get("buildSeconds") or 0.0)
    fast_why = []
    ok = built
    if not built:
        fast_why.append("not built")
    if t["mean_ms"] is None:
        ok = False
        fast_why.append("no per-word timing" + (" (timed out)" if t["timed_out"] else ""))
    else:
        if t["mean_ms"] > BAR["mean_ms"]:
            ok = False
        if t["p99_ms"] > BAR["p99_ms"]:
            ok = False
        fast_why.append(f"mean {t['mean_ms']:.2f} ms p99 {t['p99_ms']:.1f} ms ({t['timed_words']} words)")
    if build_s > BAR["build_s"]:
        ok = False
    fast_why.append(f"build {build_s:.1f} s")
    items[4], why[4] = ("PASS" if ok else "FAIL"), "; ".join(fast_why)
    rss = max([x["rss_mb"] for x in (r["screen_run"], r.get("query_run")) if x] or [0])
    items[5] = "PASS" if rss <= BAR["rss_mb"] else "FAIL"
    why[5] = f"peak {rss:.0f} MB"
    if r["role"] != "lane" or "query_run" not in r:
        items[6], why[6] = "n/a", "no query set"
    else:
        qs = r.get("query_summary")
        if not qs:
            items[6], why[6] = "FAIL", "no query summary (rc=%s%s)" % (
                r["query_run"]["rc"], ", timed out" if r["query_run"]["timed_out"] else "")
        else:
            bad, refused = [], []
            for qn, q in (qs.get("queries") or {}).items():
                code = q.get("code")
                if q.get("status") == "refused":
                    refused.append(f"{qn}:{code}")
                for rs in (q.get("undecidedByReason") or {}):
                    if rs in QUERY_BUDGET_CODES:
                        bad.append(f"{qn}:{rs}")
                if code in QUERY_BUDGET_CODES:
                    bad.append(f"{qn}:{code}")
            per_word = (r.get("query_bytes") or 0) / max(1, n)
            too_big = per_word > args.query_bytes_per_word
            items[6] = "FAIL" if (bad or too_big) else "PASS"
            why[6] = f"{len(refused)} refused, {len(bad)} budget refusals, {r.get('query_bytes') or 0} bytes ({per_word:.0f}/word)"
            if not built:
                why[6] += "; grammar refused, every query undecided"
                items[6] = "FAIL"
    r["items"], r["why"] = items, why
    return r


def sec(x):
    return "-" if x is None else f"{x:.1f}"


def render(results, sha):
    lines = [f"Screen scoreboard, pangloss {sha}", ""]
    lines.append("| Grammar | n | Builds | yes / no / undecided | no on HC-accepted | build s | mean / p99 ms per word | peak RSS MB | queries (refusals; bytes) | precision (yes, HC rejects) |")
    lines.append("|---|---|---|---|---|---|---|---|---|---|")
    for r in results:
        s = r["summary"] or {}
        c = s.get("counts", {})
        built = s.get("build", {}).get("status") == "built"
        b = "built" if built else ("refused: " + str(s.get("build", {}).get("reason"))) if s else "no result"
        snd = r["soundness"]
        t = r["timing"]
        rss = max([x["rss_mb"] for x in (r["screen_run"], r.get("query_run")) if x] or [0])
        q = r["why"].get(6, "-") if r["items"][6] != "n/a" else "-"
        prec = f"{snd['yes_but_hc_rejects']}/{snd['yes']}" if snd else "-"
        lines.append("| {} | {} | {} | {}/{}/{} | {} | {} | {} / {} | {:.0f} | {} | {} |".format(
            r["name"], r["n"], b, c.get("yes", "-"), c.get("no", "-"), c.get("undecided", "-"),
            snd["violations"] if snd else "UNK", sec(s.get("buildSeconds")),
            "-" if t["mean_ms"] is None else f"{t['mean_ms']:.2f}",
            "-" if t["p99_ms"] is None else f"{t['p99_ms']:.1f}", rss, q, prec))
    lines += ["", "| Grammar | 1 Sound | 2 Builds | 3 Decides | 4 Fast | 5 Small | 6 Queries |", "|---|---|---|---|---|---|---|"]
    for r in results:
        it = r["items"]
        lines.append(f"| {r['name']} | " + " | ".join(it[i] for i in range(1, 7)) + " |")
    lines += ["", "Reasons:"]
    for r in results:
        for i in range(1, 7):
            if r["items"][i] in ("FAIL", "UNK"):
                lines.append(f"- {r['name']} item {i} {r['items'][i]}: {r['why'][i]}")
    return "\n".join(lines)


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--config", required=True)
    ap.add_argument("--binary", required=True)
    ap.add_argument("--out-dir")
    ap.add_argument("--only")
    ap.add_argument("--timeout-s", type=int)
    ap.add_argument("--query-bytes-per-word", type=float, default=2048.0,
                    help="output bound for the query item (bytes of rows per word)")
    args = ap.parse_args()
    with open(args.config, encoding="utf-8") as f:
        cfg = json.load(f)
    out_dir = args.out_dir or cfg.get("workdir") or "scoreboard-out"
    os.makedirs(out_dir, exist_ok=True)
    only = set(args.only.split(",")) if args.only else None
    sha = subprocess.run([args.binary, "--version"], capture_output=True, text=True).stdout.strip()
    results = []
    for g in cfg["grammars"]:
        if only and g["name"] not in only:
            continue
        print(f"[scoreboard] {g['name']} ...", file=sys.stderr, flush=True)
        r = judge(measure(args.binary, g, cfg, out_dir, args), args)
        results.append(r)
        with open(os.path.join(out_dir, "results.json"), "w", encoding="utf-8") as f:
            json.dump(results, f, indent=1, default=str)
    print(render(results, sha))


if __name__ == "__main__":
    main()
