#!/usr/bin/env python3
"""Compare two HermitCrab batch outputs by *analysis set*, not byte-for-byte.

We already gate on byte-identical signatures ("bit-perfect"). This tool answers a
softer, often more useful question: does each word get the *same set of parses*,
even if they come out in a different order (or with different duplicate counts)?

Batch TSV format (one word may appear on two lines: a STARTED sentinel then the
result):
    idx  word  time_ms  status  signature
where `signature` is a ';'-separated list of per-analysis parse strings, or '-'
for zero analyses. `status` is one of `ok`, `CAP` (the work cap fired; `signature`
is the partial, unconfirmed result reached before it did), `TIMEOUT`, or `SKIPPED`
(both report `signature` as '-').

A pair where either side's status is `SCREENED` or `NOTPARSED` was not parsed on that side. It is
counted as "not compared" and left out of every bucket and percentage. The exit code is 1 when no
pair was compared.

For every word present in both files we bucket each remaining pair into:
    IDENTICAL       signatures are byte-identical
    MULTISET_EQUAL  same analyses with same duplicate counts, only order differs
    SET_EQUAL       same *set* of analyses, but duplicate counts differ
    CAPPED          either side's status is CAP -- a partial result, not comparable
    STATUS_DIFF     status differs (e.g. ok vs TIMEOUT/SKIPPED)
    DIFFERENT       the analysis sets genuinely differ

A word is "parse-exact" if it is IDENTICAL, MULTISET_EQUAL, or SET_EQUAL and the
status matches -- i.e. we have the correct analysis and only ordering/dups differ.
CAPPED is neither parse-exact nor a genuine difference: a work-cap-exhausted
signature is a partial, unconfirmed snapshot, so comparing it proves nothing about
whether the two engines agree -- it is reported as its own category instead of
inflating either PARSE-EXACT or NOT-parse-exact.

Usage:
    python parse_compare.py <rust.tsv> <reference.tsv> [--show N] [--multiset]

    --show N    list up to N words from each non-parse-exact bucket (default 20)
    --work      also compare the work_steps column (batch --work-columns): print
                "MORE-WORK n" for words whose rust side spent more steps than the reference
    --multiset  treat differing duplicate counts as a real difference (SET_EQUAL
                pairs are then reported as DIFFERENT)
    --diff-out PATH  write "word<TAB>lost<TAB>gained" for every word whose readings differ
                (release-corpus-check.ps1 reads it); words capped on either side are skipped
"""
import sys
from collections import Counter

# A status that says nobody parsed the word, so the row holds nothing to compare.
NOT_PARSED = {"SCREENED", "NOTPARSED"}


def load(path):
    """word -> (status, signature) using the last (result) line for each word."""
    out = {}
    with open(path, encoding="utf-8") as fh:
        for line in fh:
            parts = line.rstrip("\n").split("\t")
            if len(parts) < 4:
                continue
            word, third = parts[1], parts[2]
            if third == "STARTED":
                continue
            status = parts[3]
            sig = parts[4] if len(parts) >= 5 else "-"
            out[word] = (status, sig)
    return out


def load_work(path):
    """word -> work_steps (the column after the signature) for result lines that carry one."""
    out = {}
    with open(path, encoding="utf-8") as fh:
        for line in fh:
            parts = line.rstrip("\n").split("\t")
            if len(parts) < 6 or parts[2] == "STARTED":
                continue
            try:
                out[parts[1]] = int(parts[5])
            except ValueError:
                pass
    return out


def analyses(sig):
    """Multiset (Counter) of analysis strings; '-'/'' means zero analyses."""
    if sig in ("-", ""):
        return Counter()
    return Counter(sig.split(";"))


def classify(a, b, strict_multiset):
    (sa, sga), (sb, sgb) = a, b
    if "CAP" in (sa, sb) and {sa, sb} <= {"CAP", "ok"}:
        # A capped signature is a partial, unconfirmed snapshot on whichever side hit the
        # cap -- even a byte-identical pair proves nothing, so this never lands in IDENTICAL.
        # CAP against TIMEOUT or SKIPPED is a real status change (a logical budget versus a
        # wall clock) and falls through to STATUS_DIFF.
        return "CAPPED"
    if sga == sgb and sa == sb:
        return "IDENTICAL"
    if sa != sb:
        return "STATUS_DIFF"
    ca, cb = analyses(sga), analyses(sgb)
    if ca == cb:
        return "MULTISET_EQUAL"  # only order differs
    if set(ca) == set(cb):
        return "DIFFERENT" if strict_multiset else "SET_EQUAL"
    return "DIFFERENT"


def write_reading_diff(path, rust, ref, common):
    """`--diff-out PATH`: one `word<TAB>lost<TAB>gained` row per word whose reading multiset differs
    (lost = readings only in the reference, gained = only in the first file). Words either side
    capped are skipped: a capped signature is partial, so it cannot show a lost reading."""
    with open(path, "w", encoding="utf-8", newline="\n") as fh:
        for w in sorted(common):
            (sr, gr), (sx, gx) = rust[w], ref[w]
            if "CAP" in (sr, sx):
                continue
            cr, cx = analyses(gr), analyses(gx)
            lost, gained = sum((cx - cr).values()), sum((cr - cx).values())
            if lost or gained or sr != sx:
                fh.write(f"{w}\t{lost}\t{gained}\n")


PARSE_EXACT = {"IDENTICAL", "MULTISET_EQUAL", "SET_EQUAL"}


def main():
    try:
        sys.stdout.reconfigure(encoding="utf-8")
    except Exception:
        pass
    args = [a for a in sys.argv[1:] if not a.startswith("--")]
    show = 20
    strict_multiset = "--multiset" in sys.argv
    if "--show" in sys.argv:
        show = int(sys.argv[sys.argv.index("--show") + 1])
        args = [a for a in args if a != str(show)]
    show_work = "--work" in sys.argv
    diff_out = None
    if "--diff-out" in sys.argv:
        diff_out = sys.argv[sys.argv.index("--diff-out") + 1]
        args = [a for a in args if a != diff_out]
    if len(args) != 2:
        print(__doc__)
        sys.exit(2)
    rust, ref = load(args[0]), load(args[1])

    common = rust.keys() & ref.keys()
    only_rust = rust.keys() - ref.keys()
    only_ref = ref.keys() - rust.keys()

    buckets = {k: [] for k in
               ("IDENTICAL", "MULTISET_EQUAL", "SET_EQUAL", "CAPPED", "STATUS_DIFF", "DIFFERENT")}
    compared = [w for w in common if not NOT_PARSED & {rust[w][0], ref[w][0]}]
    for w in compared:
        buckets[classify(rust[w], ref[w], strict_multiset)].append(w)

    n = len(compared)
    exact = sum(len(buckets[k]) for k in PARSE_EXACT)
    capped = len(buckets["CAPPED"])
    # CAPPED is excluded from both PARSE-EXACT and NOT-parse-exact: exact + capped + not_exact == n.
    not_exact = n - exact - capped
    print(f"rust     : {args[0]}")
    print(f"reference: {args[1]}")
    print(f"words in both: {len(common)}   only-in-rust: {len(only_rust)}   only-in-ref: {len(only_ref)}")
    print(f"not compared: {len(common) - n}")
    print("-" * 60)
    for k in ("IDENTICAL", "MULTISET_EQUAL", "SET_EQUAL", "CAPPED", "STATUS_DIFF", "DIFFERENT"):
        c = len(buckets[k])
        pct = 100.0 * c / n if n else 0.0
        print(f"  {k:<15} {c:>6}  ({pct:5.1f}%)")
    print("-" * 60)
    print(f"  byte-exact     {len(buckets['IDENTICAL']):>6}  ({100.0*len(buckets['IDENTICAL'])/n if n else 0:5.1f}%)")
    print(f"  PARSE-EXACT    {exact:>6}  ({100.0*exact/n if n else 0:5.1f}%)   "
          f"(identical + reorder-only + dup-count-only)")
    print(f"  CAPPED         {capped:>6}  ({100.0*capped/n if n else 0:5.1f}%)   "
          f"(work cap fired on rust and/or reference -- partial, not comparable)")
    print(f"  NOT parse-exact{not_exact:>6}  ({100.0*not_exact/n if n else 0:5.1f}%)   "
          f"(status or analysis-set differs, excludes CAPPED)")

    if show_work:
        wr, wx = load_work(args[0]), load_work(args[1])
        shared = wr.keys() & wx.keys()
        more = sorted(w for w in shared if wr[w] > wx[w])
        print(f"  MORE-WORK      {len(more):>6}  (of {len(shared)} words with a work column; "
              f"rust steps {sum(wr[w] for w in shared)} vs reference {sum(wx[w] for w in shared)})")
        for w in more[:show]:
            print(f"    {w}: rust {wr[w]} > ref {wx[w]}")

    if diff_out:
        write_reading_diff(diff_out, rust, ref, compared)

    for k in ("CAPPED", "STATUS_DIFF", "SET_EQUAL", "DIFFERENT"):
        ws = sorted(buckets[k])
        if not ws:
            continue
        print(f"\n=== {k} ({len(ws)}) ===")
        for w in ws[:show]:
            rs, rg = rust[w]
            xs, xg = ref[w]
            print(f"  {w}")
            print(f"    rust[{rs}]: {rg}")
            print(f"    ref [{xs}]: {xg}")
        if len(ws) > show:
            print(f"  ... and {len(ws) - show} more")

    if not compared:
        sys.exit(1)


if __name__ == "__main__":
    main()
