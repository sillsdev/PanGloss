#!/usr/bin/env python3
"""Builds the fully defined variants of the 071 kat snapshot that the export round trip uses.

The 071 snapshot is underdefined (no phonemes r, n, s), which HC XML cannot express, so both variants add them;
`kat-278.json` also applies the edits of rust/crates/pg-cli/tests/generate_batch_target.rs.
"""
import json, copy, pathlib
here = pathlib.Path(__file__).parent
src = json.load(open(here / "../071/kat-snapshot.json"))

def add_phonemes(doc):
    for i, g in enumerate("rns"):
        doc["phonology"]["phonemes"].append({
            "guid": f"00000000-0000-0000-0000-0000000000a{i}", "name": g,
            "representations": [{"ws": "fx", "form": g}], "features": None, "basicIpaSymbol": None})
    return doc

kat = add_phonemes(copy.deepcopy(src))
json.dump(kat, open(here / "kat.json", "w"), indent=2); open(here / "kat.json", "a").write("\n")

d = add_phonemes(copy.deepcopy(src))
d["morphology"]["parserParameters"]["mergeMsas"] = False
entries = d["lexicon"]["entries"]
ranna = entries[1]
m2 = copy.deepcopy(ranna["msas"][0]); m2["guid"] = "00000000-0000-0000-0000-000000000044"
ranna["msas"].append(m2)
s2 = copy.deepcopy(ranna["senses"][0]); s2["guid"] = "00000000-0000-0000-0000-000000000045"; s2["msa"] = m2["guid"]
ranna["senses"].append(s2)
deriv = copy.deepcopy(entries[2])
deriv["guid"] = "00000000-0000-0000-0000-000000000070"
deriv["allomorphs"][0]["guid"] = "00000000-0000-0000-0000-000000000071"
deriv["allomorphs"][0]["forms"] = [{"ws": "fx", "form": "k"}]
deriv["msas"] = [{"kind": "derivational", "guid": "00000000-0000-0000-0000-000000000072",
    "from_part_of_speech": "00000000-0000-0000-0000-00000000000c", "to_part_of_speech": "00000000-0000-0000-0000-00000000000c"}]
deriv["senses"][0]["guid"] = "00000000-0000-0000-0000-000000000073"
deriv["senses"][0]["msa"] = "00000000-0000-0000-0000-000000000072"
entries.append(deriv)
json.dump(d, open(here / "kat-278.json", "w"), indent=2); open(here / "kat-278.json", "a").write("\n")
