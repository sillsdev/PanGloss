# 142: hc.dll checks a compound non-head root's stem name against the whole word's features; PanGloss checks it against the features of the member the root sits in

Kind: behavioural (C# defect, sillsdev/machine#663, owner ruling).
Status: temporary: remove when machine#663 lands (a member's stem name answers to the member), machine#677 and LT-22942 land (the member's stated form is read and chooses the stem), and the oracle pin moves. Then delete this entry. Upstream: sillsdev/machine#663 (open) and the suite case `edge-cases/compound-nonhead-stem-name` in sillsdev/fieldworks-parser-conformance, whose `words.yaml` records today's C# rows. Owner decisions 2026-12-07: machine#663 is a defect and PanGloss gives the answer a fixed Machine will give (option E, #884, as the case where nothing is known); the full rule below replaces E's blanket waiver (#939, sillsdev/machine#677, conformance fixtures fpc#138, FieldWorks LT-22942).

History: the first version of 142 (#888, the non-head's own features for both directions) shipped in v0.39.17 and was reverted in v0.39.18 (#904) because it lost North Sami genitive-stem first members; this entry replaces it and keeps the number.

Reference-defect rows: `edge-cases/compound-nonhead-stem-name`, `dangilii`, `dagilma`, `tavllupemrama`, `tavlupemraii`, `safpul`, `sofpemra`, `burpul`, `birpemra`, `badpemra`, `budpul`, `nadpul`, `nidpemra`, `radpemra`, `radpol`, `ridpemra`, `ridpul`, `rudpul`, `rudpol`, `edge-cases/compound-member-stated-plural`, `edge-cases/compound-member-stated-plural-head-first` (sillsdev/machine#663, #677; LT-22942). Each row is a temporary divergence from hc.dll; delete a case from this line when its row closes. The cargo gate grades these words on the rows' `intended`; the case's README states the rule for each word.

## What hc.dll does

`RootAllomorph.CheckAllomorphConstraints` tests every root allomorph's stem name against `word.SyntacticFeatureStruct`, the finished word's features, for head roots and compound non-head roots alike. For a non-head member that is the head's inflection, not anything the member carries. Required means some region subsumes (is contained in) those features; excluded means no other region does. Two effects:

- Excluded: a lexeme with stem-named allomorphs loses its default allomorph whenever the head's cell lies inside the stem name's region (`dangilii`, `tavlupemraii`; 157 word types in one real project).
- Required: a stem-named allomorph parses only when the head's cell happens to lie inside the region. A genitive-stem first member (`tavllu-`) parses under Gen/Acc/Loc/Com/Ill/Pl heads and fails under a Sg Nom or Sg Ill head (`tavllupemrama`), though the first member is a Cmp/SgGen form whatever the head's cell.

A compound rule cannot say what form its member takes in hc.dll. FieldWorks' `HCLoader` reads only the category and exception features of a rule's member MSAs (`HCLoader.cs` 1899-1917) and drops the member's `MsFeaturesOA`, although the data model holds it and XAmple's generator was written to read it (`FxtM3ParserToToXAmpleGrammar.xsl` 503-505, 651-656; dead there, LT-22942). Machine's own HC XML loader does carry `NonHeadRequiredHeadFeatures` (`XmlLanguageLoader.cs` 1187-1194): hc.dll uses it only to test that the member's features unify with the rule's, never to choose a stem. So an XML grammar that states a form gates the rule but leaves the stem choice to the head's whole word.

## What PanGloss does

A root answers to the features of the member it sits in.

- **Head** (and every word with no compound): the whole word's features, both directions, exactly as hc.dll.
- **Non-head**: the member's features are its entry's own, plus what the compound rule states for that member, plus what the member's own affixes add (the last term arrives with #905/#929, which is not merged; the data path is ready: the compound step unifies the rule's stated features into the member's own `syn_fs`).
- **Required** (a stem-named allomorph) passes if at least one of its regions is compatible (unifiable) with the member's features. An unstated feature is unknown, and unknown is compatible.
- **Excluded** (the default allomorph) is ruled out when the member's features lie inside (are subsumed by) another allomorph's region, as hc.dll does for the head.
- With nothing known about a bare non-head every allomorph passes: this is option E (#928), kept as the nothing-known case. Its blanket waiver is gone; it is not kept beside the rule.

### The re-check against earlier allomorphs (PanGloss#1819)

hc.dll also rejects a root allomorph when an earlier, non-free-fluctuating one of the same entry would be valid in its place (`Allomorph.cs` 133-157). There a stem-named allomorph and the default are never both valid on features, so the two never block each other. For a member that states too little to choose, both pass their own check, so an earlier allomorph blocks a later one only when it passes wherever the later one passes, however the unstated features are filled (decided by the conformance lead, 2026-12-28, as an application of the machine#663 ruling):

| Earlier | Used | The earlier one blocks when |
|---|---|---|
| stem-named | no stem name | a region of the earlier one contains the member's features; in practice never, because the used one's own excluded check has then already ruled it out |
| no stem name | stem-named | never, also where its environment holds |
| stem-named | stem-named | every region of the used one that is compatible with the member's features, taken together with them, lies inside a region of the earlier one (so the same stem name always blocks) |
| no stem name | no stem name | as hc.dll does |

The environment, co-occurrence, bound-root and excluded checks of the earlier allomorph still apply. Heads and plain words are as hc.dll. The rows are pinned by `pg-parse/tests/compound_nonhead_stem_name.rs` and by the suite case `edge-cases/compound-nonhead-stem-name`, whose README states the same rule. Pairs in free fluctuation are never compared, as in hc.dll.

The five cases, root TUM with default `tum` and `tim` (region number=pl):

| The non-head is | Known about it | `tim` | `tum` |
|---|---|---|---|
| bare, rule says nothing | nothing | allowed | allowed |
| bare, rule says plural | plural | allowed | ruled out |
| bare, rule says singular | singular | ruled out | allowed |
| own prefix marks plural (#929) | plural | allowed | ruled out |
| own prefix marks singular (#929) | singular | ruled out | allowed |

Rule-stated member features are a data path end to end: `MoStemMsa.MsFeaturesOA` of a compound rule's left/right MSA (fwdata import) -> `features` on the snapshot's compound-rule side (additive) -> folded into the rule's required feature structure for that member (the same structure HC XML's `NonHeadRequiredHeadFeatures` fills) -> the rule gates by unifiability, and the non-head's stem name is judged against the unified result. Only the non-head of an endocentric rule may state a form: on a head, or on either side of an exocentric rule (each side is the head in one half), the stated features would become the whole word's features. FieldWorks ignores them there (HCLoader.cs:1891-2035), so the compile does the same and reports the warning `grammar.compound-rule.side-features-ignored`, which names the rule and the side; the grammar still loads and parses as if nothing were stated. A member is found by the application number its root carries, so one allomorph used twice in a compound reads each member's own features. Analysis and synthesis (generation) share the check, so a rule that states the form generates one compound, and a silent rule generates one per compatible stem. `export-hc-xml` refuses a snapshot that states member features by name (`compound_member_features_unsupported`): carried as `NonHeadRequiredHeadFeatures` they would gate the rule but not choose the stem, so hc.dll would parse differently.

## Why

- XAmple precedent, for the required half only, and for endocentric compounds. FieldWorks' own XAmple generator (`FxtM3ParserToXAmpleLex.xsl` lines 864-883, FieldWorks 936ae91fe7) gives a stem-named allomorph a requirement for a stem-name affix, but waives it ("allow possibility of derivational affix or root compounding") when another root is on either side. Endocentric compound percolation (`FxtM3ParserToToXAmpleGrammar.xsl` lines 512-533) carries only the head's stem name to the word node. XAmple therefore checks nothing on a bare compound non-head. It does check an inflected member against that member's own template (lines 228-287), which is the shape this rule generalises. Checking against the member's own features is PanGloss's own rule (owner ruling), not XAmple's. Exocentric compounds (lines 550-575) percolate no stem name from either member; PanGloss keeps the whole-word check on whichever member HC treats as the head.
- The first attempt (PanGloss #888) required-matched the non-head against its own features and treated an unstated feature as absent. A bare non-head carries no case, so every stem-named allomorph was dead as a left member and 60 North Sami types were lost, with no way for the grammar to answer. Here unstated is unknown, and the grammar answers by stating the form on the rule.
- HermitCrab already tests a member against the rule's requirement by unifiability (`SynthesisCompoundingRule.cs:81`), so compatible-required is the same reading applied to the stem.
- Owner rulings on machine#663 (2026-12-07): option E, then the full rule, "assume it is the right solution and be proven wrong".

Cost: the grammar must state the form to get one stem. A rule that states nothing lets every allomorph of a non-head serve, so a word can gain readings through a shape GiellaLT does not list as a compound first member; generation yields one compound per allomorph.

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

The fixture states nothing about its members, so these rows are the nothing-known case. The case's further words, for the re-check below, are tabled in its README. Where a rule states the form the answers differ again; `pg-parse/tests/compound_member_features.rs` pins them (invented forms kal, tum, sop).

## C# site

`RootAllomorph.CheckAllomorphConstraints` (`RootAllomorph.cs` lines 56-93), called for every allomorph of the final word from `Morpher.IsWordValid`.

## Rust site

`pg-rules/src/validity.rs`, `earlier_stem_name_may_block` (the re-check, PanGloss#1819), `stem_name_scope` (picks the features and whether the member reading applies, by morph record: application 0 is the head root, every folded non-head record sits above it), `stem_name_required_for` and `stem_name_gate_reason`; `pg-rules/src/morph.rs`, `synth_compound_subrule` leaves the member's unified features on the consumed non-head. Compile: `pg-grammar/src/compile/compounding.rs` (`side_required_fs`); import: `pg-fwdata/src/extract/morphology.rs` (`compound_side`); export refusal: `hc_xml_export.rs`. A non-head not found in `non_heads()` falls back to the head rule. A guessed root uses the same scope as a real root (#889); it is always a head, so nothing changes for it.

Two edge cases (#889):

- **Guessed root.** hc.dll cannot reach a guessed non-head. `Morpher.ParseWord` guesses only when no word synthesised (`Morpher.cs` 248-262), and `LexicalGuess` clones the analysed word and sets `newWord.RootAllomorph = root` (`Morpher.cs` 593-663): the guess is the head root; any non-head already carries a real lexicon root from analysis. PanGloss's guessed-root branch calls the same `stem_name_scope` as real roots, so it would answer to the member if it were ever reached. `pg-parse/tests/compound_nonhead_stem_name.rs` (`guessed_head_root_keeps_the_whole_word_required_match`) pins the head case. No fixture: the case cannot arise.
- **One root in two members (X+X).** A non-head is found by the application number its root record carries, never by allomorph id alone; the old id-keyed fallback is gone. Each member answers to its own features. Pinned by `compound_member_features.rs` (`the_same_root_twice_gives_each_member_its_own_stated_form`, analysis and generation).

Pinning tests: `pg-parse/tests/compound_nonhead_stem_name.rs` (the fixture, an sme-shaped oblique first member, a head entry whose stem names stay enforced, and the re-check entries of #1819) and `pg-parse/tests/compound_member_features.rs` (the five rows, several regions, underspecified and partly overlapping features, two stem names, three members, left- and right-headed, an sme-like per-cell stem set, generation, controls; rows 4 and 5 are ignored until #929).

The fpc pin carries these rows (ce3e1c9), so no test injects fixture entries any more.
