#!/usr/bin/env python3
"""Check the model on random strings: all 32 switch settings agree; three guards removed on purpose must be caught."""
import random
import model
from itertools import combinations
from make_grammar import AFFIXES, NOUNS, VERBS
from model import Parser, STRATEGIES

random.seed(1228)
def word():
    parts = [random.choice([*NOUNS, *VERBS]) for _ in range(random.choice((1, 1, 2)))]
    for _ in range(random.randint(0, 4)):
        _, side, mat, _ = AFFIXES[random.choice([*AFFIXES])]
        parts = [mat] + parts if side == "pre" else parts + [mat]
    w = "".join(parts).replace("tk", "k")
    if random.random() < 0.3:                              # a slip of the pen
        i = random.randrange(len(w)); w = w[:i] + random.choice("aeiukstpnlm") + w[i + 1:]
    return w

class ShortKey(Parser):
    """Strategy 3 with a key that forgets which rules are used up."""
    def expand(self, state):
        if state[0] == "V":
            return super().expand(state)
        key = (state[0], state[1])
        if key not in self.table:
            self.table[key] = None
            self.table[key] = Parser.free(self, state)
        return self.table[key] or []

class ReadsOptionalAsPresent(Parser):
    """Strategy 2 read wrongly by the lexicon: an optional segment is taken as always there."""
    def lookup(self, form, cat):
        return super().lookup(tuple((s, False) for s, _ in form), cat)

class NoOptionalAtEdge(Parser):
    """Strategy 4 with a list that looks only at the last segment, not past an optional one."""
    def candidates(self, form, rules):
        return super().candidates(tuple((s, False) for s, _ in form), rules)

words = sorted({word() for _ in range(2000)})
on = set(STRATEGIES)
sets = [set(c) for n in range(6) for c in combinations(STRATEGIES, n)]
truth, parsed = {}, 0
for w in words:
    r = {tuple(Parser(s).parse(w)) for s in sets}
    assert len(r) == 1, w
    truth[w] = list(r.pop()); parsed += bool(truth[w])
print(f"{len(words)} strings, {parsed} with a reading, {sum(map(len, truth.values()))} readings; all {len(sets)} settings agree")
for broken in (ShortKey, ReadsOptionalAsPresent, NoOptionalAtEdge):
    wrong = [w for w in words if broken(on).parse(w) != truth[w]]
    print(f"{broken.__name__}: wrong on {len(wrong)}", (min(wrong, key=len), truth[min(wrong, key=len)], broken(on).parse(min(wrong, key=len))) if wrong else "")

# In grammar.xml the form alone tells which rules are used up, so ShortKey is never wrong there.
# A second suffix with the same shape breaks that.
AFFIXES["si2"] = ("near", "suf", "si", "N")
model.FREE.insert(0, "si2")
sample = [w for w in words if truth[w]][:60] + ["pilusi", "pilusisi", "nematsisi"]
wrong = [w for w in sample if ShortKey(on).parse(w) != Parser(on).parse(w)]
print(f"with a second suffix -si, ShortKey: wrong on {len(wrong)} of {len(sample)}", wrong[:1], Parser(on).parse("pilusisi"), ShortKey(on).parse("pilusisi"))
