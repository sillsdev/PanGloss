# The example grammar of the paper

An invented grammar, its word list, and a small model parser that counts states, visits, tries and comparisons. The words and affixes are invented; any likeness to a real language is accidental.

| File | What it is |
|---|---|
| `make_grammar.py` | the grammar as data; writes `grammar.xml` and `grammar-no-compounds.xml` (HermitCrab XML) |
| `words.txt` | 40 words, 33 of which have a reading |
| `model.py` | the model parser, with each strategy behind a switch. It is not PanGloss (note: Strategy 3 here illustrates full-state tabling, which PanGloss rejected after Aweti; PanGloss instead uses bounded local reuse: `ShapeGraph`, `SplitMemo`, `Twins`, and `RootSearchCache`) |
| `model-readings.tsv` | readings per word; the same for all 32 settings of the switches |
| `model-words.md` | the counts for the single words that the paper quotes, among them Table 2 |
| `totals.py`, `model-totals.md` | the counts over all 40 words |
| `check_model.py`, `check-model.txt` | 1,662 random strings under all 32 settings, and three guards removed on purpose |
| `parser-steps.tsv` | PanGloss 0.57.0: number of readings and counted steps per word |
| `csharp-output.txt`, `compare_csharp.py` | output of the C# HermitCrab and its comparison with the model |

**Run again** (Python 3, no packages, in this folder)

    python3 make_grammar.py
    python3 model.py nemakisakasi                          # Table 2 of the paper; model-words.md has eight words
    python3 model.py --readings words.txt > model-readings.tsv
    python3 totals.py > model-totals.md
    python3 check_model.py > check-model.txt
    dotnet tool install SIL.Machine.Morphology.HermitCrab.Tool --version 3.9.8 --tool-path csharp
    sed 's/^/parse /' words.txt > script.txt
    csharp/hc -i grammar.xml -s script.txt -o csharp-output.txt
    python3 compare_csharp.py csharp-output.txt
    pangloss batch grammar.xml words.txt --threads 1 --work-columns --out out.tsv

**Notes**

- A reading counts once per order of derivation, so *nematsi* has two: *ne-* or *-si* may be added first.
- The words contain no root twice, because PanGloss prints a repeated root only once.
- The C# program is the published tool, version 3.9.8. It prints forms without glosses, so the comparison script maps each form to its gloss, and reads a *ma* that stands where a root must be as *mat* without its *t*.
- The step counts with and without the required-slot test (42,422 and 42,826 in total) were made with the PanGloss environment variable `HC_RSL` set to `on` and `off`.
