# 142: hc.dll checks a compound non-head root's stem name against the whole word's features; PanGloss waives the required match and excludes against the non-head's own

Kind: behavioural (C# defect, sillsdev/machine#663, owner ruling).
Status: temporary: remove when machine#663 lands and the oracle pin moves. Then delete this entry. Upstream: sillsdev/machine#663 (open) and the suite case `edge-cases/compound-nonhead-stem-name` in sillsdev/fieldworks-parser-conformance, whose `words.yaml` records today's C# rows. Owner decision 2026-12-07 (option E, #884): machine#663 is a defect; PanGloss gives the answer a fixed Machine will give.

History: the first version of 142 (#888, the non-head's own features for both directions) shipped in v0.39.17 and was reverted in v0.39.18 (#904) because it lost North Sami genitive-stem first members; this entry replaces it and keeps the number.

Reference-defect rows: none yet.

The suite has no `reference-defect` rows for this fixture. Until the conformance lead adds them, the cargo gate excuses `dangilii` and `dagilma` through `pangloss_expectations` in `rust/tools/oracle-conformance-known-divergences.json`, and `rust/tools/known-conformance-divergences.txt` keeps the fixture ID.

## What hc.dll does

`RootAllomorph.CheckAllomorphConstraints` tests every root allomorph's stem name against `word.SyntacticFeatureStruct`, the finished word's features, for head roots and compound non-head roots alike. For a non-head member that is the head's inflection, not anything the member carries. Two effects:

- Excluded: a lexeme with stem-named allomorphs loses its default allomorph whenever the head's cell lies inside the stem name's region (`dangilii`, `tavlupemraii`; 157 word types in one real project).
- Required: a stem-named allomorph parses only when the head's cell happens to lie inside the region. A genitive-stem first member (`tavllu-`) parses under Gen/Acc/Loc/Com/Ill/Pl heads and fails under a Sg Nom or Sg Ill head (`tavllupemrama`), though the first member is a Cmp/SgGen form whatever the head's cell.

## What PanGloss does

For a root that is a folded compound non-head:

- a required stem name is not enforced (the allomorph is not asked to match any region);
- an excluded stem name (another allomorph's region) is checked against the non-head's own features, the consumed non-head word's `syn_fs` as it entered the compound; the head's inflection is never in them.

Head roots and words with no compound are unchanged: the whole word's features, both directions.

## Why

- XAmple precedent, for the required half only, and for endocentric compounds. FieldWorks' own XAmple generator (`FxtM3ParserToXAmpleLex.xsl` lines 864-883, FieldWorks 936ae91fe7) gives a stem-named allomorph a requirement for a stem-name affix, but waives it ("allow possibility of derivational affix or root compounding") when another root is on either side. Endocentric compound percolation (`FxtM3ParserToToXAmpleGrammar.xsl` lines 512-533) carries only the head's stem name to the word node. XAmple therefore checks nothing on a compound non-head, neither required nor excluded. Checking excluded stem names against the non-head's own features is PanGloss's own rule (owner ruling), not XAmple's. Exocentric compounds (lines 550-575) percolate no stem name from either member; PanGloss keeps the whole-word check on whichever member HC treats as the head.
- The first attempt (PanGloss #888) required-matched the non-head against its own features. A bare non-head carries no case, so every stem-named allomorph was dead as a left member and 60 North Sami types were lost. Compound rules give the non-head part of speech only (`HCLoader.cs` 1899-1917), so there is no feature that could satisfy a region.
- Owner ruling on machine#663 (2026-12-07): option E.

Cost: the grammar cannot say which allomorph is the compound form, so every allomorph of a non-head may now serve, and a word can gain readings through a shape GiellaLT does not list as a compound first member (the lane sweep in the PR measures it).

## Words that change

| word (fixture `compound-nonhead-stem-name`) | hc.dll | PanGloss |
|---|---|---|
| `dangilii` (default allomorph, illative head) | no parse | `LST+GIL+ILL` |
| `dagilii` (stem-named allomorph, illative head) | parses | parses (unchanged) |
| `dagilma` (stem-named allomorph, head outside the region) | no parse | `LST+GIL+PX` |
| `dangilma`, `korgilii` | parse | parse (unchanged) |
| `tavllupemrama` (oblique first member, head outside the region) | no parse | parses |
| `tavlupemraii` (default first member, illative head) | no parse | parses |
| `tavllupemraii`, `tavlupemrama`, and head-root controls `kormonii` (no parse), `kormoii`, `kormoma` (no parse), `kormonma` | as PanGloss | unchanged |

## C# site

`RootAllomorph.CheckAllomorphConstraints` (`RootAllomorph.cs` lines 56-93), called for every allomorph of the final word from `Morpher.IsWordValid`.

## Rust site

`pg-rules/src/validity.rs`, `stem_name_scope` (picks the features and whether the required match applies by morph record: application 0 is the head root, every folded non-head record sits above it) and `stem_name_gate_reason`. A non-head not found in `non_heads()` falls back to the head rule. A guessed root uses the same scope (a guessed root is always a head today, so nothing changes for it).

Pinning test: `pg-parse/tests/compound_nonhead_stem_name.rs` (the fixture, an sme-shaped oblique first member, and a head entry whose stem names stay enforced).

At the next fpc pin bump (the suite then carries the `reference-defect` rows): drop the entry injection from `compound_nonhead_stem_name.rs`, delete the two `pangloss_expectations` rows for `dangilii` and `dagilma` in `oracle-conformance-known-divergences.json`, and replace the "Reference-defect rows: none yet" line above.
