# Word-level free translation

HermitCrab parses a word into morphemes and glosses. PanGloss does that too, and adds a layer that turns each parsed word into a short English free translation—entirely offline, with no language-specific translation rules and no LLM.

It compiles semantic operations directly from the FieldWorks project's own lexicon, parts of speech, and morphosyntactic feature catalog at load time, builds a language-independent `MeaningNode` tree from the stem outward, and realizes that tree in English. PanGloss only reads `.fwdata`; it never writes English translation data back into a project.

> **Status:** Experimental preview. See [`formats/INTERFACES.md`](formats/INTERFACES.md) for current stability labels. All linguistic examples below are invented.

## How it works

Word translation runs in four fixed stages so the source word's morpheme order never dictates English word order (see [ADR 0034](adr/0034-word-translation-rules-run-in-four-steps-inside-out.md)):

```
.fwdata / snapshot
  └─ compile time: POS + CatalogSourceId / FsFeatStruc (or gloss tag) ──► SemOp bundles
                                                                         + English irregular forms

parse result (morpheme pieces)
  └─ 1. Whole-word WfiGloss (opt-in) ───────────────────────────────────► WordGloss reading
  └─ 2. Inside-out complex-form match + derivational nesting
  └─ 3. Inflectional slot filling (who, whom, when, aspect, mood, not)
        ──► MeaningNode (Clause / Nominal / Modifier + Wrap)
  └─ 4. Three-tier English realization (English order + spelling rules) ──► readings (best first)
```

### A worked example

Take an invented verb `ka-tu-pila-sh` (`3PL-PST-hit-RECP`) in a project that has a complex-form entry linking `pila` ("hit") and `-sh` (`RECP`) with the sense **"fight"**:

1. **Compile time (`pg-grammar`):** PanGloss inspects each affix MSA's part of speech and feature structure (`FsFeatStruc`) or gloss abbreviation and stores compiled `SemOp` bundles on the lexicon catalog:
   - `ka-` → `[Person { Unspecified, Third }, LooseNumber { Plural }]`
   - `tu-` → `[Tense { Past }]`
   - `-sh` → derivational reciprocal
   - It also copies only the English irregular word forms needed by the project's glosses (here `fight` → past `fought`) from PanGloss's shipped table into the catalog.
2. **Matching (`pg-translate`):** Starting at the stem `pila` and walking outward, PanGloss finds the approved complex-form entry covering `[pila, -sh]`. That entry replaces both pieces with the head `"fight"`. Because `-sh` is covered, it is never realized again as *"each other"*.
3. **Composition (`pg-translate`):** Complex-form matches (`cover.entry.is_some()`) bypass `MeaningNode` (`node_read.rs`) and fill inflectional slots on the legacy `around_variants` → `english::phrase` path (`readings.rs`). Here `ka-` fills `3PL` (actor) and `tu-` fills `Past`. (Analyses without a complex-form match go through `MeaningNode`, described below.)
4. **English realization:** The realizer lays out the phrase in English order, chooses the pronoun `"they"`, and looks up the irregular past form `"fought"` in the catalog's shipped exception table:
   - Result: **`"they fought"`** (`source: "composed"` over the matched complex-form head `"fight"`, or `"entry"` when no outer inflection remains).

For a purely compositional example without a complex-form entry—say `ka-tu-mela` (`3PL-PST-sing`)—the pipeline builds a `MeaningNode::Clause` for `"sing"` with `3PL` and `Past`, looks up `sing` → `sang`, and outputs **`"they sang"`**.

### Inside `MeaningNode`

`MeaningNode` ([`rust/crates/pg-translate/src/meaning_node.rs`](../rust/crates/pg-translate/src/meaning_node.rs)) is a gloss-independent, recursive tree built from four variants:

- **`Clause`** — verbal or copular core (`pred`, `pivot`, `args`, `tam`, loose number/clusivity). `pred` supports inside-out `Valency` nesting (`Causative`, `Applicative`, `Reciprocal`, `Reflexive`, `Passive`) and `Derived` predicates.
- **`Nominal`** — nouns, proper names, nominalizations, and relativized nominals (`head`, `definiteness`, `number`, `owner`, stacked `cases`, `possessive_mark`).
- **`Modifier`** — adjectives, adverbs, participles, and ordinals (`head`, `degree`, `adverbial`).
- **`Wrap`** — outer operators layered around any node: `Modal`, `Evidential`, `ClauseLink` (switch reference), `Connegative`, `Honorific`, `Deictic`, `Redup`, `Pluractional`, `Discourse`, `Directional`, and `NegOuter`.

Participant arguments use `ArgSlot::Pron(PersonSpec)` today, with `ArgSlot::Node(Box<MeaningNode>)` reserved for embedded phrases and clauses.

Derivation composition currently handles up to one category-changing derivation (`MAX_DERIV_DEPTH = 1`), optionally combined with valence-changing operations (`MAX_VALENCY_PLUS_DERIV = true`). Deeper non-valence stacks or unmapped derivations fall back to a literal reading marked uncertain.

### Three-tier English realization

The realizer tracks how faithfully it rendered a `MeaningNode` (`RealizationTier`):

| Tier | Meaning | Output |
|---|---|---|
| `tier1-direct` | Core grammar expressed directly in English | Natural phrase (`"they sang"`, `"they fought"`) |
| `tier2-transparent` | Agreement/concord unmarked in English (e.g., noun class, concord containers) absorbed silently | Natural phrase; absorbed pieces logged in `explain` |
| `tier2-annotated` | Outer operator or contrast English cannot mark on the pronoun alone | Short wrapper or parenthetical (`"you (pl)"`, `"we (incl.)"`, `"we (excl.)"`, `"we (two)"`) |
| `tier3-fallback` | Unmapped tag, conflict, missing gloss, or unsupported derivation | Hyphenated literal reading marked `uncertain` |

English morphology comes from regular spelling rules in [`word_forms.rs`](../rust/crates/pg-translate/src/word_forms.rs) paired with irregular forms built from Wikidata lexemes (CC0-1.0) plus a small corrections file ([`data/word-forms/`](../rust/crates/pg-grammar/data/word-forms/)). At compile time, only the rows matching the project's English glosses are copied into the catalog; `pg-wasm` carries zero bytes of the full table.

## Resolution and precedence

PanGloss evaluates readings and returns all distinct texts (up to 32 readings per word):

1. **Human-approved `WfiGloss` (opt-in only)** — Enabled with `--include-wfi-glosses` (CLI) / `includeWfiGlosses: true` (`serve`, when the server was also started with `--include-wfi-glosses`). Approved wordform glosses from FieldWorks are placed ahead of all other readings with `source: "word-gloss"`, deduplicated and deterministic. Without this flag, `WfiGloss` entries are not loaded or emitted.
2. **Per-analysis candidate generation** — For each parse analysis:
   - **FieldWorks complex-form entries ([ADR 0035](adr/0035-a-combined-meaning-is-its-own-lexicon-entry.md))** — Starting from the stem and walking outward, the longest approved complex form matching consecutive pieces with none skipped replaces those pieces. Remaining inflection still applies around it (on the legacy `around_variants` → `english::phrase` path, bypassing `MeaningNode`).
     - Ambiguous or tied complex forms covering the exact same pieces are marked `uncertain: ["tie"]` and both entries are named in `explain`; file order never decides.
     - Adjacent identical derivational affixes count once and are recorded under `dropped` (`why: "repeated"`).
   - **`MeaningNode` composition** — Analyses without a complex-form match resolve remaining affixes via compiled `SemOp`s into a `MeaningNode` and realize it in English (`source: "composed"`, or `"entry"` for a bare stem/entry sense).
   - **Literal morpheme gloss fallback** — If any piece cannot be composed or mapped, the reading falls back to hyphenated glosses (`source: "literal"`) with `uncertain` (`literal`, `not-said`, `affix-order`, `tie`, `irregular-form`, or `ambiguous`). Unmapped inflectional pieces appear as bracketed markers (`[LABEL]`) rather than being silently dropped.
3. **Ordering after `WfiGloss`** — Non-`WfiGloss` readings are ranked by `(pieces, entry, sense, analysis)`: fewest pieces first across stems, then entry id, sense order, and analysis index (not strictly `entry` before `composed` before `literal`). Readings of the **same stem** that fall back to `literal` are omitted (and listed in `leftOut`) when another reading of that stem expresses every piece.

### Proper names (`--name`)

When a parsed entry's part of speech is `ProperNoun`, PanGloss keeps capitalization, skips English plural spelling rules and articles, and formats plural/dual as `(pl.)`/`(du.)` with possessive and case handling.

When a word does **not** parse at all (`analyses` is empty and status is `ok`), passing `--name` (or `name: true` in `serve`) emits its surface form unchanged with `source: "name"`.

### How each affix MSA gets its `SemOp`s

During grammar compilation (`rust/crates/pg-grammar/src/compile/sem_ops/resolve.rs`), each non-stem MSA is resolved in this precedence order:

1. **FieldWorks `CatalogSourceId` + `FsFeatStruc`** (`Msa::Inflectional` only, `resolve.rs`) — Exact `(feature, value)` catalog lookup, then value-only catalog lookup, then `FsSymFeatVal.gloss_abbreviation` via the standard tag parser (for portmanteau values, only when it resolves to a single unambiguous alternative: `alts.len() == 1`).
2. **Optional compile-time override map** — Exact whole-label map (`LabelOverrideMap`) when supplied by a host tool.
3. **Shipped POS-aware GOLD / UniMorph / Leipzig fallback table** — Parses standard English sense gloss labels separated by `.`, `-`, `_`, `:`, space, or `+` (including `/` syncretism, which produces ambiguous alternatives). Common lowercase English words (`all`, `pass`, `ins`, `com`, `abs`, `cont`, `comp`, `perf`), lone non-uppercase letters, and standalone Title-case words in that list are ignored as labels; mixed-case multi-part tags like `Sg+Nom` are accepted.
4. **Unmapped** — Records a compile warning (`MissingFwGloss` or `UnmappedTag`) so the translator falls back honestly rather than guessing.

If FieldWorks `FsFeatStruc` yields some `SemOp`s and the gloss fallback yields additional non-overlapping dimensions, PanGloss merges the extra dimensions while keeping `source: FwCatalogId`.

## What a FieldWorks project needs

PanGloss works best when a project populates FieldWorks' standard `CatalogSourceId` values. Here is the exact set read by [`fw_features.rs`](../rust/crates/pg-grammar/src/compile/sem_ops/fw_features.rs), [`sem_ops/mod.rs`](../rust/crates/pg-grammar/src/compile/sem_ops/mod.rs), and [`pg-translate/src/lexicon.rs`](../rust/crates/pg-translate/src/lexicon.rs).

### Parts of speech (`CatalogPos.catalog_source_id`)

| `CatalogSourceId` | Treated as | Fallback if blank (English name / abbr) |
|---|---|---|
| `Verb` | Verb | name ending `verb`; abbr `v`, `vt`, `vi` |
| `Noun` | Noun | name ending `noun`; abbr `n` |
| `ProperNoun` | Proper noun | name ending `proper noun`, or equal to `prop` or `proper`; abbr `nprop`, `prop`, `pn` |
| `Adjective` | Adjective | name ending `adjective`; abbr `adj` |
| `Adverb` | Adverb | name ending `adverb`; abbr `adv` |
| `Numeral` | Numeral | name ending `numeral` / `number`; abbr `num` |

*(Semantic label compilation in `sem_ops/mod.rs` uses `Verb`, `Noun`/`ProperNoun` — omitting `prop`/`pn` — and `Adjective`; `pg-translate` also classifies `Adverb`, `Numeral`, and `prop`/`pn`.)*

### Complex agreement containers (`FsComplexFeature` / `FsFeatStrucType`)

| `CatalogSourceId` (feature or type) | Role / behavior |
|---|---|
| `cSubjAgr` / `tSubjAgr` | Subject / actor (`Who`) |
| `cObjAgr` / `tObjAgr` | Object / patient (`Whom`) |
| `cPossessorAgr` / `tPossessorAgr` | Possessor (`Owner`) |
| `cErgAgr` / `tErgAgr` | Ergative argument (`Erg`) |
| `cAbsAgr` / `tAbsAgr` | Absolutive argument (`Abs`) |
| `cAdjAgr` / `tAdjAgr`, `cNounAgr` / `tNounAgr`, `cArtAgr` / `tArtAgr`, `cProAgr` / `tProAgr` | Transparent concord (absorbs `fCase`, `fNum`, `fGender`, `fClass`/`fBantu*`, `fDefiniteness`, `fPers`) |

### Closed features and symbolic values (`FsClosedFeature` / `FsSymFeatVal`)

| Feature `CatalogSourceId` | Recognized value `CatalogSourceId`s |
|---|---|
| `fPers` | `v1`, `v1Ex`, `v1Incl`, `v2`, `v3`, `v3Prox`, `v3Obv` |
| `fNum` | `vSg`, `vPl`, `vDual`, `vTrial`, `vPaucal` |
| `fGender` | `vMasc`, `vFem`, `vNeut` |
| `fClass` | `vAnim`, `vInanim`, `vHum` (any other `fClass`, `fBantuClass`, `fBantuSg`, `fBantuPl`, `fBantuMany` value is absorbed as transparent noun-class concord) |
| `fDefiniteness` | `vDefIdent` / `vDef`, `vIndef`, `vSpec`, `vNonSpec` |
| `fTense` | `vPst`, `vPret`, `vPres`, `vFut`, `vNonPst`, `vNonFut`, `vRemPst`, `vRecPst`, `vHodPst`, `vImmPst`, `vCloseFut`, `vRemFut`, `vFutPerf`, `vPstPerf`, `vRelPst`, `vRelPres`, `vRelFut` |
| `fAspect` | `vPerfv`, `vImpfv`, `vProg`, `vCont`, `vHab`, `vResultative`, `vIter`, `vFreq`, `vInchoa`, `vCess`, `vDist` |
| `fMood` | `vIndic`, `vDecl`, `vImpv` / `vImmImpv`, `vSubjnct`, `vCond`, `vOpt`, `vJuss`, `vInterog`, `vReal`, `vIrrealis`, `vPossbl`, `vOblig`, `vNec`, `vPermis`, `vProhib`, `vVolit`, `vDubit`, `vSpecu`, `vEvi`, `vQuot`, `vDeduct`, `vAssump`, `vAudit`, `vVis`, `vNonvis`, `vSensor` |
| `fPolarity` | `vMinus` (negation), `vPlus` (affirmative) |
| `fVoice` | `vAct`, `vPass` / `vPersPass` / `vSynthPass`, `vImpersPass`, `vAntiPass`, `vMid` / `vMedPass` |
| `fFocus` | `vAF`, `vPF`, `vGF`, `vIF` |
| `fSwitchRef` | `vSameSubjMrkr`, `vDiffSubjMrkr` |
| `fDeg` | `vPositive`, `vComp`, `vSup` |
| `fCase` | `vNom`, `vAcc`, `vErg`, `vAbs`, `vGen`, `vDat`, `vLoc` (maps to locative voice on `Verb`, locative case otherwise), `vAbl`, `vAll`, `vInst`, `vComit`, `vIll`, `vEss`, `vVoc`, `vBen`, `vParti`, `vIness`, `vElat`, `vTranslat`, `vEqua`, `vAbess`, `vObl` |

### Why blank `CatalogSourceId`s fall back

If a project's `CatalogSourceId` fields are blank:

- Complex agreement containers cannot be distinguished by role, and closed feature values produce no `CatalogSourceId` match.
- Resolution falls through to `GlossAbbreviation` (for values inside an `FsFeatStruc`) and the English sense gloss via the GOLD / UniMorph / Leipzig table.
- Where a project uses non-standard, prose, or missing affix glosses alongside blank `CatalogSourceId`s, those affixes stay `Unmapped` and words carrying them fall back to bare stem or hyphenated literal glosses marked `uncertain`.

### Lexicon checklist for authors

- Set `CatalogSourceId` on parts of speech, agreement containers, and morphosyntactic features/values whenever possible.
- Record non-predictable derived meanings as FieldWorks **complex-form entries** linked to their component entries/senses (marking the lexeme form abstract if the grammar already parses the word from its parts; see [ADR 0035](adr/0035-a-combined-meaning-is-its-own-lexicon-entry.md)).
- Keep English sense glosses concise and unambiguous (most frequent sense first).

## Using and inspecting it

### CLI: `pangloss parse`

```bash
# Basic free translation readings after the parse line
pangloss parse project.fwdata katupilash --translate

# Per-piece provenance (said / covered-by-entry / transparent-concord / dropped / not-said) and ties
pangloss parse project.fwdata katupilash --translate=explain

# Gloss-independent SemOp + MeaningNode IR as JSON (native/CLI only)
pangloss parse project.fwdata katupilash --translate=ir

# Treat an unparsed word as a proper name
pangloss parse project.fwdata Taro --translate --name

# Opt in to human-approved FieldWorks WfiGloss entries ahead of derived/composed readings
pangloss parse project.fwdata katupilash --translate --include-wfi-glosses
```

`--translate` cannot be combined with `--trace`, `--rule-costs`, or rejection-trace flags. On `parse` and `batch`, both `--name` and `--include-wfi-glosses` require `--translate` (on `serve` and `pack`, `--include-wfi-glosses` enables loading `WfiGloss` entries without `--translate`).

### CLI: `pangloss batch`

`batch --translate` requires `--analyses <path.jsonl>` and adds a `translation` object to each JSONL row in that sidecar file (`--out` writes the batch TSV):

```bash
pangloss batch project.fwdata words.txt --analyses out.jsonl --translate --out out.tsv
pangloss batch project.fwdata words.txt --analyses out.jsonl --translate=explain --name --include-wfi-glosses --out out.tsv
```

### Resident parser: `pangloss serve`

Pass `--include-wfi-glosses` at server startup if clients may request `WfiGloss` readings (otherwise `includeWfiGlosses: true` on a request silently returns no `WfiGloss` readings), then include `"analyses": true` and `"translation"` in `parse` requests:

```json
{"id":"1","op":"parse","word":"katupilash","analyses":true,"translation":true}
{"id":"2","op":"parse","word":"katupilash","analyses":true,"translation":"explain"}
{"id":"3","op":"parse","word":"katupilash","analyses":true,"translation":"ir"}
{"id":"4","op":"parse","word":"Taro","analyses":true,"translation":true,"name":true}
{"id":"5","op":"parse","word":"katupilash","analyses":true,"translation":true,"includeWfiGlosses":true}
```

See [`formats/serve-protocol.md`](formats/serve-protocol.md) (`parse` with `translation`) for the exact JSON response schema, error conditions, and `perAnalysis` / `leftOut` rules.

## What belongs where

| Data / behavior | Lives in | Notes |
|---|---|---|
| Word stems, senses, and English glosses | `.fwdata` | PanGloss only reads them |
| Derived/idiomatic meanings | `.fwdata` (complex forms) | Linked to component entries or senses ([ADR 0035](adr/0035-a-combined-meaning-is-its-own-lexicon-entry.md)) |
| POS, agreement containers, feature/value meanings | `.fwdata` (`CatalogSourceId`) | Optional GOLD/UniMorph/Leipzig fallback on gloss |
| Human-approved wordform glosses | `.fwdata` (`WfiGloss`) | Opt-in only via `--include-wfi-glosses` |
| Standard tag fallback table (`GOLD`/`UniMorph`/`Leipzig`) | PanGloss (`pg-grammar`) | Compile-time only; zero bytes in `pg-wasm` |
| English spelling rules & irregular word forms | PanGloss (`pg-translate`, `pg-grammar/data/word-forms/`) | Needed rows copied into catalog at compile time; CC0-1.0 Wikidata base + corrections |
| `MeaningNode` builder & English realizer | PanGloss (`pg-translate`) | General across all projects; no project- or word-specific rules |

## Design and future direction

The architecture and rationale are recorded in three ADRs:

- [ADR 0033 — A word translation shows the derived word, and a small general layer does the rest](adr/0033-word-translation-shows-the-derived-word.md)
- [ADR 0034 — Word translation rules run in four fixed steps, from the stem outward](adr/0034-word-translation-rules-run-in-four-steps-inside-out.md)
- [ADR 0035 — A meaning that comes from a combination is its own lexicon entry, linked to its parts](adr/0035-a-combined-meaning-is-its-own-lexicon-entry.md)
- [Design note — Word translation](design/word-translation.md) (detailed crate boundaries and slice history)

The longer-term aim is **whole-sentence translation** built on top of the same `MeaningNode` IR and recursive `ArgSlot::Node` slots (for example, embedded noun-phrase possessors and clause arguments). Ergative and absolutive slots (`erg`, `abs`) are already preserved on `Arguments` for future alignment realization.
