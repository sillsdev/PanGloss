#!/usr/bin/env python3
"""Writes a conformance words.yaml whose signatures are the Rust parse of the exported XML (rows: index word work status signatures)."""
import sys
name, tsv, words = sys.argv[1:4]
rows = {}
for line in open(tsv, encoding="utf-8"):
    f = line.rstrip("\n").split("\t")
    rows[f[1]] = f[4] if len(f) > 4 else "-"
print(f"# Replay of the exported HC XML for the {name} variant; signatures from PanGloss on that XML, checked against C# hc.dll.")
print(f"language: Export{name.replace('-', '').title()}")
print('inspired_by: ["synthetic export-hc-xml round trip"]')
print('sources: ["PanGloss issue 565"]')
print("requires: [phonology]")
VOICING = "pr_00000000-0000-0000-0000-000000000018"
SUFFIX = "mr_00000000-0000-0000-0000-000000000050_00000000-0000-0000-0000-000000000052"
RULES = {"kad": f"[{VOICING}]", "rannas": f"[{SUFFIX}]"}
print("words:")
for w in open(words, encoding="utf-8").read().split():
    sig = rows[w]
    print(f"  - word: {w}")
    print('    note: "Signature is the Rust parse of the exported XML."')
    if sig == "-":
        print("    expect_fail: true")
    else:
        print("    parses:")
        for s in sig.split(";"):
            print(f'      - signature: "{s}"')
            print(f"        rules: {RULES.get(w, '[]')}")
