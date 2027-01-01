# XampleProjector

A version-pinned managed helper that opens a FieldWorks 9 project via LibLCM and produces the
same two real FieldWorks projections of it that PanGloss needs to measure XAMPLE-to-HC migration
differences: the HC XML (`HCLoader` + `XmlLanguageWriter`) and the XAMPLE control/dictionary/
grammar files (the same XSL transforms and GAFAWS step `M3ToXAmpleTransformer`/`XAmpleParser`
drive internally, replicated here because that class is `internal`). Both sides read the same
opened `LcmCache`, so they can never diverge on which project state they saw.

The tool exposes projection, authoring, mutation, and measurement subcommands. `inspect` (read-only phonology survey), `project` (full HC +
XAMPLE projection), and `--validate-capture` (portable, FieldWorks-free schema check) are the core
projection path. `author` backs a HermitCrab conformance fixture (`grammar.xml`) out into a
brand-new FieldWorks project via LibLCM, refusing every construct outside a documented supported
subset; `verify-parity` is a structural + HC-engine proof that `project` on an authored project
reproduces the fixture it came from. `mutate` applies a scripted LibLCM phoneme-inventory
counterfactual to a CLONE of a project, never the source; `parse` drives the real XAmple engine
(`XAmpleManagedWrapper`/`xample.dll`) over a project's already-generated XAMPLE files.

## Materializing the pilot witness

`Generate-PilotWitness.ps1` authors the `deep-optional-affix-nesting` grammar into a new
FieldWorks project, verifies the live HC counts, and then writes the resulting project and
writing systems under `conformance/edge-cases/deep-optional-affix-nesting/fieldworks` in the
conformance suite checkout. It derives the `remove-k-only` GUID and `base_sha256` from that author run, so
the mutation manifest never contains copied or hand-invented identity values.

Build the helper first, then run the script with the suite checkout that should receive the
witness (a commit to `sillsdev/fieldworks-parser-conformance`, not to this repo):

```powershell
& .\build.ps1 -Mode check
& .\Generate-PilotWitness.ps1 -SuiteDir $env:HC_CONFORMANCE_SUITE
```

The script refuses to overwrite an existing witness. Run it from this directory with
`-SuiteDir` omitted to use `HC_CONFORMANCE_SUITE`, or this repo's own `conformance` suite.

## Contract

Every producing mode writes a JSON response with `schemaVersion: 1`.

`inspect --project <path-to-.fwdata> --out <response.json>`:
```
{
  "schemaVersion": 1,
  "fieldWorksVersion": "9.3.10.1452",
  "sourcePath": "...", "sourceSha256": "<64 hex>",
  "projectName": "...", "activeParser": "HC" | "XAmple",
  "phonemes": [{ "guid", "representations": ["..."], "inboundReferences": [{ "guid", "class" }] }],
  "boundaryMarkers": [ ... same shape as phonemes ... ],
  "naturalClasses": [{ "guid", "name", "kind": "segments" | "features", "memberGuids": [...] }],
  "diagnostics": ["..."]
}
```

`project --project <path-to-.fwdata> --out-dir <dir> --database <name>` writes, into `<dir>`
(never `%TEMP%`, unlike the FieldWorks internals this replicates): `<database>.hc.xml`,
`<database>adctl.txt`, `<database>gram.txt`, `<database>lex.txt`,
`<database>XAmpleWordGrammarDebugger.xsl`, any GAFAWS intermediate files a POS-with-templates
pass produced, and `response.json`:
```
{
  "schemaVersion": 1, "mode": "project",
  "fieldWorksVersion": "...", "assemblyVersions": { "<dll>": "<file version>", ... },
  "sourcePath": "...", "sourceSha256": "<64 hex>", "database": "...",
  "generated": [{ "path", "sha256": "<64 hex>", "bytes" }],
  "hcLoadDiagnostics": [{ "kind", "message" }],
  "diagnostics": []
}
```
Every file in `generated` is described from its FINAL on-disk state after all writes complete
(some paths, e.g. the GAFAWS intermediate, are legitimately overwritten once per part-of-speech
that has slotted affix templates, so an early snapshot would go stale by the time the response is
written).

`author --grammar <grammar.xml> --out-dir <dir> --name <ProjectName> [--vernacular-ws <icu>]
[--xample-max-prefixes N] [--xample-max-analyses N]` parses and validates `grammar.xml` against the
supported subset below (refusing, exit 7, before ever touching LibLCM if anything falls outside it),
then creates `<out-dir>\<ProjectName>\<ProjectName>.fwdata` (+ `WritingSystemStore\*.ldml`) from it
and writes `<out-dir>\author-response.json`:
```
{
  "schemaVersion": 1, "mode": "author",
  "fieldWorksVersion": "...",
  "grammarPath": "...", "grammarSha256": "<64 hex>",
  "projectPath": "...", "projectSha256": "<64 hex>",
  "authored": { "<LCM class name>": <count>, ... },
  "unmapped": [ "<attribute/value ignored, with reason>", ... ],
  "guidMap": { "<fixture id>": "<lcm guid>", ... },
  "diagnostics": []
}
```
`guidMap` has one entry per created LCM object, keyed by the fixture id (or, for a `Slot`/
`AffixTemplate`, its `Name` text, or for a `MorphemeCoOccurrenceRule`/`AllomorphCoOccurrenceRule`,
`morphemeCoOccurrence[N]`/`allomorphCoOccurrence[N]` by document order -- the DTD gives none of
those elements an `id` attribute) that produced it: parts of speech, phonemes, natural classes
(segment-based), MPR features (as `ProdRestrict` possibilities), each `MorphologicalRule`'s
synthetic `LexEntry`, each subrule's `MoAffixAllomorph`, each `LexicalEntry`'s `LexEntry` and
allomorphs, each `Slot`'s `MoInflAffixSlot`, each `AffixTemplate`'s `MoInflAffixTemplate`, and each
co-occurrence rule's `MoMorphAdhocProhib`/`MoAlloAdhocProhib`. `unmapped` records attributes that
are read but have no FieldWorks equivalent (`Stratum@morphologicalRuleOrder`,
`Stratum@morphologicalRules`) rather than silently dropping them. After authoring, `author`
reconciles every construct `GrammarParser` produced against `guidMap`: anything parsed but never
authored refuses (exit 7, `author.unconsumed-construct`, naming the element and its id) rather than
producing a project silently missing it -- a parser addition with no matching authoring code fails
loudly instead of shipping a construct nobody can see is gone.

**Determinism.** Authoring the same `grammar.xml` twice produces two `.fwdata` files whose
`authored` counts and `guidMap` key sets are identical, and whose full text is identical once each
run's own `guidMap` guids are replaced by their fixture id and every remaining guid/timestamp is
blanked (LibLCM assigns every real guid randomly, and each object's `DateCreated`/`DateModified`
naturally differ by run) -- verified in `build.ps1 -Mode test`.

`verify-parity --engine-only --hc-xml <projected.hc.xml> --expect WORD=COUNT [--expect ...]` (#1234) is the HC-engine
check alone, for a witness that did not come from `author` (flexicon authors head features, stem names and multi-part affix
processes that `GrammarParser` refuses, and a `MoAffixProcess` where the guid check expects a `MoAffixAllomorph`). It reads
no `grammar.xml`, runs no `ParityStructure` check, opens no LCM project and takes no `--guid-map`; it loads the HC XML with
`XmlLanguageLoader`, builds `new Morpher(new TraceManager(), language)` and checks every `--expect`, with the same `WORD=skip`,
`resource-limit`, `infinite-loop` outcomes and budget flags as above. `--grammar` and `--guid-map` are refused (exit 2, naming the flag)
rather than ignored, a missing `--hc-xml` file exits 2, a wrong count or an HC XML Machine cannot load exits 8, and the report's
`mode` is `verify-parity-engine-only` with `engineAnalysisCounts` and `engineSummary` only. Plain `verify-parity` is unchanged.
Run it on Windows against the 9.3.10 pins; `parser-tests/EngineOnlyVerifyTests.cs` runs it on Linux against Machine 3.8.2 on the checked-in witness
`testdata/engine-only-witness/` (fpc `edge-cases/stem-name-restricted-root-allomorph`, projected from flexicon; plain `verify-parity` refuses its grammar.xml).

`verify-parity --grammar <grammar.xml> --hc-xml <projected.hc.xml> --guid-map <author-response.json>
--expect WORD=COUNT [--expect WORD=COUNT ...]` re-parses `grammar.xml`, loads the HC XML `project`
produced from the authored project (the SAME `HermitCrabInput`-shaped schema `XmlLanguageWriter`
writes -- see `Src\LexText\ParserCore\HCLoader.cs` for the loader and
`machine\src\SIL.Machine.Morphology.HermitCrab\XmlLanguageWriter.cs` for the writer, both
element-for-element compatible with the input DTD), and asserts. **Every structural expectation
below is derived from the re-parsed grammar.xml itself, never hardcoded to one fixture** -- this
command is meant to run against any grammar `author` can accept, not only the pilot fixture:
- rule/lex-entry/segment/slot counts and shapes match the fixture: each traced-back fixture
  subrule's `InsertSegments` text is compared exactly with the form author wrote plus the one
  morph boundary HCLoader adds at the attaching edge (prefix `f` -> `f+`, suffix `f` -> `+f`;
  `HCLoader.cs:1649`, `:1623`, circumfix halves `:1358-1360`, infix `+f+` `:1597`; the same code
  serves slot, derivational and enclitic rules). `author` therefore strips the fixture's own
  boundary (a suffix's leading `+`, a prefix's trailing `+`) before writing the allomorph form, and
  refuses a shape with any other `+`; a fixture boundary left in the form projected as `++a` and
  blocked boundary-sensitive phonological rules (tek-396). A doubled boundary fails parity even when
  counts match; the expected
  character-table representations are the fixture's own declared phoneme representations; the
  expected XAMPLE `lex.txt` `\lx ` record count is one per authored morph (every affix subrule
  plus every lexical entry allomorph);
- the produced `AffixTemplate`'s slot order, traced back to the fixture's own `MorphemeId`s via each
  produced rule's `Gloss` (the only trace an authored rule carries forward -- HCLoader never lets a
  fixture force its own literal `MorphemeId` onto the HC engine's `Morpheme.Id`, see `author`'s own
  Gloss-from-MorphemeId fallback below; rules that share one `Gloss` each claim one fixture rule with that gloss whose subrules match, in any order; the slot-order keys are glosses, so they cannot tell same-gloss rules apart), equals the fixture's suffix slots in declaration order followed by its prefix slots in declaration order
  -- **see "Slot ordering" below for which, and why**; `adctl.txt`/`gram.txt` are asserted non-empty;
- loading the HC XML with `SIL.Machine.Morphology.HermitCrab.XmlLanguageLoader.Load` and parsing with
  `new Morpher(new TraceManager(), language)` (the exact construction `conformance/PROTOCOL.md`
  section 8 pins every fixture's `expected.tsv` against -- no `Morpher` property is ever assigned)
  reproduces, for every `--expect WORD=COUNT` the caller supplies, exactly COUNT analyses of WORD; `--expect WORD=skip` instead expects Machine to refuse the word for a character outside the character table (the suite's SKIPPED).
  `--word-cpu-seconds N`, `--word-timeout-seconds N`, and `--max-memory-mb N` (all off by default) put each word's parse under a budget on a worker
  thread: a word that spends any set budget FAILS (exit 8) as "word X not verified", naming the budget that tripped and every word not reached, and never counts as a
  pass. `--word-cpu-seconds` measures per-word process CPU time (`Process.TotalProcessorTime` delta over the word's baseline, checked during polling and once more after completion), so wall-clock stalls on a loaded machine do not trip it while parallel threads spawned by Machine are counted; `--word-timeout-seconds` remains as an optional wall-clock safety cap. The report records `engineBudgetMode` (`none`, `cpu`, `wall`, `memory`, or `+`-joined) and per-word `engineWordCpuSeconds`. `--expect WORD=resource-limit` (needs one of the three) states that FieldWorks' shipped Machine cannot finish the word
  within the budget: it must hit the limit, is reported as its own outcome in `engineSummary` ("N verified, M skipped, K
  resource-limit"), and a word that finishes instead fails ("expected resource-limit ..., got N analyses"). Such words run last. `--expect WORD=infinite-loop` states that Machine throws `InfiniteLoopException` for the word (an epenthesis rule that feeds itself, `EpenthesisSynthesisRewriteSubruleSpec.cs:33`; fpc `expect_crash`): `verify-parity` catches it per word, reports it as its own outcome (`engineSummary` gains ", K infinite-loop"), and fails (exit 8) on one that was not expected, or on an expected one that finishes. The memory cap is managed-heap growth over a baseline taken after a full collection when the word starts (so earlier
  words are not charged to it), sampled every 50 ms, so it is approximate; it counts managed-heap growth only, so a search that grows native
  memory is stopped by `--word-timeout-seconds` alone; an `OutOfMemoryException` counts as over memory. If an aborted search
  does not stop within 5 s the run ends at once as not verified, because the engine it shares is no longer safe to use.
  **An analysis count is the one thing this command cannot derive from grammar.xml alone** -- only an
  oracle (or, for a fixture this tool owns outright, reasoning about its own designed semantics: see
  the `AllomorphCoOccurrenceRule` probe row below) knows the correct count for a word, so
  `verify-parity` refuses (exit 2, usage) if zero `--expect` flags are given rather than silently
  running the engine check over no words at all;
- **`--guid-map` is bound against the live authored project**, opened read-only via the same
  `LcmCache.CreateCacheFromExistingData` path `inspect`/`project` use (path read from the guid-map
  file's own `projectPath`, relative to that file's directory): every `guidMap` guid resolves to an
  object of the expected LCM class; the produced `AffixTemplate`'s `PrefixSlotsRS`/`SuffixSlotsRS`
  guid sequence equals the fixture's slot declaration order mapped through `guidMap`, per direction;
  each slot rule's `MoInflAffMsa.SlotsRC` contains exactly its own slot's guid; and each
  `LexicalEntry`'s `LexemeFormOA`/`AlternateFormsOS` guids match the documented allomorph ordering
  rule above. A `--guid-map` that resolves an id to the wrong object, a scrambled slot order, or a
  missing key is refused here, not silently accepted -- pinned by two deliberately-corrupted copies
  of the pilot's own `author-response.json` in `build.ps1 -Mode test` (swapped slot guids; an emptied
  `guidMap`), both asserted to exit 8.

On success it prints a JSON report (structural counts, `slotCount` and a `templateOrders` entry per AffixTemplate with its `slotOrder` and `slotOrderingRule`,
`guidMapVerifiedCount`, engine counts) to stdout and exits 0; on the first mismatch it exits 8
naming that mismatch.

`mutate --project <path-to-.fwdata> --request <request.json> --out-dir <dir>` applies a scripted
LibLCM phoneme-inventory counterfactual to a CLONE of the project, never the source. Request
(versioned):
```
{ "schemaVersion": 1, "caseId": "...", "baseSha256": "<64 hex of the source .fwdata>",
  "operations": [
    {"op":"remove_phoneme","guid":"...","assertRepresentations":["x"],"requireUnreferenced":true},
    {"op":"remove_all_phonemes","requireUnreferenced":true}
  ] }
```
In order:
1. Hashes the source `.fwdata` and compares it to `baseSha256` (mismatch: exit 10
   `mutation.source-digest-mismatch`).
2. Clones the WHOLE project directory (including `WritingSystemStore`) to a fresh directory under
   `--out-dir`; every later step touches only the clone. At the very end, the source is hashed
   again and compared to the first hash (mismatch: exit 10 `mutation.source-modified`).
3. Resolves each `remove_phoneme` guid exactly once against the clone's first phoneme set (missing:
   exit 9 `mutation.unknown-target`; the same guid named twice across operations: exit 9
   `mutation.duplicate-target`; `assertRepresentations` mismatched against the phoneme's own
   `CodesOS[*].Representation`, in order: exit 9 `mutation.representation-mismatch`).
   `remove_all_phonemes` targets every phoneme in that same set. Zero resolved targets: exit 9
   `mutation.no-targets`.
4. For every target whose operation set `requireUnreferenced`, walks `ICmObject.ReferringObjects`;
   any referrer (of any kind -- natural classes, environments, rules, ...) refuses the WHOLE
   request (exit 9 `mutation.referenced-phoneme`, naming each referrer's class, guid, and
   `ShortName`) and deletes nothing. A referrer on a target whose op did NOT set
   `requireUnreferenced` does not block, but is still recorded in the response's
   `inboundReferences` for transparency.
5. Deletes every target inside one `NonUndoableUnitOfWorkHelper.Do`, flushes
   (`IUndoStackManager.Save()`), disposes the cache, then REOPENS the clone and verifies by
   re-reading it: every target guid is gone and the phoneme-set count dropped by exactly the number
   deleted (else exit 10 `mutation.deletion-unverified`).

Response `mutation-response.json`:
```
{ "schemaVersion": 1, "mode": "mutate", "caseId": "...", "baseSha256": "<64 hex>",
  "materializedSha256": "<64 hex, of the clone's .fwdata after reopen>",
  "materializedProjectPath": "<relative to --out-dir>",
  "removed": [{"guid": "...", "representations": ["..."]}],
  "inboundReferences": [{"targetGuid": "...", "referrerGuid": "...", "referrerClass": "..."}],
  "reopened": true, "deletedCount": 0, "diagnostics": [] }
```
`--validate-capture` accepts `mode: "mutate"`.

### Comparing XAMPLE outputs across a mutation: never byte-identical, and that's expected

Projecting a base project and its phoneme-mutated clone (`project` run twice, once per project)
never produces byte-identical `adctl.txt`/`gram.txt`/`lex.txt`: every object the M3 dump writes is
named by its raw LibLCM **hvo**, and deleting one phoneme record shifts every later object's hvo
within that clone's own load session. This is baked in by a FieldWorks XSL parameter, not something
this tool introduces: `Src\Transforms\Application\FxtM3ParserToXAmpleADCtl.xsl:39` sets
`bMorphnameIsMsaId` to `y` by default, and every place that parameter is read
(`FxtM3ParserToXAmpleADCtl.xsl:217,268,284,305`) writes the referenced MSA's own hvo (`@dst`/`@Id`)
verbatim instead of its gloss text; `FxtM3ParserToXAmpleLex.xsl`'s `\lx`/`\wc`/`\a ... {}` fields and
`FxtM3ParserToToXAmpleGrammar.xsl`'s rule bodies do the same unconditionally. The hvo itself comes
from `SIL.LCModel.DomainServices.M3ModelExportServices.cs`, where every M3-dump `Id`/`dst` attribute
is written as `object.Hvo` -- a plain in-memory sequence number LibLCM assigns per load session, not
a stable identifier.

So **a base-vs-mutant XAMPLE-file comparison must be hvo-blind, or must go through `parse`'s own
`msaGuid`** (a real LCM guid, stable across a file-copy clone even though the hvo it is resolved
from is not -- see `parse`'s own doc below), never raw byte-identity:
- `build.ps1`'s `Get-HvoBlindLines`/`Test-XampleFilesEquivalentIgnoringHvoRenumbering` blind only
  the token shapes measured to actually carry an hvo (an identifier+hvo token from the closed
  `XAmpleTemplateVariables.xsl` prefix set, an `(hvo_slotIndex)` pair, `\lx`/`\wc`/`\a ... {hvo}` in
  `lex.txt`, and the like) -- never every digit, which would also erase a real regression in a
  `\maxp`/`\maxs`/`\maxi`/`\maxr`/`\maxn`/`\maxnull` cap or a count.
- `parse`'s own multiset comparison (`Get-AnalysisSignatures`, keyed on `msaGuid`) is the
  guid-based cross-check: it is verified for both `mutate` live-proof cases
  (`remove-k-only`, `empty-phoneme-inventory`).

`parse --project <path-to-.fwdata> --project-dir <dir with <db>adctl.txt/gram.txt/lex.txt>
--database <name> --words <file, one per line> --out <response.json> [--max-analyses N]
[--max-prefixes N] [--max-suffixes N] [--max-infixes N] [--max-roots N] [--max-interfixes N]
[--max-nulls N]` drives the real XAmple engine (`XAmpleManagedWrapper.XAmpleWrapper` ->
`xample.dll`, resolved via the `SetDllDirectory` search path `Program.Main` already sets up) over a
project's already-generated XAMPLE files. `--project` is required, not merely accepted: parsing a
`Morph`'s `MoForm`/`MSI` `DbRef` hvo the way
`SIL.FieldWorks.WordWorks.Parser.XAmpleParser.ProcessParseResults`/`TryCreateParseMorph` do
(`Src\LexText\ParserCore\XAmpleParser.cs:178-331`) needs a live `ICmObjectRepository`, and an hvo is
only stable within the ONE `LcmCache` session that assigned it -- so every morph is reported by its
LCM **guid** (`msaGuid`), not the bare hvo the XML carries, and that guid is what makes a parse
against one project comparable to a parse against a cloned/mutated copy of it.

**Every `<XAmple>` cap except `MaxAnalysesToReturn` is baked into `adctl.txt`'s own `\maxp`/`\maxi`/
`\maxs`/`\maxr`/`\maxn`/`\maxnull` control lines at author/project time**
(`FxtM3ParserToXAmpleADCtl.xsl:130-134` for `\maxp`/`\maxi`/`\maxs`/`\maxr`/`\maxn`; `\maxnull` is
written separately, at line 117) -- confirmed by reading
`XAmpleManagedWrapper.XAmpleDLLWrapper.SetParameter(name, value)`: it special-cases ONLY
`"MaxAnalysesToReturn"` and silently drops every other name, so the native engine truly has no
runtime knob for the rest. `--max-prefixes`/`--max-suffixes`/`--max-infixes`/`--max-roots`/
`--max-interfixes`/`--max-nulls`, when given, therefore patch a COPY of `<db>adctl.txt` (never the
caller's own file) before `LoadFiles` -- measured live: dropping `--max-prefixes` from 12 to 3
against the pilot fixture changes `xxxxxxk`'s analysis count from 924 to 1, proving the patch is
read, not merely accepted. `--max-analyses` is the one genuine runtime override
(`SetParameter("MaxAnalysesToReturn", ...)`); its default is `1000` when not given (this tool's own
convention, matching `author`'s default), since XAmple's own unset default (20) exists to serve
interactive FLEx, not a batch tool.

The response's `parameters` keeps these two provenances apart rather than flattening them into
sibling keys: `runtime` is the one cap `SetParameter` actually honours; `adctl` is read back from
whichever `adctl.txt` was actually loaded (the caller's own file, or a patched temp copy -- see
above); `adctlPatched` says which; `adctlSource` names that file's path, relative to
`--project-dir` (so a patched run's path runs through the temp directory named above, and an
unpatched run's does not).

Response:
```
{ "schemaVersion": 1, "mode": "parse", "database": "...",
  "engineVersion": "<pinned XAmple DLL file version -- AmpleReportVersion is never exposed by the public managed wrapper surface>",
  "parameters": {
    "runtime": { "maxAnalysesToReturn": 1000 },
    "adctl": { "maxPrefixes": 5, "maxSuffixes": 5, "maxInfixes": 0, "maxRoots": 1, "maxInterfixes": 0, "maxNulls": 0 },
    "adctlPatched": false,
    "adctlSource": "MPBaseadctl.txt"
  },
  "words": [ { "word": "...", "analyses": [ { "morphemes": [ { "form": "...", "msaGuid": "...", "morphnameOrGloss": "...", "type": "..." } ], "categoryId": null, "surfaceNfd": "..." } ], "reachedMaxAnalyses": false, "engineError": null } ] }
```
`analyses` is a MULTISET -- duplicate-looking entries (same surface text, same morph list) are two
genuinely distinct analyses (e.g. two different subsets of optional slots that happen to fire the
same rules) and are never deduplicated. `reachedMaxAnalyses` is read from the engine's own
`<Exception code="ReachedMaxAnalyses">`; any other engine exception or `<Error>` element is
recorded verbatim in `engineError` and parsing continues with the next word. `LoadFiles`/`Init`
failure (a missing `cd.tab`/`adctl.txt`/`gram.txt`/`lex.txt`, or a native load error) exits 11,
naming the missing file.

`--validate-capture <response.json>`: schema validation only, no FieldWorks install required.
Checks required fields are present for the response's own `mode` (`inspect`, `project`, `author`,
`mutate`, or `parse`), `schemaVersion == 1`, every `sha256`-shaped field is 64 lowercase hex,
`assemblyVersions`'s keys are exactly the pinned set (when present), and no path field is absolute.
This is the portable-CI path.

## `author`'s supported subset

Refusal is always loud: exit 7, naming the offending element/attribute and its fixture id, decided
by a full validation pass over `grammar.xml` (`GrammarParser.cs`) **before** any LibLCM project is
created -- a refused grammar leaves no partial project on disk. This includes every check that once
lived inside `GrammarAuthor` and could only fire after `AuthorSession.Run` had already created and
locked a real `.fwdata` (a slot mixing prefix and suffix rules; a `MorphemeCoOccurrenceRule`/
`AllomorphCoOccurrenceRule` referencing an unknown id; an unsupported `adjacency` value):
`GrammarAuthor` itself refuses nothing (`AuthorResult.Note`'s duplicate-key check throws
`InvalidOperationException("unreachable: ...")`, a defect signal, never a
`GrammarAuthorException` -- see `build.ps1`'s duplicate-id and duplicate-slot-name refusal probes
below). `GrammarParser.Parse` tracks every DTD `id` attribute, every `AffixTemplate`/`Slot` `Name`
text, and every synthetic `morphemeCoOccurrence[i]`/`allomorphCoOccurrence[i]` key in one
document-global dictionary, and refuses the first one reused across kinds (naming both) -- every
string `AuthorResult.GuidMap` (a plain dictionary keyed by fixture id/Name/synthetic key) will
ever be keyed by is proven unique here before any project exists. Two `AffixTemplate`s each
declaring a `Slot` with the same `Name` (legal by the DTD, since slot names are template-local in
HermitCrab but `GuidMap` flattens them into one namespace) is refused the same way as a duplicate
`id`.

Supported:
- `PartsOfSpeech/PartOfSpeech` -> `IPartOfSpeechFactory`.
- `CharacterDefinitionTable/SegmentDefinitions/SegmentDefinition` -> `PhPhonemeSet` + `IPhPhoneme`
  (one `PhCode` per `Representation`). `BoundaryDefinitions` whose sole representation is `+` or `#`
  -> `IPhBdryMarker` at the matching well-known guid (`LangProjectTags.kguidPhRuleMorphBdry` /
  `kguidPhRuleWordBdry`); any other boundary representation is refused. A `+` marker is always
  authored even when the fixture declares none -- `HCLoader.LoadCharacterDefinitionTable` indexes the
  character table by `"+"` unconditionally (`HCLoader.cs:2712`), so its absence crashes `project`
  with a `KeyNotFoundException` on ANY grammar, not just ones that use it.
- `NaturalClasses/SegmentNaturalClass` -> `IPhNCSegments`. Membership may be written with the
  standard child form (`<Segment segment="seg0" />`) or the projector's comma-separated
  `segments="seg0,seg2"` shorthand; every id must resolve to a declared `SegmentDefinition`.
  A `FeatureNaturalClass` with no features,
  referenced ONLY as the "any stem" pattern (a single `OptionalSegmentSequence min="1" max="-1"` over
  it inside a `MorphologicalInput`) is NOT authored -- `HCLoader` represents an unconstrained affix
  input with its own built-in "any segment" pattern regardless of what LCM natural classes exist, so
  authoring one would be inert. Any other use of a featureless `FeatureNaturalClass` is refused;
  one that declares features is authored (see the next bullet), but still refused as an environment or stem pattern.
  The stem-pattern refusal cannot be lifted: LCM has no field for a stem-pattern class. `HCLoader` builds every
  affix's stem pattern from its own featureless "Any" class (`HCLoader.cs:213`, `AnyPlus`/`AnyStar` `:2348-2360`,
  `LoadFormAffixProcessAllomorph` `:1600-1655`), and an `[Any]`-with-features class matches differently in Machine:
  synthesis matches a pattern by subsumption (`SynthesisAffixProcessRule.cs:28-34` sets no `MatchingMethod`, so the
  default `Subsumption` applies, `Input.cs:58`), so the class rejects any stem segment or `+` boundary that lacks
  the feature, which an authored project would accept. The fpc census host writes its match-anything `ncAny` with a
  `cell` feature (fpc `edge-cases/two-merges-cascade-env`); that grammar is refused with the reason in the message.
  It would be faithful only if the class were featureless, as `HCLoader`'s own is. `testdata/featured-any-stem-probe.grammar.xml` is the refusal probe in `build.ps1 -Mode test`.
- Two refusals stop a project that would verify wrong (`GrammarParser`, exit 7, each with Why and Fix; probes `testdata/repeat-limit-probe.grammar.xml`, `testdata/guesser-pattern-root-probe/` (grammar plus its words.yaml) and `testdata/pattern-root-no-words-probe/` in `build.ps1 -Mode test`, shape tests in `parser-tests/RepeatLimitAndGuesserTests.cs`):
  - A `MorphologicalRule` whose `multipleApplication` is not 1 (the default, also accepted when omitted). `HCLoader` reads a repeat limit only for compounding rules (`HCLoader.cs:122-123`, `:1943-1945`) and leaves every affix rule at `AffixProcessRule.cs:28`'s default of 1; the per-affix `AffixRule@maxApps` setting is in unmerged FieldWorks#1263. Witness: fpc `edge-cases/affix-multiple-application` (`katishish` is 1 in HC, 0 in FieldWorks).
  - A lexical-entry allomorph whose `PhoneticShape` is a natural-class pattern (`[Any]*`, any `[Class]`) in a fixture that guesses roots. A pattern root alone is authored and verifies (fpc `edge-cases/pattern-root-required-environment`, 6/6); what FieldWorks lacks is a guessing mode. When a grammar has such a root, `author` and `verify-parity` read the `words.yaml` beside `grammar.xml`; a grammar with no pattern root never reads it, and a missing or unreadable file refuses (exit 7: author cannot tell whether the fixture guesses). Guessing is on when the default run's `morpher: GuessRoots` is true, or, with no `GuessRoots`, when a word row has `guess: true`; a `GuessRoots: true` under `variants` also counts, since a variant inherits nothing (conformance `PROTOCOL.md` sections 3 and 8; `GuessingMarker.cs` scans by top-level key, the tool has no YAML parser). Witness: fpc `edge-cases/guesser-pattern-root-fallback` (`gag` is 1 in HC with guessing, 0 in FieldWorks).
- `PhonologicalFeatureSystem/SymbolicFeature` -> `IFsClosedFeature` in `LangProject.PhFeatureSystemOA`, each
  `Symbol` -> an `IFsSymFeatVal` in its `ValuesOC`. `HCLoader.LoadFeatureSystem` (`HCLoader.cs:2699-2716`) reads
  exactly that, naming feature and symbol by `Abbreviation`; the fixture has one text for each, so it is authored
  as both Name and Abbreviation. `SegmentDefinition/FeatureValue` -> `IPhPhoneme.FeaturesOA`, one `IFsClosedValue`
  per value (the shape `HCLoader.LoadFeatureStruct` reads, `HCLoader.cs:2549-2572`); a segment with no value keeps
  `FeaturesOA` null (`HCLoader.cs:2724`). A `FeatureNaturalClass` with `FeatureValue`s -> `IPhNCFeatures` named by its
  Abbreviation (`HCLoader.cs:2870-2874`); using one in an environment or stem pattern is still refused. Refused,
  naming the construct: a feature or symbol that does not resolve, a symbol of another feature, `symbolValues`
  missing or naming more than one symbol, a nested `FeatureValue` (a complex value), `defaultSymbol`, `isActive="no"`,
  any child of the system other than `SymbolicFeature`, and one feature given twice on a segment or class.
  `verify-parity` checks the authored feature, symbol and feature-class guids and each segment's and class's values.
- Strata: one or more `Stratum`, then optionally one named `Clitics` (see the enclitic bullet below), then optionally an empty
  `Surface`. One stratum is HCLoader's own layout (Morphology, Clitics, Surface; `HCLoader.cs:240-246`): every stratum shares the one
  character definition table (so the segments, graphemes and boundary markers cannot differ per stratum), the morphological rule order is
  always unordered, nothing is cyclic, phonological rules apply on Morphology, and Surface is empty, so a fixture's Surface is checked
  empty (no rule lists, entries, templates, cyclicity or inactive flag; the same table) and set aside; `verify-parity` checks the produced
  strata are exactly those three, in order, on one table, with every phonological rule on Morphology and nothing in Surface.
  **Several strata** (`S0`/`S1`, `Main`/`Second`, `Derivation`/`Inflection`, `Late`) parse (`StrataLayout.cs`, one `StratumModel` each) but
  `author` refuses them, by name, before touching LibLCM: FieldWorks has no stratum object, only the ParserParameters `HC/Strata`
  string, and `HCLoader.MoveMatchingItems` (`HCLoader.cs:509-521`) adds each moved item to its new stratum and then removes it from the
  old one; Machine's `Stratum` collection handlers (`Stratum.cs`: `EntriesChanged`, `MorphologicalRulesChanged`, `TemplatesChanged`) set
  `Stratum = null` on that removal. Every stem entry, affix rule and template moved by name therefore has no `Stratum`, and
  `XmlLanguageWriter.Save` (`entry.Stratum.CharacterDefinitionTable`, `rule.Stratum.CharacterDefinitionTable`) and the synthesis rule
  (`RootAllomorph.Morpheme.Stratum.Depth`) dereference null: the Windows run of #1181 got that `NullReferenceException` from both
  probes and from `variant-complex-form-ref-senseless-entry`. It is a loader defect for any multi-stratum `HC/Strata` string, not a
  property of our layout, and no workaround is built. The conformance lead confirmed it by running HCLoader (FieldWorks 9.3.11, Machine 3.8.2 and 3.9.6, `_briefs/conformance/hcloader-strata-defect.md`): a moved entry throws in `Morpher.Synthesize` and in the writer, a moved rule throws in the writer only, and the loader reports no diagnostic; templates share the code path but were not run. Removing before adding fixes it. PanGloss gives the fixed answer (`docs/divergences/120`). `StrataLayout.RefuseUntilHcLoaderKeepsStratum` is the one refusal; when FieldWorks
  adds before it removes (or removes first) delete it and the layout applies as written: `WriteStrata` writes one parenthesised group
  per non-empty fixture stratum (phonological rules, entries, unslotted rules, templates, named as HCLoader keys them: `ShortName` for
  entries and affix rules, `Name.BestAnalysisAlternative` for phonological rules and templates, all read back from the finished project),
  `StrataLayout.Plan` refuses by name an item whose name would move another into the wrong stratum (two items of one name in different
  strata, including an enclitic's; a name with a comma, parenthesis or edge space; `Clitics`, `CompoundRules`, `Morphology`,
  `Phonology`, `Templates`), the parser refuses a per-stratum rule order, cyclicity, another table, an inactive stratum, an unlisted or
  twice-listed rule, and a `Clitics`-named stratum anywhere but last, and `verify-parity` (`StrataLayout.Check`) compares each stratum's
  members. The two probes (`testdata/strata-probe.grammar.xml`, `testdata/strata-clitics-probe.grammar.xml`) are asserted refused by
  `build.ps1 -Mode test`; their designed counts (`mo=1 moka=1 mos=1 moska=1 mokas=0 ka=0` and, with the enclitic `-ku`,
  `mo=1 moku=1 moka=1 mokaku=1 mokuka=0`) apply once it is lifted.
  `morphologicalRuleOrder`/`morphologicalRules` are recorded in `unmapped`, never authored -- FieldWorks orders rules via
  slots/templates, not a stratum list. The two boundary definitions HCLoader adds to every table (the null boundary
  `^0,*0,&0,∅` and `.`, `HCLoader.cs:2759-2760`) are not authored; a reference to one is refused where it is read.
- `PhonologicalRuleDefinitions` -> `IPhRegularRule` (`PhonologicalRule`; one `IPhSegRuleRHS` per subrule) and `IPhMetathesisRule`
  (`MetathesisRule`), created in the order the strata' `phonologicalRules` list them (HCLoader puts every active rule in one
  stratum in `PhonRulesOS` order, `HCLoader.cs:315-346`; a rule the stratum does not list, lists twice or does not define is refused).
  Input and output are simple contexts (segment, `+` boundary, featured natural class, with `AlphaVariables` as pooled
  `IPhFeatureConstraint`s, one per feature per rule); environments may also hold `OptionalSegmentSequence` (`IPhIterationContext`,
  min/max) and a template's `initialBoundaryCondition`/`finalBoundaryCondition` (a word-boundary context first or last, read back by
  `IsWordInitial`/`IsWordFinal`, `HCLoader.cs:2508-2540`). `requiredPartsOfSpeech` -> `InputPOSesRC`, `requiredMPRFeatures`/`excludedMPRFeatures` ->
  `ReqRuleFeatsRC`/`ExclRuleFeatsRC`, `multipleApplicationOrder` -> `Direction`. A metathesis' switches are `StrucChange` indices (the XML's
  `leftSwitch` is HC's "r" group, so it lands on LCM's right-switch slot). Refused: `isActive="no"` on a rule or subrule, `PreviousWord`/`NextWord`,
  `Segments`, a `#` `BoundaryMarker` node (use the template condition), `OptionalSegmentSequence` in an input, output or metathesis, a
  featureless natural class in a context, an anchor on the side HCLoader ignores (final on a left environment, initial on a right), an alpha variable inside an optional sequence, a metathesis whose switches are inverted or have a context between them, and a rule with neither input nor output (HCLoader drops it, `HCLoader.cs:316-321`).
  `verify-parity` checks each rule's kind, name, order, direction and subrule count against the projected HC XML.
  It then compares each rule's body with the fixture's (`PhonologicalRuleWalker`): per subrule the input, output, left and right
  environment (anchors, boundaries, segments, natural classes, alpha variables, optional ranges), required parts of speech and
  MPR features, and for a metathesis rule the structural description and the two switch positions. The writer numbers ids itself,
  so ids are never compared: a segment is its representations, a class the segments it matches, a variable its feature name. The
  first difference fails, naming the rule, subrule and part.
- `LexicalEntry` -> `ILexEntryFactory.Create(stem morph type, ..., SandboxGenericMSA{kStem, MainPOS})`.
  Multiple `Allomorph`s: the fixture's LAST allomorph becomes `LexemeFormOA`, every earlier one an
  `IMoStemAllomorphFactory`-built `AlternateFormsOS` entry, in order -- `HCLoader` emits
  `AlternateForms` before `LexemeForm`, so this ordering is what makes the round trip reproduce the
  fixture's own allomorph order. `ruleFeatures` -> `ProdRestrictOA` possibilities on
  `MoStemMsa.ProdRestrictRC`.
- A `MorphologicalRule` referenced by exactly one `AffixTemplate` slot -> a synthetic affix
  `LexEntry` (`MoInflAffMsa{MainPOS}`, via `SandboxGenericMSA`; `author` adds the produced slot to
  `MoInflAffMsa.SlotsRC` itself, in `CreateAffixTemplatesAndSlots`, once the slot exists -- the
  factory has no slot to add at MSA-construction time). Supported subrule shape: one
  `MorphologicalInput` matching the any-stem pattern above, and a `MorphologicalOutput` that is
  exactly `InsertSegments`+`CopyFromInput` (prefix) or `CopyFromInput`+`InsertSegments` (suffix) --
  anything else is refused. `RequiredEnvironments` -> `IPhEnvironment.StringRepresentation` rebuilt
  in FieldWorks syntax (`FieldWorksEnvironmentSyntax.cs`): natural-class contexts, literal segments,
  `#` word-boundary anchors, and parenthesized optionality are supported; anything else (raw
  `Segments`, `BoundaryMarker`) is refused. `requiredMPRFeatures` on a rule's subrules -> `FromProdRestrictRC`,
  but ONLY if identical across every subrule of that rule -- `MoInflAffMsa.FromProdRestrictRC` is one
  set shared by the whole affix, so subrules gated by genuinely different features (disjunctive
  allomorphy keyed by different MPR values) cannot be represented and are refused. `MPRFeatures` on a
  subrule's `MorphologicalOutput` is always refused: every rule this slice authors is, by
  construction, either a slot/inflectional affix, for which FieldWorks has no field to
  SET an MPR feature, or an unslotted derivational one (`MoDerivAffMsa`'s `ToProdRestrictRC` could, but it is not authored yet). A `MorphologicalPhonologicalRuleFeatureGroup` is accepted only when it matches what HCLoader builds from the authored
  production restrictions (an All group, `HCLoader.cs:192-199`): `matchType="all"` (an absent `matchType` loads as Any,
  `XmlLanguageLoader.cs:105`), `outputType` absent or `overwrite`, at least one feature, each feature in one group. An Any group (HCLoader builds one
  only from inflection classes, `HCLoader.cs:181-190`) and an Append group are refused; the split of features into All groups is not carried, because an All group matches like no group (`MprFeatureSet.cs:50, :76`)
  and the overwrite output is reachable only through allomorph `OutMprFeatures` and compounding rules, which this tool refuses (accepting overwrite depends on those refusals staying). On a slot rule an empty or absent `outputPartOfSpeech` means no part-of-speech change
  (`HCLoader.LoadInflAffixProcessRule`, `HCLoader.cs:1025-1048`, sets only the required part of speech, and
  `XmlLanguageWriter.cs:654` then writes no output attribute); an `outputPartOfSpeech` that differs from
  `requiredPartsOfSpeech` is refused.
- A non-clitic `MorphologicalRule` that no slot names, and that the (first) `Stratum`'s `morphologicalRules` lists, is a
  derivational affix: one `LexEntry` with a `MoDerivAffMsa` (`FromPartOfSpeechRA` = `requiredPartsOfSpeech`, `ToPartOfSpeechRA` =
  `outputPartOfSpeech`, either may be absent; `FromProdRestrictRC` = `requiredMPRFeatures`). `HCLoader.LoadMorphologicalRule`
  (`HCLoader.cs:932-933`) builds it with `LoadDerivAffixProcessRule` (`:975-1023`: required POS = From with its sub-parts of speech,
  output POS = To only, not partial) and `AddMorphologicalRule` (`:965-973`) adds it to the Morphology stratum's rule list; a slot rule
  is added to no stratum (`:938-939`) and is partial only when it has no slot (`:1031`, refused). Stratum placement is therefore
  always Morphology and order is the lexicon's entry order in an unordered stratum (`HCLoader.cs:240`), so the stratum's list order is
  not authored. Refused with a message naming the rule: an unslotted rule the stratum does not list (FieldWorks applies every derivational
  affix, so a rule the stratum never lists cannot be authored); an unslotted circumfix; an unslotted rule in an `--msa-copies` group; an unslotted rule in a Stratum whose `morphologicalRuleOrder` is not `unordered` (HCLoader.cs:240; a slot-only stratum of another order is still only noted as unmapped);
  `partial="true"`; and, as for every rule, MPR features set by the output (only a derivational `ToProdRestrictRC` could carry them,
  and that is not authored yet), head or foot features and subcategorization. `verify-parity` reads the Morphology stratum's
  `morphologicalRules` list: its count equals the fixture's unslotted rules, no slotted rule is listed, each listed rule traces to
  a fixture rule by Gloss with the same `requiredPartsOfSpeech` and `outputPartOfSpeech` (compared by part-of-speech name) and
  is not partial, and the authored `MoDerivAffMsa` carries the fixture's From and To guids and the required MPR features as `FromProdRestrictRC`. The list order is compared and reported
  (`unslottedRuleOrderMatchesFixture`) but does not fail, because the stratum is unordered. Probe: `testdata/derivational-rule-probe.grammar.xml`.
- A subrule's stem pattern is either the any-stem pattern or the stem-side context of its allomorph environment folded
  into it, as `HCLoader.LoadFormAffixProcessAllomorph` builds it (`HCLoader.cs:1600-1655`), in the conformance suite's normalised form that omits the `PrefixNull`/`SuffixNull` boundary runs (`HCLoader.cs:2332-2347`) the XML writer would emit as `OptionalSegmentSequence` nodes of `BoundaryMarker`s (raw writer output with those is refused): a prefix's right context
  followed by `OptionalSegmentSequence[min=0,max=-1]` over a featureless class, a suffix's mirror image (left context
  after it). The context is segment classes, literal segments and `OptionalSegmentSequence[min=0,max=1]` terms. `author`
  reads it back as that side of the subrule's one `IPhEnvironment` (merged with a `RequiredEnvironments` entry that
  holds the other side); a pattern with no any-star is anchored at that word edge (`#`). Refused: a featured or
  featureless class as a context term, other bounds, context on a circumfix, context on both the pattern and the
  same side of a `RequiredEnvironments` entry, and context with more than one `RequiredEnvironments` entry.
- A `Slot` with no `morphologicalRules` is authored when it carries the author-only `direction="prefix"|"suffix"` attribute (the DTD has none; it never reaches a fixture's `grammar.xml`). HCLoader drops such a slot, so `project` omits it (`testdata/empty-required-slot-probe.grammar.xml`).
- `AffixTemplate` -> `IMoInflAffixTemplate`; each `Slot` -> `IMoInflAffixSlot` in
  `pos.AffixSlotsOC`, added to `PrefixSlotsRS` if every referenced rule is a prefix, `SuffixSlotsRS`
  if every one is a suffix (mixed -> refused). See "Slot ordering" below for insertion order.
- `MorphemeCoOccurrenceRule`/`AllomorphCoOccurrenceRule` with `type="exclude"` -> `IMoMorphAdhocProhib`/
  `IMoAlloAdhocProhib` (`Adjacency` int per `HCLoader.GetAdjacency`, `HCLoader.cs:2241-2255`: 0
  anywhere, 1 somewhereToLeft, 2 somewhereToRight, 3 adjacentToLeft, 4 adjacentToRight).
  `isActive="no"` on one of these sets `.Disabled = true`; `type="require"`, or `isActive="no"`
  anywhere else in the document, is refused.
- An enclitic: a `MorphologicalRule` of the second `Stratum`, the one named `Clitics` (one suffix subrule, no
  part of speech, no environments, listed in that stratum's `morphologicalRules`) plus the stem `LexicalEntry`
  copy that HCLoader emits beside it (also in the `Clitics` stratum), paired by `author` from the grammar (the one unpaired `Clitics` entry whose single allomorph has the rule's shape; `EncliticPairing.cs`) or by `--enclitic-of entryId=ruleId`, which overrides the derivation and is required when two rules or entries share a shape (refused otherwise, naming the rule),
  is authored as ONE `LexEntry` of the enclitic morph type with one `IMoStemMsa` (part of speech from the entry)
  and one `IMoStemAllomorph`. HCLoader makes three strata (Morphology, Clitics, Surface) and designates a clitic
  rule by its stratum's name, never by `isCliticRule`; a grammar here has the first stratum plus `Clitics` and
  nothing for Surface, and the attribute is refused. The rule, its subrule, the entry and its allomorph all map to
  that one object in `guidMap`, so a `MorphemeCoOccurrenceRule` naming either id binds the enclitic's stem MSA (two
  rules with the same MSAs are one `IMoMorphAdhocProhib`). All of these are refused, each with a message naming
  the cause and each exercised by a `build.ps1 -Mode test` probe: a clitic rule with no partner or two partners;
  a partner that is not a `LexicalEntry`, is declared in the first stratum, has no part of speech, has an
  allomorph shape other than the rule's inserted shape, has several allomorphs or a rule feature, or is also an
  `--msa-copies`/`--variant-of` member; an ordinary stem entry declared in the `Clitics` stratum; a proclitic
  (prefix) clitic rule, or one with a part of speech, an environment or a slot; the `isCliticRule` attribute; a
  clitic rule missing from the `Clitics` `morphologicalRules`, or that list naming an id that is not one of its
  rules; and a stratum named Clitics that is not the last (the conformance suite's merged-cell form `Clitics_<suffix>` counts as `Clitics`; HCLoader builds its own strata, `HCLoader.cs:240-246`), an inactive `Clitics` stratum, one with a different character
  table, with `phonologicalRules` or `cyclicity="cyclic"`, or with affix templates. `--msa-copies` and
  `--variant-of` compose with it for the stems the prohibition names.
  A clitic rule with no stem copy (the Clitics stratum holds only the rule) is refused (`author.enclitic ... no stem entry copy`): HCLoader emits one from an enclitic-typed `MoAffixAllomorph` on an entry with a stem MSA (`IsValidRuleForm` true, `IsValidLexEntryForm` false, `HCLoader.cs:549-602`), so FieldWorks can hold it, but author only builds the `MoStemAllomorph` form that gives both; `clitic-flex-layout-blocking-morphology` and `non-clitic-after-final-template-layout` are that shape and also layered, so they wait on the loader defect above as well.
- `Gloss` -> the LexSense gloss FieldWorks' `HCLoader.GetGloss` reads; when the fixture gives none,
  the fixture's own `MorphemeId` is used as the gloss instead -- this is also what lets
  `verify-parity` trace a produced rule back to its fixture origin (see above), since HCLoader never
  lets a fixture force its own `MorphemeId` onto the HC engine's internal id.
- **Missing copy/variant flags (`CopyFlagGuards.cs`).** Before creating any project, `author`
  refuses (exit 7, naming the missing flag and the HC XML ids) when the grammar carries unambiguous
  evidence of a flag-only construct that was omitted: two or more non-clitic `LexicalEntry` records
  sharing a `MorphemeId` and `partOfSpeech` without `--variant-of`; same-slot affix rules sharing POS,
  subrule shapes, and identical non-empty `AllomorphCoOccurrenceRule` or `MorphemeCoOccurrenceRule`
  bindings without `--msa-copies`; same-shape cross-POS stem entries (or variant entries whose owning
  main entries exist and share one shape) sharing identical non-empty `AllomorphCoOccurrenceRule` or
  `MorphemeCoOccurrenceRule` bindings without `--msa-copies`; cross-POS `--variant-of` main entries of
  the same shape whose variants also share a shape without `--msa-copies` (which would create
  separate `LexEntryRef`s instead of one); and environment-bearing subrules of one rule sharing shape
  and identical non-empty `AllomorphCoOccurrenceRule` bindings without `--env-copies`.
  Two limits remain because HC XML does not record them: `--half-prohib` (dropped by `HCLoader`) and
  an unprohibited, variant-free stem MSA copy pair (structurally identical to two homophonous entries).

Refused, always, naming the construct: `HeadFeatures`, `FootFeatures`,
`StemNames`, `Families`, `PhonologicalRuleDefinitions`, `SyntacticRules`, `RealizationalRule`,
`CompoundingRule`, `ExcludedEnvironments`, `partial="true"`, and any attribute referencing one of
those unsupported systems (`requiredStemName`, `requiredSubcategorizedRules`,
`outputObligatoryFeatures`, `family`, `subcategorizations`, `obligatoryHeadFeatures`/
`obligatoryFootFeatures`, ...).

**What the pilot fixture actually exercises vs. what's implemented but unexercised.**
`build.ps1 -Mode test`'s live `author`/`verify-parity` run is
`edge-cases/deep-optional-affix-nesting` -- 12 single-allomorph prefix rules, one lexical entry
with one allomorph, no environments, no co-occurrence rules. Passing that fixture is evidence for
the rows marked pilot below; the rest are exercised only by the smaller probes named beside them
(or, honestly, not at all yet):

| Construct | Exercised by |
|---|---|
| Single-allomorph `LexicalEntry`, single-subrule affix rules, slot ordering | pilot fixture |
| Multi-`Allomorph` `LexicalEntry` (`AlternateFormsOS` ordering) | implemented (`CreateStemEntries`), no live `author`/`verify-parity` fixture yet |
| `RequiredEnvironments` / `FieldWorksEnvironmentSyntax` string building | implemented, no live fixture yet |
| `MorphemeCoOccurrenceRule type="exclude"` | implemented, no live fixture yet |
| Enclitic (`Clitics`-stratum rule + `--enclitic-of` stem entry copy) and a `MorphemeCoOccurrenceRule` over it | `testdata/enclitic-probe.grammar.xml` (`build.ps1 -Mode test`'s own probe: authored counts, one object per clitic rule and stem copy, and the live HC engine gives `k=1 kx=0 ky=1`), plus the two enclitic ad hoc prohibition fixtures under `conformance-staging/edge-cases` |
| `AllomorphCoOccurrenceRule type="exclude"` | `testdata/allomorph-cooccurrence-probe.grammar.xml` (`build.ps1 -Mode test`'s own probe, not a conformance-suite fixture; `verify-parity --expect k=1 --expect xk=0` additionally proves the exclusion binds in the live HC engine, not just that an `IMoAlloAdhocProhib` object exists -- these two counts follow from the probe's own designed semantics (one optional prefix slot, excluded "anywhere" from the sole lexical entry), not an oracle, since this fixture is not a conformance-suite fixture) |
| Several strata (refused: HCLoader leaves moved items with no `Stratum`; `StrataLayout.cs`) | `testdata/strata-probe.grammar.xml` and `testdata/strata-clitics-probe.grammar.xml` (`build.ps1 -Mode test` asserts the refusal; the counts below apply once it is lifted: `mo=1 moku=1 moka=1 mokaku=1 mokuka=0` for the Clitics one; `build.ps1 -Mode test`'s own probes, not a conformance-suite fixture; counts `mo=1 moka=1 mos=1 moska=1 mokas=0 ka=0` follow from its designed semantics, strata applied in order, not an oracle; it also pins the linear-stratum refusal) and the Linux `parser-tests` for the parse, the name plan and the strata comparison. `WriteStrata` and `StrataLayout.Check` have not yet run against LibLCM |
| Unslotted derivational rule (`MoDerivAffMsa`, Morphology stratum rule list) | `testdata/derivational-rule-probe.grammar.xml` (`build.ps1 -Mode test`'s own probe, not a conformance-suite fixture; the counts follow from its designed semantics, not an oracle; it also pins the unlisted-rule refusal) and the Linux `parser-tests` for the list comparison |
| `verify-parity --guid-map` binding (class, slot order, `SlotsRC`, allomorph order) | pilot fixture (positive case) + two deliberately-corrupted copies of its own `author-response.json` (negative cases, exit 8) |

**Census of the unslotted-rule wall (parse stage, Linux, fpc 502b990, 173 grammars; `GrammarParser.Parse` only, so a grammar that parses can still stop at `author` or `verify-parity`).**
Before: 13 grammars stopped first at "not referenced by any AffixTemplate slot" and 48 parsed. After: 0 stop there and 60 parse; 12 of the 13 now parse (`two-merges-cascade-env` among them) and 1 moves to the next wall, an environment naming a featured natural class
(`prefix-required-environment-after-epenthesis`, formerly `root-required-environment-after-epenthesis-before-suffix`). No grammar that parsed before is refused now.

**Census of the repeat-limit and guesser-pattern refusals (parse stage, Linux, fpc 443349d, 171 grammars; `GrammarParser.Parse` only, each grammar with its own `words.yaml`).**
Before: 59 parse. After: 57 parse. Exactly two grammars are newly refused: `affix-multiple-application` (repeat limit 2) and `guesser-pattern-root-fallback` (pattern root with `guess: true` rows). Pattern roots in `pattern-root-required-environment` and `loader-pattern-shapes` still parse, since neither guesses. Windows-side effect (author/verify on these) is not measured here.

None of the "no live fixture yet" rows are refused -- `GrammarParser`/`GrammarAuthor` accept them --
they simply have no live `author`+`verify-parity` round trip pinning them the way the pilot fixture
does the rest.

`ParserParameters` is generated, never read from the fixture:
```
<ParserParameters><ActiveParser>XAmple</ActiveParser><XAmple><MaxNulls>0</MaxNulls>
<MaxPrefixes>{N}</MaxPrefixes><MaxInfixes>0</MaxInfixes><MaxRoots>1</MaxRoots>
<MaxSuffixes>{N}</MaxSuffixes><MaxInterfixes>0</MaxInterfixes><MaxAnalysesToReturn>{M}</MaxAnalysesToReturn>
</XAmple><HC><NoDefaultCompounding>true</NoDefaultCompounding>
<AcceptUnspecifiedGraphemes>false</AcceptUnspecifiedGraphemes></HC></ParserParameters>
```
`N` defaults to `max(5, total slot count across all AffixTemplates)`, overridable with
`--xample-max-prefixes` (the one value feeds both `MaxPrefixes` and `MaxSuffixes` -- there is no
separate suffix knob); `M` defaults to 1000, overridable with `--xample-max-analyses`.

Vernacular writing system defaults to `en` (`--vernacular-ws` overrides); analysis is always `en`.
`CreateCacheWithNewBlankLangProj`'s bootstrap only ever adds the ANALYSIS default to
`CurrentAnalysisWritingSystems` -- the vernacular default is never added to the base
`VernacularWritingSystems` collection by anything in the bootstrap path, so `author` adds it itself
(mirroring `HCLoaderTests.cs:129`'s identical fixup); skipping this makes a LATER `project`/`inspect`
reopen of the authored project crash with a `NullReferenceException` inside
`BackendProvider.BootstrapExtantSystem`, since that method reads `LangProject.VernWss`
unconditionally. Commits are asynchronous (`XMLBackendProvider.Commit` only enqueues); `author` calls
`IUndoStackManager.Save()` (the same public flush `ProjectLockingService`/`ProjectBackupService`
use) before computing `projectSha256`, since `Dispose()` alone was measured leaving a bare
80-byte skeleton `.fwdata` on disk.

## Slot ordering

The fixture lists a template's slots in HC order, innermost first within each direction: HC synthesises in list
order and the analysis rule starts at the LAST slot (`AnalysisAffixTemplatesRule.cs:31`). `HCLoader.LoadLanguage`
builds the loaded `AffixTemplate.Slots` as `template.SuffixSlotsRS.Concat(template.PrefixSlotsRS.Reverse())`
(`HCLoader.cs:298`; `HCLoaderTests.cs:729-768` shows `PrefixSlotsRS` `[prefixSlot1, prefixSlot2]` loading as
`[suffixSlot, prefixSlot2, prefixSlot1]`). So `author` adds suffix slots to `SuffixSlotsRS` in declaration order and
prefix slots to `PrefixSlotsRS` in REVERSE declaration order (outermost first, as the FieldWorks chart lists them); the
loader's reversal then restores the fixture's inner-to-outer order. Adding prefix slots in declaration order, as an earlier
version did, loads them outermost-first, so a word such as `bemupata` (CLS `mu-` inside PLU `be-`) found no analysis.
`verify-parity` expects the produced list to be the fixture's suffix slots then its prefix slots, each in declaration order
(the two directions are independent, so a fixture that interleaves them is not required to load interleaved), and reports it
in `templateOrders[].slotOrder`/`slotOrderingRule`.

## Exit codes

| Code | Meaning |
|---|---|
| 0 | ok |
| 2 | usage (also `verify-parity` given zero `--expect WORD=COUNT` flags, or one not shaped `WORD=COUNT`, `WORD=skip`, `WORD=resource-limit` or `WORD=infinite-loop`, or a non-positive budget) |
| 3 | pin mismatch (an assembly/native DLL under the FieldWorks install does not match the pinned file version) |
| 4 | project open failure (missing file, locked by another application, needs FLEx migration, or the target `author` path already exists) |
| 5 | projection failure (HCLoader, XmlLanguageWriter, or an XAMPLE transform failed) |
| 6 | capture validation failure |
| 7 | author refusal (a grammar.xml construct is outside the supported subset -- see above; also `author.unconsumed-construct`, the reconciliation guard naming a parsed construct that never landed in `guidMap`) |
| 8 | parity mismatch (`verify-parity` found the first structural or HC-engine divergence from the fixture) |
| 9 | mutation refusal (`mutate` cannot proceed with this request/target shape -- unknown/duplicate target, representation mismatch, no targets, or a still-referenced phoneme; nothing is deleted) |
| 10 | mutation integrity failure (the source digest didn't match, the source changed, or the reopened clone didn't verify the deletion) |
| 11 | parse engine load failure (`LoadFiles`/`Init` failed, or a required XAMPLE/`cd.tab` file is missing -- names the file; for `cd.tab` it also says to copy `DistFiles\Language Explorer` into the FieldWorks output directory, as a dev build needs) |

## Build and run

```powershell
& .\tools\xample-projector\build.ps1 -Mode check   # restore + build only
& .\tools\xample-projector\build.ps1 -Mode test    # build, parser-tests (dotnet run, Linux ok), --validate-capture every checked-in
                                                    # testdata capture, and (whichever of these are
                                                    # reachable) a live 'project' run against a
                                                    # throwaway copy of Sena 3; three GrammarParser
                                                    # refusal-before-project-exists probes (unknown
                                                    # co-occurrence id; duplicate id; duplicate
                                                    # slot name across two AffixTemplates -- needs
                                                    # FieldWorks only, no suite); the
                                                    # AllomorphCoOccurrenceRule authoring + engine
                                                    # probe (also needs no suite); PLUS a live
                                                    # 'author' -> 'project' -> 'verify-parity' run
                                                    # against the conformance suite's pilot fixture
                                                    # (guid-map binding, two guid-map corruption
                                                    # probes, normalized-.fwdata author determinism,
                                                    # and both construct-refusal probes too); PLUS a
                                                    # live 'mutate' (remove-k-only, empty-phoneme-
                                                    # inventory, a referenced-phoneme refusal probe,
                                                    # and a corrupted-copy negative probe proving the
                                                    # hvo-only blind still catches a corrupted cap)
                                                    # + 'parse' (real XAmple engine; adctl-untouched
                                                    # + adctlPatched true/false + msaGuid multiset
                                                    # checks for both mutate cases) run against a
                                                    # freshly authored pilot project (same suite root;
                                                    # HC_CONFORMANCE_SUITE overrides -- see below)
```
`build.ps1` locates MSBuild via `vswhere.exe` (preferring the Visual Studio toolchain this project
was built against) and falls back to `dotnet build` if MSBuild is unavailable.

FieldWorks install directory: `$env:PANGLOSS_FIELDWORKS_DIR`, default
`C:\Program Files\SIL\FieldWorks 9`. Sample-project directory for the Sena 3 live test:
`$env:PANGLOSS_FW_PROJECTS_DIR`, default `<FieldWorks source checkout>\DistFiles\Projects`. The
pilot-fixture `author`/`verify-parity` live tests instead read the `conformance` clone at this
repo's own root (`conformance\edge-cases\deep-optional-affix-nesting\grammar.xml` and two
fixtures under `conformance\languages\` for the construct-refusal probes) and are skipped,
independently of the Sena 3 tests, if the suite isn't fetched. The three
`GrammarParser`-refusal probes (unknown co-occurrence id; duplicate id; duplicate slot name across
two `AffixTemplate`s) and `testdata\allomorph-cooccurrence-probe.grammar.xml` (this tool's own fixture, not part of the
`conformance` suite) need no suite at all, and run whenever FieldWorks itself is present --
independently of both the Sena 3 tests and the pilot-fixture tests.

The `mutate`/`parse` live proof reads the same suite root (this repo's `conformance` suite, or
`$env:HC_CONFORMANCE_SUITE`). Skipped (with reason) only when FieldWorks itself is absent, or when
`conformance\edge-cases\deep-optional-affix-nesting\grammar.xml` isn't found there; it
separately tries a short list of `conformance\edge-cases\*` fixtures with a `SegmentNaturalClass`
(`disjunctive-recheck`, `strrep-identity`, `diacritic-segments`,
`loader-pattern-shapes`, in that order) for its referenced-phoneme refusal probe, using the first
one that authors successfully and reporting which.

**Base project: the checked-in FieldWorks witness, when present, else a fresh `author` run.**
A real, oracle-adjacent FieldWorks project is committed alongside the pilot fixture itself --
`conformance\edge-cases\deep-optional-affix-nesting\fieldworks\project.fwdata` (+
`fieldworks\WritingSystemStore\*.ldml`) and `fieldworks\phonology-mutations.yaml`, a small versioned
manifest of the same two phoneme-removal cases this proof runs (see
`conformance\PROTOCOL.md` section 10 for the manifest's own vocabulary and eligibility
rules; `build.ps1`'s `ConvertFrom-PhonologyMutationsYaml` refuses any `version:` other than `1`,
naming the version found and the version supported). When that file exists, `build.ps1`:
1. Reads `phonology-mutations.yaml` (a bespoke, fixed-shape parser -- `ConvertFrom-
   PhonologyMutationsYaml` -- not a general YAML reader; the Rust side owns YAML later) and verifies
   its `base_sha256` against the ACTUAL sha256 of `project.fwdata`. A mismatch fails the run loudly,
   naming both hashes, rather than silently trusting a manifest that no longer describes the project
   beside it.
2. Copies `fieldworks\` (never the suite checkout's own copy -- opening a project can leave
   session artifacts beside it even read-only, as this same witness's own first `inspect` did) into
   a scratch directory and uses that copy as the base project for every later step, in place of a
   freshly authored one.
3. Builds each case's `mutate` request JSON directly from the manifest's own operations (so a
   manifest edit changes what this proof runs, rather than the request staying hardcoded beside a
   manifest nobody reads) and additionally asserts `expect.inferred_segments` against the mutation's
   own `removed[]` -- exercising that field rather than leaving it as dead documentation. `mutate`
   itself refuses a request whose `schemaVersion` isn't `1`.
4. Runs ONE drift probe: freshly `author`s the SAME `grammar.xml` and asserts it normalizes
   identically to the checked-in witness -- the SAME `Get-NormalizedFwdataText` the determinism
   harness above uses, but with each side's guid-to-label map built independently from that side's
   OWN `.fwdata` content (`Get-ContentDerivedGuidLabelMap`), since the witness's own `guidMap` was
   never committed (it isn't part of the checked-in file set, see PROTOCOL.md section 10) and a
   shared or empty map on both sides cannot: a record's own `Name`/`Gloss`/`Form`/`Representation`/
   `StringRepresentation`/`Abbreviation` text becomes its label (e.g. a `MoInflAffixSlot` renders as
   `MoInflAffixSlot:slot3`, not a blind `GUID`), so which slot a rule targets, which class a phoneme
   belongs to, which POS a rule requires, and which LexEntry (via its own `LexSense` gloss) an
   allomorph belongs to all survive normalization -- a wiring-only difference between two otherwise
   identical fragments (e.g. two affix rules' target slots swapped) makes the normalized text
   differ, where blanking everything to `GUID` could not. A record with none of those fields (e.g.
   `MoInflAffMsa`, `MoAffixAllomorph`) instead borrows its resolved owner's label (via the owning
   `LexEntry`), which is enough to distinguish two allomorphs on the same entry by content instead of
   refusing outright.

   Two record classes GrammarAuthor DOES create several of, but whose shared owner
   (`MoMorphData`/`MorphologicalDataOA`, a project-global singleton GrammarAuthor never names) has no
   label of its own to borrow, get a THIRD fallback: `MoMorphAdhocProhib`/`MoAlloAdhocProhib`
   (co-occurrence rules) derive a candidate from their OWN referenced content (which morpheme or
   allomorph they exclude), computed once every reference they contain has itself settled. Without
   this, two structurally-identical co-occurrence rules differing only in WHICH morpheme/allomorph
   they target normalized to the same multiset -- neither record had its own identity, so
   `Get-NormalizedFwdataText`'s final sort could not tell "rule A excludes X, rule B excludes Y" from
   "rule A excludes Y, rule B excludes X". This fallback is a narrow, explicit allowlist
   (`$script:OwnContentLabelClasses`), not a blanket rule for every unowned record: applying it
   generally to FieldWorks' OWN scaffold objects (below) turned their harmless, expected variation
   between independently created projects into a false witness-drift failure, which is exactly the
   failure mode a scoped allowlist avoids.

   Label uniqueness is PROVEN, not assumed: `XampleProjector.exe check-label-uniqueness` refuses (the
   same `IdRegistry.Register` guarded insert `GrammarParser` uses for grammar.xml id/Name uniqueness)
   if two guids would render identically. When two records land on the identical candidate label
   (e.g. two allomorphs on one entry, or two co-occurrence rules sharing the same unlabeled owner),
   the tie is broken by each record's own content signature (`Get-RecordSignature`) and, for a
   GENUINE content tie (two records with byte-identical own content -- interchangeable by
   construction), by that record's position in the project's own `.fwdata` document order -- never by
   which guid happens to enumerate first out of a Hashtable, which depends on the guid VALUES
   themselves and need not agree between two projects whose equivalent records carry different real
   guids.

   **Content-derived labeling: known residual blind spot.** A record whose class is not on the
   `$script:OwnContentLabelClasses` allowlist AND whose owner also has no label of its own is left
   unlabeled and falls through to the existing blanket `GUID` blind. Measured against the pilot
   fixture's own checked-in witness (151 records total): 37 stay unlabeled, and every one is
   FieldWorks' own scaffold -- objects GrammarAuthor never creates and never gives any distinguishing
   content -- `CmPossibilityList` (19), `CmAnnotationDefn` (4), `CmPossibility` (3), `CmAgent` (3),
   `FsFeatureSystem` (2), and one each of `PhPhonemeSet`, `PhPhonData`, `MoMorphData`, `RnResearchNbk`,
   `LexDb`, `LangProject` (the last five are project-global singletons; there is only ever one of
   each, so nothing needs telling apart). This is harmless PRECISELY because GrammarAuthor never
   distinguishes between two instances of any of these classes -- there is no wiring GrammarAuthor
   could ever assign differently between them for a swap to make visible.

   `build.ps1 -Mode test` runs three permanent negative probes proving each of the above by effect,
   not by message:
   - `Test-ContentDerivedLabelCatchesWiringSwap` swaps two affix rules' target-slot guids in a copy
     of a genuine project and asserts the comparison now reports a difference (with a control
     confirming the OLD blanket-`GUID` blind stays blind to the identical perturbation).
   - `Test-ContentDerivedLabelCatchesCoOccurrenceSwap` does the same for two `MoAlloAdhocProhib`
     records' excluded-allomorph reference (`testdata\allomorph-cooccurrence-probe.grammar.xml` was
     extended with a second, independent rule pair so the fixture has two such records to swap
     between).
   - A guid-rename probe (needs no FieldWorks project at all) constructs a genuine content tie
     between two synthetic records and asserts that renaming every guid in the file to a fresh value,
     without moving any element's on-disk position, still resolves the tie to the same `#0`/`#1`
     assignment -- run against the PRE-fix tie-break, the identical rename measurably flips that
     assignment about a third of the time (Hashtable enumeration order tracks the guid strings, which
     the rename changes; document-order tracks the file, which it does not).

   So the witness cannot silently drift from what `author` actually produces, a wiring-only
   regression cannot silently pass as a literal-text match, and the map's own tie-break cannot
   silently disagree between two projects that differ only in which random guids LCM happened to
   assign.

When the witness file is absent (an older suite checkout, or a partial one), `build.ps1` prints
`SKIPPED (checked-in FieldWorks witness): ...` naming the expected path and falls back to authoring
`conformance\edge-cases\deep-optional-affix-nesting\grammar.xml` fresh, as before.

## Pinned versions

This tool is verified against named FieldWorks builds (net48, x64). `PANGLOSS_FIELDWORKS_PINS`
selects the set (default `9.3.10`); an unknown name exits 2 and lists the valid names, never
falling back. `PANGLOSS_FIELDWORKS_DIR` points at the matching install or build output. At startup
(every mode except `--validate-capture`) the tool checks the selected set's file versions under the FieldWorks
directory and refuses (exit 3) on any mismatch, printing both versions. `parse` also checks the
native module actually loaded. `project`, `parse` and `parse-hc` captures record the set name as `pinSet` (`project` also records
`xampleDll`). `--validate-capture` checks a capture against the set it records, not the selected
one, so a 9.3.10 capture stays valid under 9.3.13; a `project`, `parse` or `parse-hc` capture without `pinSet` is refused, naming the fix (add
`"pinSet"` for the build it was made with, or regenerate), and a recorded name that is not a set
fails. Every checked-in capture (`testdata/`, `conformance-staging/underdefined/`, `docs/divergences/evidence/`) is annotated `9.3.10`, which their recorded versions and `engine-provenance.json` show, and `parser-tests` runs `--validate-capture` over all of them. An empty `PANGLOSS_FIELDWORKS_PINS` reads as unset (the
default set), the same on every platform; any other unknown name is refused. The build refuses when the directory MSBuild compiles against (`FieldWorksDir`, a machine-level
environment variable of that name included) differs from the one the tool probes at runtime
(`PANGLOSS_FIELDWORKS_DIR`, or the default install when it is unset); paths are compared after
`NormalizeDirectory`, ignoring case. There is no MSBuild-condition test harness, so this is checked by hand on Windows. There is no command-line option for the set: the environment
variable is the one place it is chosen. The sets live in one table, `PinSet.All` in `PinSet.cs`.

| File | `9.3.10` | `9.3.13` |
|---|---|---|
| `ParserCore.dll` | 9.3.10.1452 | 9.3.13.46366 |
| `SIL.LCModel.dll` | 11.0.0.55173 | 11.0.0.55180 |
| `SIL.Machine.dll` | 3.8.2.0 | 3.9.6.0 |
| `SIL.Machine.Morphology.HermitCrab.dll` | 3.8.2.0 | 3.9.6.0 |
| `XAmpleManagedWrapper.dll` | 9.3.10.1452 | 9.3.13.46366 |
| `xample64.dll` | 3.12.23.21 | (not shipped) |
| `xample.dll` | (not pinned) | 3.12.23.21 |

The native XAmple DLL differs by set: `9.3.10` pins `xample64.dll`, and the loaded `xample.dll`
must equal it byte for byte; `9.3.13` ships only `xample.dll` and pins that file. Captures record
the selected set's file names under `assemblyVersions`, so a `9.3.13` capture has `xample.dll`
where a `9.3.10` one has `xample64.dll`.

## Runtime probing

This tool references FieldWorks assemblies by `HintPath` with `Private=false` (it never copies
FieldWorks's 100+ DLLs into its own output). At runtime it widens the native DLL search path with
`SetDllDirectory` (so ICU and `xample.dll`, loaded by `parse` via `XAmpleManagedWrapper`, both
resolve) and registers an `AppDomain.AssemblyResolve` handler that loads a missing managed assembly
by simple name from the FieldWorks directory. Both are set up in `Program.Main` before any
FieldWorks type is touched.

`FwRegistryHelper.Initialize`/`FwUtils.InitializeIcu`/`Sldr.Initialize` are process-global, one-shot
calls -- `Sldr.Initialize` itself throws on a second call in the same process. Every prior command
opened at most one `LcmCache` per process, so this was never exercised until `mutate`, which opens
the clone once to mutate it and once more to reopen-and-verify. `FieldWorksBootstrap.EnsureInitialized`
guards all three behind a static flag; `FieldWorksSession.Run` and `AuthorSession.Run` both call it
instead of the three calls directly.

## Provenance

`ProjectIdentifier.cs`, `NullFdoDirectories.cs`, `NullThreadedProgress.cs`, and
`DiagnosticLogger.cs` are adapted from FieldWorks's own headless tool,
`Src\GenerateHCConfig\{ProjectIdentifier,NullFdoDirectories,NullThreadedProgress,ConsoleLogger}.cs`.
`XampleProjection.cs` replicates the XSL/GAFAWS driving sequence from
`Src\LexText\ParserCore\M3ToXAmpleTransformer.cs` and `XAmpleParser.cs` (both drive an `internal`
class this tool cannot reference directly), parameterized to write into a caller-chosen directory
instead of the hardcoded `%TEMP%` the original always uses.

`GrammarParser.cs`/`GrammarModel.cs` (validation), `GrammarAuthor.cs`/`AuthorSession.cs`/
`FieldWorksEnvironmentSyntax.cs` (LibLCM object construction), `AuthorCommand.cs`, and
`VerifyParityCommand.cs` are this slice's own code, built against the factory-call shapes
`Src\LexText\ParserCore\ParserCoreTests\HCLoaderTests.cs` exercises (that file constructs LCM
objects programmatically the same way a real project does) and checked against `HCLoader.cs`
itself and its own `SIL.Machine.Morphology.HermitCrab` XML writer/loader for the two facts a test
file alone can't settle: the slot-reversal behavior (see "Slot ordering" above) and the mandatory
`"+"` character (see the supported-subset list above).

`MutateCommand.cs`/`MutationException.cs` (LibLCM phoneme deletion, built against the
`ReferringObjects`/`NonUndoableUnitOfWorkHelper`/`IUndoStackManager.Save` shapes documented in
`SIL.LCModel.DomainServices.PhonologyServices.DeletePhonology`) and `ParseCommand.cs` (drives
`XAmpleManagedWrapper.XAmpleWrapper`, built against the real usage pattern in
`Src\LexText\ParserCore\XAmpleParser.cs`) are this slice's own code. `FieldWorksBootstrap.cs`
factors the one-shot `FwRegistryHelper`/`FwUtils`/`Sldr` initialization out of `FieldWorksSession.cs`
and `AuthorSession.cs` so a single process can open more than one `LcmCache` (see "Runtime probing").

## Follow-ups

Not addressed in this pass: splitting `GrammarParser`/`GrammarModel` into a table-driven parser
(rather than the current sequence of hand-written element/attribute checks), and splitting the
larger files (`GrammarParser.cs`, `GrammarAuthor.cs`) along construct-kind boundaries. `parse`'s
`categoryId` extraction is a best-effort read of a `Category`/`category` attribute on
`<WfiAnalysis>` -- no fixture in this slice's live proof exercises a non-null value, so it is
unverified against a real category-bearing result. Part 2 added the Machine fixture data proper (the
checked-in `fieldworks/` witness described above) and `build.ps1`'s consumption of it;
`ConvertFrom-PhonologyMutationsYaml` is a bespoke parser for that one manifest shape, not a general
YAML reader -- a real YAML dependency, if this grows past one manifest per fixture, is follow-on
work, not something this pass reaches for.

## Underdefined-project measurements

`configure-probe --project <fwdata> --request <json> --out-dir <fresh directory>`
clones a synthetic project and applies LibLCM operations in a saved unit of work. A request
contains `schemaVersion: 1`, the source file's `baseSha256`, and nonempty `operations`.
It refuses an existing output, a source hash mismatch, and output inside the source project.
The source remains unchanged; the clone is reopened and every operation is checked before
`probe-response.json` records its relative path, hash, parser parameters, classes, environments,
and persisted wordforming graphemes. Errors name the failing operation/setup and return 9;
integrity refusals return 10. Supported research operations are:

- `accept-unspecified`: boolean `value`, FieldWorks HC parser parameter.
- `wordforming`: `representations` added using `ValidCharacters`, saved in the vernacular LDML.
- `environment`: `text` attached to the project's single affix allomorph; refuses ambiguous owners.
- `segment-class`: `members` phoneme representations; creates segment class `V`.
- `feature-class`: creates closed `voc` (+/-), feature class `V` (+), and phoneme feature values
  from `assignments` (representation to +/-). Unassigned phonemes stay featureless. Optional
  `distinct: true` also gives assigned phonemes a contrast feature `identity` with unique values.
- `clear-features`: `representation` whose authored phoneme feature structure is removed.
- `rewrite`: phoneme representations `input`, `output`, and either `left` (literal phoneme)
  or `leftClass` (natural-class abbreviation), creating a regular left-to-right rewrite.
- `metathesis`: `description` (phoneme representations, one `PhSimpleContextSeg` each) plus `leftSwitch`, `rightSwitch`, and optionally `leftEnv`, `middle`, `rightEnv` (indices into `description`, -1 when absent) and `direction`; creates a `PhMetathesisRule` named `probe-metathesis` and writes `StrucChange` through `SetStrucChangeIndices`.

These deliberately bounded operations supplement `author`; they do not expand its supported XML
subset. All project edits use factories and owned properties, never handwritten `.fwdata` XML.

`parse-hc --project <fwdata> --hc-xml <projected XML> --words <text file> --out <JSON>`
runs Machine's C# `Morpher` on both the live FieldWorks `HCLoader` language and the XML projection.
The live language retains source-object IDs which the XML writer omits; these resolve through
LibLCM to ordered `(allomorphGuid, msaGuid, inflectionTypeGuid)` triples. Paired circumfixes and
unresolvable identities fail loudly instead of inventing keys. A per-word `engineError` records
live parsing exceptions; `projectedEngineError`, `projectedAnalysisCount`, and `projectionAgrees`
record the XML engine independently. Agreement means counts or identical error strings, not a
proof of identity equality. `segmentCount` counts segmented nodes excluding anchors.
`characterDefinitions` and `naturalClassCompatibility` expose real engine feature structures and
its unification/subsumption predicates; these are observations, not proposed PanGloss semantics.

`parse` additionally records raw native XML, a native load/parse log (`<out>.xample.log`),
`sourceSha256`, and verified loaded engine pins. The actual native `xample.dll` must match the
pinned XAmple DLL (`xample64.dll` in set `9.3.10`, `xample.dll` itself in `9.3.13`) byte for byte and load from the configured FieldWorks directory. Ordinary
morphs expose `allomorphGuid`, `storedMsaGuid`, `inflectionTypeGuid: null`, and
`storedKeyComplete: true`. Variant/unsupported MSI forms report `storedKeyComplete: false`:
this extension does not claim their inflection-type keys are complete. Existing `msaGuid`
(composite variant identity) remains compatible. Empty native `<WfiAnalysis/>` is the
zero-analysis sentinel and no longer contributes an empty analysis to the multiset.

Build with the required process settings and keep synthetic scratch inside this worktree:

```powershell
$env:MSBUILDDISABLENODEREUSE = '1'
$env:UseSharedCompilation = 'false'
$env:TEMP = "$PWD\_lane\scratch"
$env:TMP = $env:TEMP
& tools/xample-projector/build.ps1 -Mode test
python tools/xample-projector/measure-underdefined.py
```

The measurement script runs author/configure/mutate/project/parse/parse-hc for every probe.
`--scratch <directory inside this worktree>` selects a fresh evidence location; `--case <name>`
selects a probe (repeatable). Existing authored/configured clones are reused; engine captures are
always rerun. Failed or timed-out invocations retain stderr/stdout and are never expected rejections.
Stage those measurements, or replay the staged witnesses through both real engines:

```powershell
python tools/xample-projector/stage-underdefined.py
python tools/xample-projector/stage-underdefined.py --replay --scratch _lane/scratch/fresh-replay
```

Staging refuses an existing output directory. It preserves `.fwdata` bytes and compacts LDML to
identity, characters, layout, and special elements, retaining all grapheme settings. Source and
staged LDML hashes document the omitted CLDR display/calendar metadata; UI equivalence is not
claimed. Replay verifies complete stored-key multisets, errors, HC diagnostics, and segment counts.
The ordered-key schema is explicitly staged for a future PanGloss gate; it is not legacy fixture
discovery, and an empty minimum does not require PanGloss rejection.

`HC_CONFORMANCE_SUITE` lets `build.ps1` read a separately available conformance tree without
fetching the suite into a worktree; `PANGLOSS_FW_PROJECTS_DIR` can point to synthetic scratch to avoid
opening personal projects. FieldWorks source HEAD and the installed assembly versions are separate
provenance: these measurements use the installed pinned engines, not a build from the source HEAD.
