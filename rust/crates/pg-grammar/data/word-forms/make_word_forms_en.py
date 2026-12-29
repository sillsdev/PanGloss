#!/usr/bin/env python3
"""English word-form exceptions from Wikidata lexemes (CC0).

    python3 -I make_word_forms_en.py EXTRACT/en.jsonl DUMP-DATE OUT.tsv [CORRECTIONS.tsv MERGED.tsv]
    python3 -I make_word_forms_en.py --rules TABLE.tsv MERGED.tsv FIXTURE.tsv

OUT is the Wikidata table alone. With the last two arguments it also writes MERGED: that table with
the corrections applied (dropped words first, then the rows that win). A word may be a phrase
("lie down"); a phrase is looked up whole, so the rules never apply to its parts.

The second use writes, for every word of the two tables and some words that reach the rarer rules,
what rule() gives for each form. A test holds the Rust copy of the rules to it; "~x" is word + "x".

EXTRACT/en.jsonl holds the lexemes of Wikidata's latest-lexemes.json.gz, one per line:
[lemma, category QID, claims, [[form, [feature QIDs]], ...]]. Standard library only.

A row is written only where the spelling rules below would give a different word. The rules are part
of the table's meaning: change them and make the table again (and raise RULES_VERSION).

Choosing between listed forms:
  1. Skip forms that are not lower-case a-z, and second-person past or participle forms (camest).
  2. Skip a lexeme's forms of one part of speech if its listed base form differs from its lemma
     (another spelling, such as colour under color).
  3. If the regular form is listed by any lexeme of that word and part of speech: no row.
  4. Otherwise: the first listed, in the order of the extract.
  5. Adjectives: where the rules say "more X"/"most X", a listed X-er/X-est is dropped.
"""
import json
import re
import sys

RULES_VERSION = 1
V = "aeiou"
CVC = re.compile(r"^(?:qu|[^aeiou]*)[aeiou][bdfgklmnprtz]$")
SLOTS = {"N": ["pl"], "V": ["3sg", "past", "pp", "ing"], "A": ["cmp", "sup"]}
CATEGORY = {"Q1084": "N", "Q24905": "V", "Q34698": "A"}
# These depend on person or are closed class: they belong in code, not in the table.
IN_CODE = {"be", "can", "may", "must", "shall", "will", "would", "could", "should", "might", "ought"}


def syll(w):
    n = len(re.findall(r"[aeiouy]+", w[1:] if w[0] == "y" else w))
    if w.endswith("e") and not w.endswith(("le", "ee")) and n > 1:
        n -= 1
    return n


def rule(w, s):
    cy = len(w) > 1 and w.endswith("y") and w[-2] not in V
    if s in ("pl", "3sg"):
        if re.search(r"(s|x|z|ch|sh)$", w):
            return w + "es"
        if cy:
            return w[:-1] + "ies"
        if s == "3sg" and len(w) > 1 and w[-1] == "o" and w[-2] not in V:
            return w + "es"
        return w + "s"
    dbl = CVC.match(w)
    if s in ("past", "pp"):
        if w.endswith("e"):
            return w + "d"
        if cy:
            return w[:-1] + "ied"
        if dbl:
            return w + w[-1] + "ed"
        if w.endswith("ic"):
            return w + "ked"
        return w + "ed"
    if s == "ing":
        if w.endswith("ie"):
            return w[:-2] + "ying"
        if w.endswith("e") and len(w) > 2 and not w.endswith(("ee", "oe", "ye")):
            return w[:-1] + "ing"
        if dbl:
            return w + w[-1] + "ing"
        if w.endswith("ic"):
            return w + "king"
        return w + "ing"
    end = {"cmp": "er", "sup": "est"}[s]
    n = syll(w)
    if n == 2 and w.endswith("le"):
        return w + end[1:]
    if n == 1 or (n == 2 and w.endswith("y")):
        if w.endswith("e"):
            return w + end[1:]
        if cy:
            return w[:-1] + "i" + end
        if dbl:
            return w + w[-1] + end
        return w + end
    return ("more " if s == "cmp" else "most ") + w


def slot_of(p, q):
    """The slot a Wikidata form fills, from its grammatical-feature items."""
    if p == "N":
        return "pl" if "Q146786" in q and "Q1861696" not in q else None
    if p == "A":
        return "cmp" if "Q14169499" in q else "sup" if "Q1817208" in q else None
    part = q & {"Q814722", "Q10345583", "Q1230649", "Q12717679"}
    past = q & {"Q1994301", "Q1392475", "Q442485"}
    present = q & {"Q192613", "Q3910936", "Q56682909"}
    second = "Q51929049" in q
    if "Q10345583" in q or "Q1923028" in q or (part and present):
        return "ing"
    if q & {"Q1230649", "Q12717679"} or (part and past):
        return None if second else "pp"
    if past:
        return None if second else "past"
    if "Q51929074" in q and "Q110786" in q:
        return "3sg"
    return None


def is_base(p, q):
    if p == "N":
        return "Q110786" in q and "Q1861696" not in q
    if p == "A":
        return q == {"Q3482678"}
    return q in ({"Q3910936"}, {"Q179230"})


def listed(extract):
    """(word, part of speech) -> slot -> forms in the order listed."""
    out = {}
    with open(extract, encoding="utf-8") as f:
        for line in f:
            lemma, category, _claims, forms = json.loads(line)
            p = CATEGORY.get(category)
            if not p or not re.fullmatch(r"[a-z]+", lemma):
                continue
            forms = [(text, set(q)) for text, q in forms]
            base = [text for text, q in forms if is_base(p, q)]
            if base and lemma not in base:
                continue
            slots = out.setdefault((lemma, p), {})
            for text, q in forms:
                s = slot_of(p, q)
                if s and re.fullmatch(r"[a-z]+", text) and text not in slots.setdefault(s, []):
                    slots[s].append(text)
    return out


def choose(w, s, forms):
    """The exception to store, or None when the rule is to be used."""
    r = rule(w, s)
    if r.startswith(("more ", "most ")):
        end = "er" if s == "cmp" else "est"
        forms = [x for x in forms if not (x.startswith(w[:max(2, len(w) - 1)]) and x.endswith(end))]
    if not forms or r in forms:
        return None
    return forms[0]


def table(extract):
    rows = {}
    for (w, p), slots in listed(extract).items():
        if p == "V" and w in IN_CODE:
            continue
        for s in SLOTS[p]:
            value = choose(w, s, slots.get(s, []))
            if value:
                rows[(w, s)] = value
    return rows


def read_corrections(path):
    """(version, words whose doubled-l rows are dropped, {(word, form): value})."""
    version, drop, rows = None, set(), {}
    with open(path, encoding="utf-8") as f:
        for line in f:
            if line.startswith("#"):
                m = re.search(r"version (\S+?)\.?(?:\s|$)", line)
                version = version or (m and m.group(1))
            elif line.startswith("en\t"):
                _, word, form, value, _reason = line.rstrip("\n").split("\t")
                if form == "drop-doubled-l":
                    drop.update(word.split(","))
                else:
                    rows[(word, form)] = value
    return version, drop, rows


def merge(rows, drop, corrections):
    out = {(w, s): v for (w, s), v in rows.items() if not (w in drop and v.startswith(w + "l"))}
    for (w, s), value in corrections.items():
        if " " not in w and value == rule(w, s):
            out.pop((w, s), None)
        else:
            out[(w, s)] = value
    return out


def write(path, header, rows):
    with open(path, "w", encoding="utf-8") as f:
        f.write(header)
        f.write("lang\tword\tform\tvalue\n")
        for (w, s), value in sorted(rows.items()):
            f.write("en\t%s\t%s\t%s\n" % (w, s, value))
    print(path, len(rows), "rows,", len({w for w, _ in rows}), "words")


# Words that reach the rules the tables' words may miss.
EDGES = """by cry dry day boy go do echo box buzz church wash panic picnic die toe see dye be age owe
play stop plan sit quit quiz equip yell yet little gentle simple happy yellow narrow clever big hot
fat red thin late wide free true shy gray easy angry quiet cruel idle able
\u00e9e caf\u00e9 na\u00efve""".split()


def write_rules(table_path, merged_path, out):
    words = set(EDGES)
    for path in (table_path, merged_path):
        with open(path, encoding="utf-8") as f:
            words.update(line.split("\t")[1] for line in f if line.startswith("en\t"))
    forms = [s for slots in SLOTS.values() for s in slots]
    with open(out, "w", encoding="utf-8") as f:
        f.write("word\t%s\n" % "\t".join(forms))
        for w in sorted(x for x in words if " " not in x):
            given = (rule(w, s) for s in forms)
            f.write("\t".join([w] + ["~" + g[len(w):] if g.startswith(w) else g for g in given]) + "\n")


def main(extract, date, out, corrections=None, merged=None):
    rows = table(extract)
    version = "en-wikidata-%s-rules%d" % (date, RULES_VERSION)
    source = "# source wikidata-lexemes dump-%s CC0-1.0; made by make_word_forms_en.py\n" % date
    write(out, "# PanGloss English word-form exceptions, version %s\n" % version + source, rows)
    if corrections:
        fixes, drop, fixed = read_corrections(corrections)
        head = "# PanGloss English word-form exceptions, version %s+%s\n" % (version, fixes)
        write(merged, head + source + "# corrections %s: written for this project\n" % fixes,
              merge(rows, drop, fixed))


if __name__ == "__main__":
    if sys.argv[1] == "--rules":
        write_rules(*sys.argv[2:5])
    else:
        main(*sys.argv[1:6])
