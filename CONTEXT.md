# PanGloss

PanGloss is a multi-language spell checker, word predictor, and word analyzer with the morphological
parser at its core. This context defines its language for word evidence, segmentation, HermitCrab
compatibility, FST proposal coverage, and resource safety. The widened purpose is recorded in
`docs/adr/0010-multi-language-spelling-prediction-and-analysis.md`.

## The compiler, its backends, and the compatibility report

Settled 2026-08-07. Terminology first, because it decides how the thing gets built.

**Compiler.** The whole grammar-compilation process within PanGloss that turns a HermitCrab grammar
into an FST-backed analyzer. Singular. There is one compiler.

**Backend.** One way the compiler can emit. Backends are not variations on a theme: they combine
features in genuinely different ways, so they grow and fail differently on the same grammar. Exactly
one exists today, Tuned surface probed; the Templated underlying tokens and Plan composed backends
were deleted on 2026-11-03 (`docs/fst-plan/removed-backends.md`), and the seam stays open for another.

Called backends rather than *recipes*, and deliberately no analogy at all. Every metaphor tested broke
somewhere — a recipe implies the same dish each time and is overloaded in build tooling (it had
already confused us, since "sub-recipe" could not decide whether it meant a menu item or a composable
part); a kitchen has no word for the small variations; a road has none either; an *accelerator*
actively misleads, because a switch can change what is REPRESENTABLE, not merely how fast. The domain
already carries grammar, rules, strata, feeding and bleeding; it does not need a kitchen.

The compiler/backend split is the standard one, and the vocabulary was chosen against what the words
already mean HERE rather than in the abstract. `build` was the natural candidate for the whole process
and is the worst available choice: 882 uses across 244 files, and it already means compiling the Rust
(`-Mode build`) — ambiguity in exactly the context where it would hurt most. `path` (1770 uses),
`engine` (514, already `--engine=foma`) and `pipeline` (212) are likewise taken. `backend` had 34.

**Switch.** An optional variation within one backend. Composable, and each must earn its place;
added complexity is earned rather than assumed.

**Compatibility report.** What each backend says about a given grammar, after characterization. Not
a verdict — a report, with reasoning a human or an AI can act on.

**Selector.** Reads every backend's compatibility report and chooses no path, one path, or two. Its
decision, and the reports behind it, are what the user sees.

**Artifact.** What the Compiler produces for one backend: the compiled analyzer a run actually
uses. Producing one is the expensive operation, it happens inside the supervised worker under
finite memory and time limits, and it is what "compile" means without further qualification.

**Lowering.** Translating one grammar construct into the small intermediate form a check can
compare — a rule-part's match shape, say, so two subrules can be tested for overlap. Cheap,
in-process, and part of answering a compatibility report, not part of producing an artifact.

Both build `foma` networks, and that is exactly why they need separate words. They are not the
same operation at different sizes; they answer different questions. A statement like "this command
never compiles" is ambiguous until it says which — and one that meant artifacts while lowering was
happening has already shipped and had to be corrected. Say *compiles no artifact* or *performs no
lowering*; never bare "compile", which the code also uses for building the Rust itself.

### Three axes that must never merge

**Correctness/representability is binary.** Either this backend can preserve the complete
HermitCrab analysis set for this grammar, or it cannot. There is no "probably" for a trusted result.

- the backend can represent it, and the result is right — **admitted**;
- it can represent it as a proven proposer superset, with confirmation preserving the result —
  **admitted**;
- the backend cannot represent the construct or cannot prove complete construction — **refused**;
- it might omit a valid analysis — **refused**, not a caveat.

**Health/readiness is graded.** `Ideal`, `Info`, `Warning`, and `Error` describe computational
cost, size, and maintainability under the managed operational budget. A `Warning` says that cleanup
or another backend may be preferable. An `Error` says that the result is not production-ready under
the managed production budget. An Error is diagnostic evidence; it does not, by itself, prove that
the backend is semantically wrong.

**Containment is operational.** Worker isolation, bounded I/O, and configured compile execution
limits protect the host. They do not bypass capability checks or completion/parity requirements.

The distinction is the whole point. Uncertainty about correctness is a refusal; uncertainty or
excess about cost is a health/readiness finding. A complete, exact, parity-verified diagnostic result
may therefore be accurate while still carrying `Error` and remaining ineligible for production
publication. No flag makes partial, truncated, skipped, or unproven output accurate.

`--allow-unproven` is a hidden, developer-build-only correctness override. It may force an
unproven run that omits valid parses, solely to inspect behavior and gather grounding evidence. It
may persist a local developer evidence artifact, but never production-publishes or certifies one,
and it does not remove resource limits. Capability enforcement remains active for ordinary runs.

## Deployment domains

PanGloss is one engine delivered in capability-specific forms:

- **Inference deployment** — browser/WASM, word-processor, and native C hosts load a precompiled
  analysis artifact and perform bounded analysis, spell checking, and glossing. They do not compile
  grammars or FSTs. `pg-ffi` (the C ABI crate) runs the HermitCrab engine only;
  FieldWorks does not use PanGloss.
- **Native build deployment** — AI-framework hosts use the native CLI to import grammar sources, run
  compiler-health audits, compare grammar versions, and screen words with the lazy cascade
  (`pangloss screen`). The compiled foma proposer, its prefilter and pack building were removed (ADR 0026).
- **Native reference-validation deployment** — an explicit CLI/PowerShell utility may additionally
  run the pinned C# Machine HermitCrab oracle for HC XML. It produces comparison and trace evidence;
  it is neither linked into the runtime library nor available in WASM.

PanGloss is a build/inference engine, not an authoring UI. FieldWorks or another caller owns project
history, baseline selection, publication policy, presentation, and interactive grammar debugging.
PanGloss returns structured diagnostics and investigation handoffs; it never launches FieldWorks.

**Deployable cache**:
A reusable result keyed by word form and the grammar, pack or parser that produced it, with no project
or corpus behind it, that any app (Vern, Paratext, a web app) can reuse. PanGloss owns every one
(`docs/adr/0027-deployable-tech-lives-in-pangloss.md`); Motif may read one but never keeps its own.
_Avoid_: corpus analysis, store

**Corpus analysis**:
What Motif keeps about a linguist's own corpus while a grammar is built: each occurrence's analysis,
bound to its project, document and the grammar, parser and packs that produced it. It belongs to one
project and lives in the Motif store (Motif ADR 0024 D10), never in PanGloss.
_Avoid_: cache, parse cache

## Software lifecycle model

PanGloss follows the familiar code/build/test/release/runtime model:

| Software concept | PanGloss equivalent |
|---|---|
| Source code | LibLCM/HermitCrab grammar and stem data |
| Build | Import the grammar, compile the proposer FST, and bind matching Rust-HermitCrab runtime data |
| Compiler diagnostics | FST-health warnings/errors, thresholds, resource outcomes, and remedies |
| Test execution | Run caller-supplied words against one explicitly selected compiled model and pipeline |
| Test artifact | An immutable assessment report with exact per-word outcomes |
| Test diff | Compare two assessment reports; never compare hidden live engine state |
| Release artifact | One validated `.pgpack` PanGloss Language Pack |
| Runtime | PanGloss Runtime in WASM, a word processor, or a native host |
| Plugin installation | Load a data-only Language Pack into PanGloss Runtime |

Build reports and assessment reports are logically separate artifacts with separate comparison
operations. A convenience command may compile and then assess words, but it emits both artifacts.
Compilation may remain in memory for iterative testing; writing a Language Pack is optional. There
is no initial evidence-bundle manifest. Callers own tests, baselines, history, release policy,
installers, and deployment UI.

## Language

**Analyzer API**:
The single PanGloss text-analysis contract taking source text, a Segmentation profile, and loaded
Dictionary packs and Language Packs, and returning per-occurrence evidence and statistics.
Embedded and stand-alone callers share its analysis semantics.
_Avoid_: Host-specific analyzer, separate tokenizer per caller

**Word prediction**:
Proposals for completing a word or for a following word, using the available language resources
and context. Prediction is distinct from correcting a misspelled occurrence or analyzing its morphology.
_Avoid_: Hunspell suggestions (as a synonym), parser result

**Writing system**:
A language project's conventions for written text, including its configured word-forming characters.
A writing system informs segmentation but does not by itself establish an occurrence's language.
_Avoid_: Language (as a synonym), script (as the whole configuration)

**Word-forming character**:
A character that belongs inside a word under a writing system's segmentation rules, including the
Unicode defaults, configured additions, and WordMaker's numeric rule.
_Avoid_: Letter only, Latin word character

**Inventory**:
The letters a language is written with: its writing system's exemplar characters together with the
characters of its grammar's character tables. A language with neither has no inventory.
_Avoid_: Alphabet (the edit search's own letter list), character set

**Wrong-script**:
A word that is rejected as written but accepted once each letter outside the language's inventory, in a
script the inventory does not use, is replaced by the inventory letter it looks like (a Cyrillic а in a Latin
word). The word is flagged with its repair, never accepted as written.
_Avoid_: Mixed-script, homoglyph, confusable

**Segmentation profile**:
The recorded writing-system rules used to find word boundaries, with the identity and hash of the
source `.ldml` from which they were obtained.
_Avoid_: Tokenizer guess, language detector

**Segmentation alternative**:
Another division of the same source span into one or more parts, alongside the primary
FieldWorks-rule split. Each part retains its own analysis and language candidates.
_Avoid_: Replacement profile, discarded split

**FieldWorks-compatible segmentation**:
The word boundaries produced by LibLCM WordMaker's writing-system-configured maximal-run rule,
including its Unicode and numeric behavior. Existing FieldWorks segmentation remains authoritative
for text already segmented in a FieldWorks project.
_Avoid_: Machine Latin tokenization, universal tokenizer

**Wordform**:
A written word form considered independently of any particular place it occurs.
Many occurrences can share one wordform; its spelling alone does not decide its language.
_Avoid_: Token, occurrence (for the form)

**Occurrence**:
One instance of a wordform at a particular span in source text, retaining its original surface and
location. Repeated occurrences of the same wordform are distinct evidence-bearing instances.
_Avoid_: Token, wordform (for the instance), assessment case (as a synonym)

**Vernacular parse**:
The morphological analyses of an occurrence under the language project's grammar, reported with
their completion state. They remain separate from other Language Packs' analyses, Dictionary pack
evidence, and language-detection hypotheses.
_Avoid_: Spelling verdict, foreign-word filter

**Dictionary pack**:
A separable, data-only spelling and language-evidence bundle: Hunspell `.dic`/`.aff` data, word-list
data, and an optional n-gram profile. It retains its own language, coverage, source, version, and
licence identity, separately from a PanGloss Language Pack.
_Avoid_: Contact-language pack, Language Pack, executable plugin

**N-gram profile**:
A language-specific summary of short-sequence frequencies used as language-detection evidence.
It is optional data in a Dictionary pack, not a grammar or spelling verdict.
_Avoid_: Grammar analysis, exclusive language label

**Word evidence**:
The attributed parser, dictionary, word-list, detection, and correction observations about an
occurrence. These observations can coexist without deciding its intended language or human spelling status.
_Avoid_: Real-word verdict, approval

**Language detection**:
The proposal of one or more possible languages from text and available language resources.
It permits uncertainty and does not assign exclusive language membership to an occurrence.
_Avoid_: Language verdict, automatic exclusion

**Language candidate**:
A possible language for an occurrence or a part of a segmentation alternative. Its evidence may
come from Dictionary packs or Language Packs, alongside detection hypotheses, with any misspelling
flag and correction suggestions retained.
_Avoid_: Exclusive language label, confirmed language

**Valid language word**:
An occurrence with a valid analysis from a Language Pack or spelling acceptance from a Dictionary
pack in a named language. This is resource-relative evidence, not a human spelling judgement.
_Avoid_: Approved word, universally correct spelling

**Misspelled language word**:
A language candidate flagged as a possible misspelling in that language, carrying correction
suggestions. It is distinct from valid language-word evidence and from an unknown word, and is
counted separately from valid words.
_Avoid_: Invalid vernacular word, automatic correction

**Correction suggestion**:
A proposed replacement spelling for an occurrence, attributed to the language resource that
suggested it. The original occurrence is preserved until a caller or person chooses a replacement.
A Suggestion is a Correction suggestion that the occurrence's Spelling source has verified.
_Avoid_: Word prediction, intended spelling (as a fact)

**Spelling source**:
The one resource that decides whether a word is spelled correctly in a language: its grammar or a
dictionary, never both. A language with neither is unchecked and stays quiet.
_Avoid_: Checker, speller (for the resource), engine

**Check verdict**:
The answer to whether a word is spelled correctly in a language, named for the Spelling source that
decided it: accepted, not recognized (a grammar did not accept it), misspelled (a dictionary rejected
it), or wrong-script. A grammar suggests and never accuses, so only a dictionary says misspelled. A
not-recognized or misspelled verdict is a Misspelled language word. A language with no Spelling source
runs no check, so it gets no verdict and is not an Unknown word.
_Avoid_: Spelling error, invalid word

**Suggestion**:
A Correction suggestion offered for a word, with a kind (case, script, diacritic or edit) and always accepted
by the Spelling source, so a correct word gets none.
_Avoid_: Autocorrect, prediction

**Wrong-script word**:
A word whose letters include look-alikes from another script and which is accepted once they are replaced
by the language's own letters. It is its own Check verdict, carries that fix, and is never silently
folded.
_Avoid_: Mixed-script word (as the verdict), homoglyph, normalization

**Cost table**:
A sparse table of the cost of each substitution, insertion, deletion and transposition between graphemes,
which orders and ranks Suggestions. Without one every edit costs the same. It carries keyboard knowledge
as numbers so the speller needs none.
_Avoid_: Keyboard profile, confusion matrix

**Unknown word**:
An occurrence for which completed checks provide neither valid language-word evidence nor a
misspelled language-word candidate from the resources checked. It is not a nonword verdict;
unavailable, incomplete, or unattempted checks remain explicit.
_Avoid_: Nonword, misspelled by default

**Language ambiguity**:
Evidence supporting more than one possible language for an occurrence or wordform, without an
exclusive assignment. The candidates remain available with their analysis and segmentation evidence.
_Avoid_: Wrong language, human uncertainty (as if it were a judgement)

**No-analysis**:
The absence of a valid language analysis among completed checks for an occurrence or wordform.
Misspelling candidates remain separate evidence; incomplete or unattempted checks are not negative results.
_Avoid_: Nonword, incomplete analysis

**Screen**:
An FST-only pass over a list of wordforms that gives each one a screen outcome, with no HermitCrab
confirm. It keeps no results between runs; the caller stores, compares and queries them.
_Avoid_: Parse, scan, propose (for the command)

**Find-a-morpheme**:
The user-facing name for a screen with marked queries: the person picks an entry or an affix, and the
screen reports which wordforms in a list can use it, without parsing them. The engine terms are
`screen --query` and marked query.
_Avoid_: Search (for the feature), regex

**Build-a-word**:
The user-facing name for generation: the person gives a root and morphemes, and gets back the inflected
wordforms the grammar builds from them. The engine term is `generate`.
_Avoid_: Synthesis (for the feature), inflector

**Cascade runtime**:
The live half of the lazy cascade: layers, the lazy product, the screen and the marked query screen,
in the `pg-cascade` crate. It runs a layer stack; it never builds one, so it depends on no compiler
crate and builds for wasm32. The half that builds layers (`pg-foma`) and the quarantined proposer sit
outside it.
_Avoid_: Cascade backend (for the crate), FST runtime

**Layer stack**:
The compiled layers of one grammar, top (lexicon) to bottom (`Repr`), with the character table of the
word tape (`CascadeLayers`). A layer stack is not a Dictionary pack: a pack is a loadable grammar
artifact, a layer stack is what the screen runs over.
_Avoid_: Pack, cascade file

**Screen outcome**:
One of `yes` (with candidate morpheme sets, a proven superset of HermitCrab's readings), `no`
(no HermitCrab analysis exists) or `undecided` (the check did not finish, with a named budget or
construct as the reason).
_Avoid_: Unknown (already means an Unknown word), coverage (for a `yes`)

**Undecided**:
A screen outcome for a wordform whose check stopped at a budget or a construct the FST cannot build.
It is never a negative result.
_Avoid_: Unknown, no, refused (for the outcome)

**Construct disposition**:
One of compiled, safely overapproximated, peeled outside the FST, confirm-only, or detected unsupported.
_Avoid_: Done, covered

**Supported construct variant**:
A variant whose disposition is not detected unsupported and whose disposition-specific oracle gates pass. A construct variant is one concrete form of a construct kind (non-recursive versus recursive compounding are two variants of compounding); it is the unit that is admitted or refused, witnessed by fixtures, and counted for coverage.
_Avoid_: Detected construct, configuration (for a variant)

**Construct witness**:
A positive and negative oracle-backed pair proving that a semantic variant is exercised and distinguished. For detected unsupported variants, it proves reliable detection and rejection, not compilation support.
_Avoid_: Fixture coverage

**FieldWorks source witness**:
A LibLCM-authored project that shows a grammar can come from real FieldWorks data. It proves where a grammar came from, not how it behaves, so it is not a Construct witness.
_Avoid_: Witness (unqualified)

**Interaction coverage**:
Oracle-backed evidence for declared combinations of two or more semantic variants, normally selected by a pairwise covering array before seeded fuzzing.
_Avoid_: Full coverage

**Corpus recall**:
Containment of every oracle analysis in the proposer-to-confirm result for a declared corpus and denominator.
_Avoid_: Word coverage, language coverage

**Supported language**:
A grammar whose declared corpus has complete corpus recall, has a correctness-admitted route, stays
within its configured production execution limits, and exercises no detected-unsupported construct. A complete
stress result outside those limits is evidence about representability and cost, not by itself a
supported-language or production-readiness claim.
_Avoid_: Parses some words, corpus covered

**Honest unsupported**:
A semantic variant that is detected and reported before compilation rather than silently mistranslated.
_Avoid_: Done, harmless skip

**Compile execution limits**:
The ratified finite `ExecutionLimits`: 1 GiB serialized payload, 10 GiB committed process-tree
memory, and 10 minutes of construction plus serialization wall time. They are not named envelopes
and do not affect artifact identity. The worker/containment substrate enforces all three; production
spawn wiring remains deferred, so this does not claim that every production compile is contained.
_Avoid_: Resource envelope, watchdog, sampled RSS

**Logical work budgets**:
Apply-time counters that bound per-word analysis work. Legacy compile-time refusals remain temporarily and are deleted after every compile execution limit is enforced.
_Avoid_: Hard limits

**Diagnostic run**:
An observational run that reports correctness, timing, and resource evidence without by itself certifying construct support or a supported language.
_Avoid_: Certification

**Frozen HermitCrab model**:
The closed semantic surface already represented by the complete Rust HermitCrab port. Bug fixes may correct behavior, but no new grammar constructs or model features are expected.
_Avoid_: Extensible grammar model

**Compilation authority**:
The trusted native PanGloss tooling that converts a grammar into a validated, versioned analysis artifact under configured execution limits.
_Avoid_: Browser compiler

**Capability profile**:
The explicit set of operations exported by a particular PanGloss build. Hosts query it rather than
assuming that inference, Rust-HermitCrab diagnostics, FST compilation, or grammar comparison is
universally present. Unsupported requests return a typed
`unsupported_capability` outcome; unavailable capabilities are not inert WASM exports.
_Avoid_: One universal runtime, hidden compiler

**PanGloss Runtime**:
The inference distribution. Native Runtime is `pangloss-runtime`; WASM is another Runtime build.
It loads Language Packs and Dictionary packs and performs analysis, spell checking, glossing, and
supported packaged Rust-HermitCrab diagnostics. It physically excludes grammar/FST compilation.
A process may load multiple packs as isolated immutable handles; every request names its handle and owns independent
scratch, budget, trace, and cancellation state.
_Avoid_: Lean SDK, browser compiler

**PanGloss SDK**:
The native build/integration distribution. It contains the exact PanGloss Runtime plus the additive
`pangloss-build` library, C headers, CLI, and PowerShell tooling for grammar import, compilation,
health diagnostics, and report generation/comparison. SDK and Runtime share a major/minor
compatibility line. Each SDK bundle ships one exact tested Runtime build; an externally supplied
patch-level Runtime may interoperate only when the declared ABI/package compatibility check passes.
_Avoid_: Full runtime

**Analysis artifact**:
A single, self-contained, versioned, fingerprinted file containing the precompiled FST proposer network and the matched runtime grammar data required by the Rust HermitCrab port to confirm and complete analyses. It is produced by the compilation authority and consumed without rebuilding the FST.
_Avoid_: WASM grammar

**PanGloss Language Pack**:
The Language Pack is specifically the `.pgpack` grammar analysis artifact: a data-only runtime
plugin containing the proposing FST, matching Rust-HermitCrab runtime data, configured compact
diagnostic symbols, and package metadata. It cannot contain WASM modules, native libraries, scripts,
or executable extensions. A Language Pack may supply the vernacular grammar or an additional
contact-language grammar; new engine behavior requires a PanGloss Runtime release.
_Avoid_: Dictionary pack, language-resource umbrella, executable plugin, compiler bundle

**Build report**:
An immutable artifact describing one compilation attempt: inputs, effective compiler budgets,
construction outcome, compiled-model fingerprint, FST measurements, and compiler-health findings.
It does not contain word-test results and is not mutated if that model is later serialized as a
Language Pack. The package carries its own identity; a same-invocation write result may report its
path/hash separately.
_Avoid_: Test report, evidence bundle

**Assessment report**:
An immutable artifact describing one caller-supplied word-set run against one compiled model and
named pipeline: context, effective apply budgets, atomic word outcomes, canonical analysis sets,
and runtime evidence. Semantic deltas compare assessment reports only.
_Avoid_: Build report, mutable retry log

**Assessment suite**:
A caller-owned, versioned collection of cases with authoritative order and an optional executable
expectation per case. PanGloss validates and executes a suite and never authors, amends, or
re-adjudicates one.
_Avoid_: Test corpus, word list

**Assessment case**:
One entry in a suite, identified by an opaque caller-issued case ID that is the only join key
between two runs. Two cases may share a surface form and remain distinct, because a case is a
question the caller is asking, not a word.
_Avoid_: Test word, corpus entry

**Analysis failure narrative**:
A pruned prose rendering of why particular analyses were not produced for one word: which candidate
parses were attempted, where each was rejected, and under which typed failure reason. It states
observed rejections, never a root cause or a prescribed grammar edit.
_Avoid_: Trace dump, diagnosis, explanation of the bug

**Analysis-only runtime**:
A runtime that loads a validated analysis artifact and performs bounded analysis but cannot construct or recompile its proposer network. PanGloss WASM is an analysis-only runtime.
_Avoid_: WASM compiler

**First-class platform**:
A production target required to provide the same public behavior, execution-limit outcomes, and conformance evidence as its peers. Windows and Linux are first-class PanGloss platforms.
_Avoid_: Primary platform, CI-only platform

**Evidence availability**:
The recorded state of an optional external corpus, submodule, oracle executable, or quiet benchmark environment. Unavailable evidence is reported explicitly; it does not prevent independent implementation or self-contained verification from proceeding.
_Avoid_: Environment hard gate

**Package license declaration**:
Optional, self-declared licensing and publisher metadata carried by an analysis package. A signature can authenticate who made the declaration, but neither the declaration nor its signature grants or denies permission to analyze.
_Avoid_: License enforcement, entitlement

**FST compilation health**:
The compiler-owned assessment of whether a grammar's FST construction and use are predictable, bounded, compact, and actionable. It describes computational consequences, not linguistic quality.
_Avoid_: Grammar quality, language quality

**FST health finding**:
A stable coded compiler diagnostic with severity, phase, affected constructs, measured or predicted values, thresholds, and applicable remedies.
_Avoid_: AI grammar advice

**Backend advice**:
Remedies a language owner can apply to their GRAMMAR to make a backend able to represent it. A
condition no grammar change addresses -- an absent compiler, a crashed build -- is reported as a
typed finding and carries no advice, because advice is rendered as a change the reader should make.
See `docs/adr/0007-advice-recommends-grammar-changes-only.md`.
_Avoid_: Troubleshooting, operational guidance, "how to fix PanGloss"

**FST health severity**:
The graded computational/readiness finding for one backend attempt: Ideal, Info, Warning, or Error.
Warning identifies cleanup or cost concerns while a complete route remains available. Error means the
attempt is not production-ready under the managed production budget; it remains diagnostic evidence
and is not a publication decision.
`Critical` is reserved for a correctness/capability gap, not a size band. Health severity never
changes the correctness/representability disposition.
_Avoid_: Supported language status, correctness verdict, "Error cannot be attempted"

**FST correctness disposition**:
The binary representability result for one backend: admitted when a complete recall-preserving route
is proven, refused when the backend cannot represent the grammar or cannot prove complete construction.
The latter is a correctness gap, normally reported as Critical. A refusal is never silently converted
to a trusted artifact.
_Avoid_: Cost band, readiness score, "probably correct"

**FST production admission**:
The normal release decision requiring a correctness-admitted backend, a complete certificate and
finalized payload, and health no worse than Warning under the managed production budget. A diagnostic
run with Error health remains production-unready.
_Avoid_: Stress success, capability override

**Semantic uncertainty**:
A condition where the compiler cannot preserve every analysis required by the frozen HermitCrab model. It fails closed rather than producing a knowingly incomplete analysis artifact.
_Avoid_: Performance risk

**Cost uncertainty**:
A condition where compilation is recall-preserving but its resource cost cannot be bounded accurately before execution. It is attempted inside the configured compile execution limits; uncertainty alone is not a Critical finding.
_Avoid_: Unsupported semantics, automatic rejection

**Managed closure-work budget**:
The frozen internal budget used to characterize TunedSurface composite closure. The compiler records
the raw closure-work measurement and terminal finding; it does not expose a named profile switch or
silently widen the budget.
_Avoid_: Automatic backoff, unlimited build, disabled limits

**Proven work bound**:
An exact value or conservative mathematical lower bound derived from compiler inputs, suitable for proving that an operation cannot fit within its remaining logical budget. A heuristic estimate is diagnostic evidence, not a rejection proof.
_Avoid_: Guess, expected size

**Semantics-preserving compiler transformation**:
An internal lowering or optimization with a compiler-owned correctness argument that preserves the complete HermitCrab analysis set. Potentially meaning-changing grammar edits, including rule reordering or added constraints without such a proof, are recommendations only.
_Avoid_: Automatic grammar repair

**Propose-and-confirm invariant**:
The PanGloss FST may safely overapproximate by proposing analyses that the matched Rust HermitCrab runtime rejects, but it must not omit a valid HermitCrab analysis. Proposal volume and confirmation work are first-class resource-health dimensions even when the final confirmed set is correct.
_Avoid_: FST-only correctness, free false positives

**Atomic word-analysis result**:
Either the complete confirmed analysis multiset for one word or a typed incomplete outcome. Partial analyses and counts may be diagnostic evidence but are never presented as a definitive result. In a batch, completed words remain valid and incomplete words may be explicitly retried with caller-selected apply budgets.
_Avoid_: Best-effort analysis result

**Batch analysis outcome**:
An ordered collection of atomic per-word outcomes under both per-word and cumulative batch budgets. A word is complete, incomplete if its analysis started but exhausted a limit, or not attempted if the batch stopped before it began.
_Avoid_: All-or-nothing batch

**Named analysis pipeline**:
An explicitly caller-selected runtime path reported with every outcome. Normal deployable analysis is FST propose plus Rust HermitCrab confirmation; Rust HermitCrab-only analysis is also supported for engine integration, parity, and detailed parse-failure diagnostics. No failure changes pipelines implicitly.
_Avoid_: Automatic engine selection

**Semantic analysis equality**:
Equality of completed, deduplicated analysis sets by complete structured analysis identity rather than output order, diagnostic trace, timing, serialized bytes, or duplicate discovery count. Combined FST-plus-HermitCrab results must equal Rust HermitCrab-only results for the same package, inputs, and options; incomplete outcomes are not comparable. Duplicate copies remain attributed diagnostic evidence.
_Avoid_: Byte-perfect parity

**Structured analysis identity**:
The versioned canonical projection of C# Machine `WordAnalysis.Equals`: ordered stable morpheme identities, root-morpheme position, and category/POS. A self-contained value composed of stable source keys, never a reference resolved against a compiled model, so it stays meaningful when the grammar that produced it has changed or become unloadable. Rust's `guessed` flag is a required separately reported annotation for Rust-to-Rust equality. Gloss, surface shape, properties, duplicate counts, discovery order, paths/traces, timing, counters, prose, and serialization formatting are diagnostic or presentation evidence, not core identity.
_Avoid_: Gloss identity, trace identity, ordinal identity

**Stable source key**:
The identity a grammar construct carries in its authored source — the MSA or entry GUID for LibLCM-derived grammars, the `id` attribute for HC XML — retained through compilation so it survives grammar edits. Compiler-assigned dense ordinals are internal addressing and shift whenever authored content is added or reordered.
_Avoid_: Morpheme index, dense id, HVO

**Analysis annotation**:
A property reported alongside a structured analysis that is not part of its identity, such as `guessed`. Two analyses whose identities match but whose annotations differ are the same analysis observed differently, never an addition paired with a removal.
_Avoid_: Identity field, analysis flag

**Underdefined project**:
A project whose authored phonology leaves something a parse depends on undefined: a letter with no segment definition, a phoneme with no features, or an environment naming a class that does not exist. PanGloss runs an underdefined project anyway, supplying provisional definitions, whatever parser FieldWorks has selected. An underdefined project is a normal starting point on the way to a fully defined one, not an error.
_Avoid_: Incomplete grammar, invalid grammar, XAMPLE project (as if the selected parser mattered)

**Provisional definition**:
A definition PanGloss supplies for something an underdefined project leaves undefined, chosen to match or exceed what XAMPLE does with the same project, and reported to the author as information naming what was undefined and what was assumed. A provisional letter is one of the language's own exemplar letters, longest first (so `ch` is one letter), and otherwise one visible character (so `ã` is one letter however it is typed). A provisional letter belongs to no natural class that names letters or requires a feature value, and an authored phoneme with no features belongs to no class that requires a feature value; a class with no conditions still matches both. The author replaces a provisional definition by defining the thing; PanGloss never silently keeps one.
_Avoid_: Guess, guessed segment (guessing is root guessing), inferred definition, substrate completion (in user-facing text)

**Partial-feature grammar**:
A grammar whose phonemes carry some phonological features but not others, anywhere on the continuum from an XAmple-style featureless grammar (bare spelled letters) to a full HermitCrab feature grammar. PanGloss deliberately covers the whole continuum, because a phoneme gains features one at a time and every stage must work without a complete feature set. Where hc.dll's behaviour comes from a missing feature (a featureless segment's built-in spelling restricting an undone modification, a subsumption test failing on a segment with no value), PanGloss keeps the generous behaviour a grammar with the feature would show, as a recorded divergence (ledger 128 and 129, `docs/adr/0009-partial-feature-grammars.md`). A missing feature value is compatible with a `[feature:-]` condition, never a failure.
_Avoid_: Incomplete feature set, defective grammar, broken grammar

**Divergence**:
Any deliberate or discovered difference between PanGloss's analyses and C# HermitCrab's for the same grammar and word, including every behaviour that provisional definitions introduce. Every difference planned to stay is recorded in the divergence ledger and checked by an oracle gate; planned fixes are GitHub issues.
_Avoid_: Deviation, extension (as if exempt from the ledger)

**Readiness verdict**:
A human-facing summary of one grammar and pack against a threshold policy: thresholds met, not yet, or not supported. It reports only what it measured; meeting every threshold is not a correctness verdict and does not make a supported language.
_Avoid_: Certified, certification

**Stored-analysis key**:
What FieldWorks records for a stored analysis of a wordform: for each morph in order, its allomorph, MSA and inflection type. It omits root position and category, so analyses that differ only in those are one stored analysis. Comparing PanGloss's analyses with a project's stored analyses uses this key; comparing PanGloss with C# HermitCrab uses the full structured analysis identity.
_Avoid_: Analysis identity (for stored analyses), WfiAnalysis match

**Reproducible assessment**:
An assessment whose case outcomes were decided only by deterministic logical budgets, so re-running it anywhere yields the same outcome digest. A wall-clock word timeout or compile execution limit firing makes the assessment unreproducible, which is recorded on the report rather than hidden, since the same run on another machine could have completed.
_Avoid_: Stable report, deterministic run

**Outcome digest**:
The digest answering whether a grammar behaved differently: case outcomes and deduplicated structured analysis sets, deliberately blind to engine version, budgets, pipeline, and duplicate counts. It survives a PanGloss upgrade that changes no analysis.
_Avoid_: Result hash, quality digest

**Semantic digest**:
The digest answering whether two runs were the same run: everything the outcome digest covers plus the run's own evidence — duplicate counts, effective budgets, pipeline, importer and compiler versions, model fingerprint, and source hash. It changes whenever the engine did different work, even when every analysis is identical.
_Avoid_: Content hash, run id

**Upstream semantic precedent**:
The relevant behavior and public contract already established in Machine and, where applicable, LibLCM. PanGloss adopts that linguistically designed, production-tested behavior by default. A deliberate divergence requires cited source evidence, a reason the precedent is unsuitable, compatibility consequences, and focused parity/regression tests.
_Avoid_: Clean-slate redesign, assumed equivalence

**Duplicate analysis evidence**:
The count and provenance of repeated copies of one semantic analysis before result deduplication. Duplicates do not change semantic parity, but are first-class FST/runtime health evidence because overlapping proposal paths or rules may produce large redundant confirmation work.
_Avoid_: Extra semantic analysis

**Expanded copy**:
One of the several rules or allomorphs that one lexical source expands into when a grammar is loaded or compiled: one per MSA, environment, circumfix pairing or variant stem. Every expanded copy of a source obeys the same ad hoc prohibitions. An expanded copy repeats a rule; a duplicate analysis repeats a result.
_Avoid_: Registered copy, duplicate, instance

**Cross-engine validation batch**:
A native CLI/PowerShell validation run over a caller-supplied word set. It compares the combined pipeline with Rust HermitCrab-only and can additionally invoke C# HermitCrab for HC-XML source grammars. It reports authoritative comparison evidence and availability, never a publish/deny decision; C# execution is never included in WASM.
_Avoid_: Runtime oracle, publication gate

**FieldWorks investigation handoff**:
A machine-readable assessment-delta or trace-diagnostic record for a changed word containing grammar fingerprints, semantic
deltas, associated stable source IDs, suggested trace filters, trace references, and evidence
completeness. It supports a caller-owned FieldWorks or AI diagnostic UI but neither asserts a root
cause nor instructs, launches, or controls FieldWorks.
_Avoid_: FieldWorks automation, automatic grammar repair

**Grammar delta comparison**:
A before/after run over a caller-supplied word set used to show how an intentional grammar, stem-data, option, engine, or policy change affects semantic analyses, duplicates, diagnostics, and health. Each side records its context, but differing context does not prevent execution or suppress the delta.
_Avoid_: Strict parity gate, automatic improvement verdict

**Golden-set diff**:
An exact comparison between observed semantic analysis sets and caller-supplied expected sets, reporting missing, unexpected, and matching identities plus incomplete/unattempted outcomes. It is evidence about agreement, not a PanGloss judgment of linguistic quality or a single closeness score.
_Avoid_: Grammar score, automatic quality verdict

**Golden proposal**:
A separately written candidate golden artifact generated from completed observed results, carrying its source context and a diff from the current golden. Validation never overwrites or mutates an input golden; adoption is an explicit caller-owned review action.
_Avoid_: Bless current output, automatic baseline update

**Analysis breadcrumb**:
Compiler/runtime-owned factual provenance for an observed proposal, confirmation, result, duplicate, or delta: stable rule/construct IDs, named stages, path relationships, outcomes, and completeness/truncation. Breadcrumbs show participation and association; they do not claim that one grammar edit caused a semantic change.
_Avoid_: Root-cause verdict, AI explanation

**Configurable execution limits**:
All execution-limit dimensions are positive and non-disableable. Defaults are 1 GiB finalized
payload, 10 GiB committed process-tree memory, and 10 minutes for construction plus serialization.
Configured values are provenance for that attempt, not artifact identity. The internal TunedSurface
closure-work budget remains temporarily frozen pending A10.
_Avoid_: Unlimited, disabled limit, profile identity

**Characteristics profile**:
The total, fail-closed projection of a grammar-plus-stem-data compilation input onto the constructs, configurations, cardinalities, and scale dimensions that determine compiler capability and cost. Produced by an enumerator exhaustive over the frozen model; an unrecognized construct is a build break, never a silent omission.
_Avoid_: Grammar summary, feature flags

**Capability envelope**:
A compilation stage's oracle- or proof-backed statement of the construct configurations it faithfully handles, the interactions it is proven orthogonal across, and the cardinalities it accepts. Envelopes compose bottom-up over a compilation plan; an interaction neither proven orthogonal nor proven-together fails closed.
_Avoid_: Feature list, supported flag

**Capability predicate**:
An oracle-verified proof obligation that discharges one characteristic (or an interaction of several) at a plan node, returning `Admit`, `ConfirmOnly`, or `Refuse`. It is conservative: it may over-refuse but must never admit a configuration that could omit a valid analysis. Predicates are what the capability envelope is composed from.
_Avoid_: Check, rule (unqualified)

**Cross-table respelling**:
A root entered on a non-final stratum surfacing spelled by the final stratum's character table, because a segment is its feature bundle and each table only spells that bundle for its own stratum. No phonological rule is involved; the final-table segment carrying the same bundle is the spelling. Distinct from a shared representation (two tables spelling a segment alike) and from rewrite-rule feature erasure, which was once wrongly blamed for it.
_Avoid_: Feature neutralization, wrong-table resolution, analysis-side erasure

**Confirm-only by default**:
The standing rule that a construct's proposer over-approximates (proposes the superset) and confirm prunes, unless a proven no-false-negative argument licenses the FST to admission-filter. Admission-filtering is an optimization with a proof obligation; absent the proof the verdict is `ConfirmOnly`. This makes "never under-propose" structural rather than a matter of per-author diligence.
_Avoid_: FST filtering as the default, propose-narrow

**Parallel-independence**:
The general form of the interaction predicate proving two composition branches may be merged by union: neither branch's rewrite reads or deletes what the other touches (graph-transformation theory's Local Church-Rosser condition; feeding/bleeding disjointness is the phonology-specific special case). Proven pairwise by critical-pair enumeration over the constructs actually present; this is how "proving orthogonality retires combination space" becomes a finite checklist.
_Avoid_: Independence (unqualified), commutativity (as if free)

**Characteristics check**:
The unifying accept/refuse decision matching a characteristics profile against the composed capability envelope, recording why. It hard-fails any grammar using a not-proven-faithful configuration (an honest carve-out) and never converts a cost prediction into a correctness verdict.
_Avoid_: Validation pass, lint

**Capability evidence provenance**:
Whether a "supported" claim rests on behavioral oracle witnesses (the black-box lexc mainline) or a structural proof over controllable composition (the P6 path). The two are distinguished in the profile and never conflated; presenting a behavioral pass as a structural guarantee is overclaiming.
_Avoid_: Supported (unqualified)

**Conformance coverage gate**:
The CI check that makes "supported" mean "proven accurate": a construct or configuration may not flip from fail-closed to supported unless the in-repo conformance suite exercises it and passes. The capability registry is cross-checked against conformance coverage, and marking anything supported without a covering, passing fixture breaks the build. This is how the claim "if a grammar compiles, it is accurate" is mechanically enforced rather than promised — the conformance suite is the gate through which a construct earns "supported."
_Avoid_: Certification, sign-off (there is no separate terminal certification stage; ground truth is committed per-fixture and integration tests run the current engine against it)

**Capability enforcement**:
The normal compiler policy always applies capability predicates and fails closed when complete
construction cannot be proven. `--allow-unproven` is an explicitly degraded diagnostic path, never
an alternative way to obtain a trusted or publishable result.
_Avoid_: Public production selector, correctness proof

**Compilation plan**:
A first-class, enumerable description of one legal composition topology for a grammar. Multiple plans may pass capability for one grammar; because every capability-passing plan is recall-preserving, all produce the identical confirmed analysis set and differ only in cost.
_Avoid_: Build path, pipeline (unqualified)

**Plan node**:
One node of a compilation plan's content-addressed DAG, drawn from a closed kind set (`Leaf`, `Compose` — n-ary, with a separate physical strategy — `Union`, `Gate`, `Replace`). Node identity is content-addressed (a function of kind, children, and config) so identical sub-plans share one identity, storage, and measurement, and each node is individually addressable as a coverage/fuzz target.
_Avoid_: Stage, pass (unqualified)

**Differential-correctness oracle**:
The check that builds two or more capability-passing plans for one grammar and asserts their confirmed analysis sets are identical per word; disagreement is a predicate bug (a plan was admitted that is not recall-equivalent), reported with the shortest disagreeing word and the set difference. Because every capability-passing plan is recall-preserving, agreement is required, not hoped for. (Novel: combines sound over-approximation with differential testing; no prior art.)
_Avoid_: Regression diff, A/B test

**Language-preserving operation**:
An FST operation that changes representation but not the recognized relation (trim/coaccessible, epsilon-removal, determinization-where-valid, minimization). Only language-preserving operations are permitted anywhere in a proposer pipeline; anything that can change the relation (beam pruning, top-k/best-path shortcuts) is forbidden in propose and confined to confirm/ranking. This is the mechanical guarantee behind propose being a sound over-approximation for recall.
_Avoid_: Optimization (unqualified), pruning (as if always safe)

**Projected cost**:
A calibrated heuristic estimate carrying an error bound, used to rank compilation plans before building. Overlapping bounds mean "close" — build the top candidates and measure. A point estimate never prunes a candidate by itself, and projected cost is never a correctness gate.
_Avoid_: Cost, size (as if exact)

**Work steps**:
The per-word counter of analysis work that enforces the logical work budget. It decides when a word caps, and it is not a measure of time.
_Avoid_: Steps, parse time

**Parser work**:
A deterministic estimate of the instructions one word's parse takes, built from work steps and other counted quantities. It covers parsing only and is compared only within one PanGloss version. It decides nothing in a parse. Commands and files still name it `cost`.
_Avoid_: Parse cost, cost (unqualified), score

**Instructions**:
The count of machine instructions a run retired. It is the verdict on any speedup, because machine load does not move it.
_Avoid_: Cycles, speed

**Wall time**:
Elapsed time on a clock: what a person waits for. Machine load moves it, so it never decides a comparison on a shared machine.
_Avoid_: Time (unqualified), latency

**CPU time**:
The time a processor spent running a command, user plus system. Load moves it less than wall time, but it still moves.
_Avoid_: Time (unqualified)

**Phase**:
One job within a run: import, compile, parse or facts. Each is measured on its own, because a change to one leaves the others untouched.
_Avoid_: Stage (for this meaning), step

**Algorithmic change**:
A change that does less counted work, so work steps or other counted quantities fall.
_Avoid_: Optimization (unqualified)

**Constant-factor change**:
A change that keeps the counts and makes each unit cheaper. Work steps and parser work do not move; only instructions show it.
_Avoid_: Optimization (unqualified), micro-optimization

**Committed plan**:
The reviewed compilation plan recorded authoritatively in grammar configuration and used by every normal build for reproducibility. Distinct from the derived plan cache, a disposable fail-safe local optimization that is never authoritative over it. A tuning run proposes a plan diff; committing it is an explicit human-reviewed action.
_Avoid_: Cached plan (as authoritative), default path

**Runtime feature set**:
The versioned set of runtime operations, payload-format versions, and core (foma/HC-port) semantic versions that a Language Pack requires and a PanGloss Runtime provides. A pack loads iff its required set is contained in the Runtime's provided set. It concerns runtime features only, never grammar constructs, which the compiler has already lowered into generic FST and runtime data.
_Avoid_: Engine version (as the compatibility key), API level

**Append-only runtime compatibility**:
The invariant that a Runtime's provided feature set only ever grows and an existing behavior is never altered in place, so every older pack's required set stays contained and old packs run unchanged on newer engines forever. Forward incompatibility is allowed — a new pack needing a feature an older engine lacks yields a typed upgrade request. A genuine non-additive change is a rare, carefully staged major-version event that recompiles grammars, never a silent in-place behavior swap.
_Avoid_: Semver compatibility, breaking patch

**Added stem**:
A stem a person adds for a word the grammar does not recognize, stored with a word class from the grammar and an optional gloss. A name is an Added stem in a proper-noun class. Added stems are kept in one `LexiconDocument` per grammar, the file handed to Motif. In code the stem is a supplied root.
_Avoid_: Name list, supplied root (outside code), user dictionary
