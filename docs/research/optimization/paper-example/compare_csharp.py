#!/usr/bin/env python3
"""Compare the C# HermitCrab output (hc -i grammar.xml -s script -o FILE) with model-readings.tsv."""
import re, sys
from make_grammar import AFFIXES, NOUNS, VERBS
gloss = {**NOUNS, **VERBS, **{a[2]: a[0] for a in AFFIXES.values()}, "suli": "sing"}
model = {w: sorted(r.split(";")) if r != "-" else [] for w, r in (l.rstrip("\n").split("\t") for l in open("model-readings.tsv"))}
def key(morphs):
    # "ma" is the suffix TOP, or the root "mat" without its t: a root is needed exactly once per member
    out = [gloss[m] for m in morphs]
    return out
bad, seen = 0, {}
for block in re.split(r'Parsing "', open(sys.argv[1], encoding="utf-8-sig").read().replace("\0", ""))[1:]:
    word = block.split('"')[0]
    seen[word] = []
    for line in re.findall(r"Morphs: (.*)", block):
        morphs, roots = line.split(), {*NOUNS, *VERBS, "suli"}
        if "ma" in morphs and (not roots & set(morphs) or morphs.index("ma") < max(i for i, m in enumerate(morphs) if m in roots or i == 0)):
            morphs[morphs.index("ma")] = "mat"
        seen[word].append("+".join(key(morphs)))
for w, r in model.items():
    if sorted(seen.get(w, ["missing"])) != r:
        bad += 1; print("DIFFERENT", w, seen.get(w), r)
print(f"{len(model)} words, {sum(map(len, model.values()))} readings in the model, {sum(map(len, seen.values()))} in C#, {bad} words differ")
