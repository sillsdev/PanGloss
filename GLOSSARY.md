# Measuring parser changes

How PanGloss decides whether a parser change made parsing cheaper. The product language (wordforms,
backends, Dictionary packs and the rest) is in `CONTEXT.md`.

## Language

**Instruction comparison**:
Two builds of PanGloss parsing the same word list against the same grammar, compared by the
instructions each spends parsing.
_Avoid_: benchmark, timing run

**Parse-only count**:
The instructions a run spends parsing its word list, without what it spends loading the grammar.
_Avoid_: net count, total instructions
