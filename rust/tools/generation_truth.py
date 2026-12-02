#!/usr/bin/env python3
"""Grade parse engines against generation truth.

Truth for a word is the set of derivations whose forward synthesis, by the grammar's own rules, yields that surface. It is
built with `pangloss generate`: every root alone and with every ordered choice of up to --max-affixes distinct
morphological rules, so no engine's analysis shortcut decides what is right. An engine's analyses for a word are then
compared with it: `missing` are truth analyses the engine lacks, `extra` are analyses outside truth.

Scope: surfaces carry no morpheme boundaries, so a word containing `+` has no truth here and is skipped (counted).
Truth covers only derivations built from the affixes listed, so an analysis that needs more is reported as extra.

Usage:
    python generation_truth.py <pangloss-binary> <grammar.xml> <words.txt> name=engine.tsv [name=hc-propose.out ...]
        [--max-affixes N] [--show N] [--truth-out truth.tsv]

Each engine argument is a `pangloss batch` TSV (idx, word, count, status, signature list) or the output of
`hc-conformance --propose` run on a fixture whose words are all `expect_fail` (a word with no proposal has no analysis).
Only the morpheme part of each signature (before `|`) is compared, in the order the engine prints it.

Example (harness for the metathesis pairing work, PanGloss #392): see docs/research/optimization/metathesis-skipped-optional-pairings.md.
"""
import itertools
import re
import subprocess
import sys
from collections import defaultdict


def morphemes(grammar):
    text = open(grammar, encoding="utf-8").read()
    affixes = re.findall(r"<MorphologicalRule\b[^>]*>.*?<MorphemeId>([^<]*)</MorphemeId>", text, re.S)
    roots = re.findall(r"<LexicalEntry\b[^>]*>.*?<MorphemeId>([^<]*)</MorphemeId>", text, re.S)
    return roots, list(dict.fromkeys(affixes))


def generate(binary, grammar, root, affixes):
    out = subprocess.run([binary, "generate", grammar, root, *affixes], capture_output=True, text=True)
    return out.stdout.split() if out.returncode == 0 else []


def build_truth(binary, grammar, max_affixes):
    roots, affixes = morphemes(grammar)
    truth = defaultdict(set)
    for root in roots:
        for n in range(max_affixes + 1):
            for combo in itertools.permutations(affixes, n):
                for surface in generate(binary, grammar, root, list(combo)):
                    truth[surface].add("+".join([*combo, root]))
    return truth


def load_tsv(path):
    out = {}
    for line in open(path, encoding="utf-8"):
        f = line.rstrip("\n").split("\t")
        if len(f) >= 5 and f[2] != "STARTED":
            out[f[1]] = set() if f[4] == "-" else {x.split("|")[0] for x in f[4].split(";")}
    return out


def load_propose(path, words):
    out = {w: set() for w in words}
    cur = None
    for line in open(path, encoding="utf-8"):
        m = re.match(r"# --propose: .*word '(.*)' signature mismatch", line)
        if m:
            cur = m.group(1)
            out[cur] = set()
            continue
        m = re.match(r'\s+- signature: "(.*)"', line)
        if m and cur is not None:
            out[cur].add(m.group(1).split("|")[0])
    return out


def main(argv):
    args = [a for a in argv[1:] if not a.startswith("--")]
    opts = dict(a[2:].split("=", 1) for a in argv[1:] if a.startswith("--") and "=" in a)
    binary, grammar, wordfile, *engines = args
    max_affixes = int(opts.get("max-affixes", 1))
    show = int(opts.get("show", 40))
    words = [w.strip() for w in open(wordfile, encoding="utf-8") if w.strip()]
    truth = build_truth(binary, grammar, max_affixes)
    if "truth-out" in opts:
        with open(opts["truth-out"], "w", encoding="utf-8") as fh:
            for s in sorted(truth):
                fh.write(f"{s}\t{';'.join(sorted(truth[s]))}\n")
    graded = [w for w in words if "+" not in w]
    print(f"words {len(words)}, graded {len(graded)}, skipped with a boundary {len(words) - len(graded)}, "
          f"truth analyses {sum(len(truth.get(w, ())) for w in graded)}")
    data = {}
    for e in engines:
        name, path = e.split("=", 1)
        data[name] = load_tsv(path) if path.endswith(".tsv") else load_propose(path, words)
    union = {w: set().union(*[d.get(w, set()) for d in data.values()]) for w in graded}
    shown = 0
    totals = {n: [0, 0] for n in data}
    unreachable = 0
    for w in graded:
        t = set(truth.get(w, ()))
        unreachable += len(t - union[w])
        diff = {}
        for n, d in data.items():
            got = d.get(w, set())
            miss, extra = t - got, got - t
            totals[n][0] += len(miss)
            totals[n][1] += len(extra)
            if (miss & union[w]) or extra:
                diff[n] = {"missing": sorted(miss & union[w]), "extra": sorted(extra)}
        if diff and shown < show:
            shown += 1
            print(f"{w}: {diff}")
    print(f"truth analyses no listed engine finds: {unreachable}")
    for n, (miss, extra) in totals.items():
        print(f"{n}: missing {miss}, extra {extra}")


if __name__ == "__main__":
    main(sys.argv)
