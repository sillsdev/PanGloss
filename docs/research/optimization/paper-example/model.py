#!/usr/bin/env python3
"""A model parser for grammar.xml that counts what the paper's cost formula speaks about.

It is NOT PanGloss. It undoes the same rules by the same search, with each of the five
strategies behind a switch, and counts D, m, r and c.
usage: model.py WORD [WORD ...]      one table per word, strategies added one by one
       model.py --readings FILE      readings of every word, all strategies on and off
"""
import sys
from itertools import combinations
from make_grammar import AFFIXES, NOUNS, VERBS

ROOTS = {**{r: ("N", g) for r, g in NOUNS.items()}, **{r: ("V", g) for r, g in VERBS.items()}}
FREE = [k for k, a in AFFIXES.items() if a[3] == "N"] + ["+"]          # "+" is the compound rule
SLOTS = [("sa",), ("ta", "ku"), ("mi",)]                               # outermost first
REQUIRED = [False, True, False]
STRATEGIES = {2: "one stand-in", 1: "look ahead", 3: "once each", 4: "settle at load", 5: "cheap question first"}

class Parser:
    def __init__(self, on):
        self.on = on
        # Strategy 4: rows fixed at load. A rule is listed under the edge segment it needs.
        self.row = {}
        for k in AFFIXES:
            _, side, mat, _ = AFFIXES[k]
            self.row.setdefault((side, mat[0] if side == "pre" else mat[-1]), set()).add(k)

    # ---- forms: a tuple of (segment, optional) ----
    def undo_deletion(self, word):
        """Undo 't is lost before k': at each k a t may have stood."""
        places = [i for i, c in enumerate(word) if c == "k"]
        if 2 in self.on:
            return [tuple(x for c in word for x in ([("t", True), (c, False)] if c == "k" else [(c, False)]))]
        forms = []
        for n in range(len(places) + 1):
            for chosen in combinations(places, n):
                forms.append(tuple((x, False) for i, c in enumerate(word) for x in (("t", c) if i in chosen else (c,))))
        return forms

    def strip(self, form, mat, side):
        """All stems left when `mat` is taken from the edge; optional segments may be passed over."""
        seq, want = (form, mat) if side == "pre" else (form[::-1], mat[::-1])
        out = set()
        def go(i, j):
            if j == len(want):
                if any(not o for _, o in seq[i:]):
                    out.add(seq[i:] if side == "pre" else seq[i:][::-1])
                return
            if i == len(seq):
                return
            self.compared += 1
            if seq[i][0] == want[j]:
                go(i + 1, j + 1)
            if seq[i][1]:
                go(i + 1, j)
        go(0, 0)
        return sorted(out)

    def lookup(self, form, cat):
        """Roots of category `cat` that the form can spell. Costs one comparison per segment read."""
        found, live = [], {""}
        for seg, optional in form:
            self.compared += 1
            live = {p + seg for p in live if any(r.startswith(p + seg) for r in ROOTS)} | (live if optional else set())
            if not live:
                return []
        return sorted(p for p in live if p in ROOTS and ROOTS[p][0] == cat)

    # ---- the search ----
    def attempt(self, k, form):
        """Try to undo affix k. Returns the stems."""
        self.tries += 1
        _, side, mat, _ = AFFIXES[k]
        if 5 in self.on:
            stems = self.strip(form, mat, side)            # the edge first, nothing built yet
            if not stems:
                self.refused += 1
                return []
            self.compared += len(form)                     # now the full match and the copy
            return stems
        self.compared += len(form)                         # the full match reads the whole form
        before = self.compared
        stems = self.strip(form, mat, side)
        self.compared = before                             # already paid above
        self.refused += not stems
        return stems

    def candidates(self, form, rules):
        if 4 not in self.on:
            return rules
        rows = set()
        for side, seq in (("pre", form), ("suf", form[::-1])):
            for seg, optional in seq:                      # the edge segment, past optional ones
                self.compared += 1
                rows |= self.row.get((side, seg), set())
                if not optional:
                    break
        return [k for k in rules if k == "+" or k in rows]

    def expand(self, state):
        """All ways to finish from a state: a list of trails (tuples of morphs, inner to outer).

        Note: Strategy 3 here illustrates full-state tabling (which PanGloss rejected after the
        Aweti trial). In production, PanGloss uses bounded local sub-operation reuse instead:
        ShapeGraph, SplitMemo, Twins, and RootSearchCache.
        """
        if 3 in self.on:
            self.compared += len(state[1])                 # building the key reads the form once
            if state in self.table:
                return self.table[state]
        self.visits += 1
        self.distinct.add(state)
        ways = self.free(state) if state[0] == "N" else self.slots(state)
        self.live |= {state} if ways else set()
        if 3 in self.on:
            self.table[state] = ways
        return ways

    def free(self, state):
        _, form, used = state
        ways = [((r,),) for r in self.lookup(form, "N")]
        for k in self.candidates(form, [k for k in FREE if k not in used]):
            if k != "+":
                for stem in self.attempt(k, form):
                    ways += [w + ((k,),) for w in self.expand(("N", stem, used | {k}))]
                continue
            self.tries += 1
            splits = 0
            for i in range(1, len(form)):
                left, right = form[:i], form[i:]
                if all(o for _, o in left) or all(o for _, o in right):
                    continue
                firsts = self.lookup(left, "N") if 1 in self.on else None
                if firsts == []:                           # strategy 1: no root ends here
                    continue
                splits += 1
                inner = self.expand(("N", right, used | {"+"}))
                if firsts is None:
                    firsts = self.lookup(left, "N")
                ways += [w + (("+", f),) for w in inner for f in firsts]
            self.refused += not splits
        return list(dict.fromkeys(ways))                   # an optional segment at a split gives a trail twice

    def slots(self, state):
        _, form, at = state
        if at == len(SLOTS):
            return [((r,),) for r in self.lookup(form, "V")]
        ways = [] if REQUIRED[at] else list(self.expand(("V", form, at + 1)))
        for k in self.candidates(form, SLOTS[at]):
            for stem in self.attempt(k, form):
                ways += [w + ((k,),) for w in self.expand(("V", stem, at + 1))]
        return list(dict.fromkeys(ways))

    def parse(self, word):
        self.compared = self.tries = self.visits = self.refused = self.candidates_checked = 0
        self.table, self.distinct, self.live = {}, set(), set()
        self.forms = self.undo_deletion(word)
        readings = []
        for form in self.forms:
            trails = list(self.expand(("N", form, frozenset())))
            # strategy 1: a verb needs its tense suffix, and nothing can follow that suffix
            if 1 not in self.on or any(self.strip(form, AFFIXES[k][2], "suf") for k in SLOTS[1]):
                trails += self.expand(("V", form, 0))
            for t in trails:
                self.candidates_checked += 1
                morphs = synthesize(t)
                if morphs[0] == word:
                    readings.append(morphs[1])
        return sorted(readings)

def synthesize(trail):
    """Run a trail forwards: the spelling and the glosses in surface order."""
    form, gloss = trail[0][0], [ROOTS[trail[0][0]][1]]
    for step in trail[1:]:
        if step[0] == "+":
            form, gloss = step[1] + form, [ROOTS[step[1]][1]] + gloss
        else:
            g, side, mat, _ = AFFIXES[step[0]]
            form, gloss = (mat + form, [g] + gloss) if side == "pre" else (form + mat, gloss + [g])
    return form.replace("tk", "k"), "+".join(gloss)

def table(word):
    on, base = set(), None
    print(f"\n{word}")
    print("| Strategies in use | forms | D | dead | m | r | c | T | candidates | readings |\n|---|---|---|---|---|---|---|---|---|---|")
    for step in [None, *STRATEGIES]:
        if step:
            on = on | {step}
        p = Parser(on)
        readings = p.parse(word)
        assert base in (None, readings), (word, on)
        base = readings
        D, N = len(p.distinct), p.visits
        name = "none" if step is None else f"+ {step} {STRATEGIES[step]}"
        print(f"| {name} | {len(p.forms)} | {D} | {D - len(p.live)} | {N / D:.2f} | {p.tries / N:.2f} | {p.compared / max(p.tries, 1):.2f} | {p.compared} | {p.candidates_checked} | {len(readings)} |")
    print("alone: " + ", ".join(f"{s} {Parser({s}).run(word)}" for s in sorted(STRATEGIES)))
    print("all but: " + ", ".join(f"{s} {Parser(set(STRATEGIES) - {s}).run(word)}" for s in sorted(STRATEGIES)))
    print("readings: " + "; ".join(base))

Parser.run = lambda self, word: (self.parse(word), self.compared)[1]

if __name__ == "__main__":
    if sys.argv[1] == "--readings":
        for word in open(sys.argv[2]).read().split():
            results = {tuple(Parser(set(c)).parse(word)) for n in range(6) for c in combinations(STRATEGIES, n)}
            assert len(results) == 1, word
            print(word, ";".join(results.pop()) or "-", sep="\t")
    else:
        for word in sys.argv[1:]:
            table(word)
