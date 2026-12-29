#!/usr/bin/env python3
"""Sum the model's counts over words.txt: strategies added one by one, alone, and left out."""
from model import Parser, STRATEGIES
words = open("words.txt").read().split()
def row(on):
    s = dict(T=0, D=0, dead=0, N=0, tries=0, refused=0, cand=0, readings=0)
    for w in words:
        p = Parser(on); r = p.parse(w)
        for k, v in dict(T=p.compared, D=len(p.distinct), dead=len(p.distinct) - len(p.live), N=p.visits, tries=p.tries,
                         refused=p.refused, cand=p.candidates_checked, readings=len(r)).items():
            s[k] += v
    return s
print("| Strategies | D | dead | m | r | c | T | refused tries | candidates | readings |\n|---|---|---|---|---|---|---|---|---|---|")
def show(name, on):
    s = row(on)
    print(f"| {name} | {s['D']} | {100*s['dead']/s['D']:.0f}% | {s['N']/s['D']:.2f} | {s['tries']/s['N']:.2f} | {s['T']/max(s['tries'],1):.2f} | {s['T']} | {100*s['refused']/s['tries']:.0f}% | {s['cand']} | {s['readings']} |")
on = set(); show("none", on)
for k in STRATEGIES:
    on = on | {k}; show(f"+ {k}", on)
for k in sorted(STRATEGIES): show(f"only {k}", {k})
for k in sorted(STRATEGIES): show(f"all but {k}", set(STRATEGIES) - {k})
