# PanGloss work for morpheme-level LMs: plan (draft, 2026-12-21)

**Status: PROPOSED.** Nothing here is built. It assumes, as the owner directed, that one of the
morpheme-LM ideas will work (research in linguistic-assistant `research/morphlm/`, branch
`research/morphlm`), and lists what PanGloss must provide either way.

## Lede

The biggest piece is a **next-morpheme mask**: a per-word automaton built deterministically from
the grammar. Given the first k morphemes of a word, it returns the morphemes that may come next and
whether the word may end. It is a **superset** of what Hermit Crab accepts: never hides a valid
choice, may allow some that `generate` later rejects. PanGloss has no such thing today. The foma
proposer whose analysis side carried morpheme tags was removed (#1270, ADR 0026). The cascade's tags
ride a surface-token tape through phonology, so they cannot be projected cleanly. It has to be
built new from the grammar model. Most of its parts exist already: slot order from compiled
templates, the feature closure in `pass_model.rs`/`head_class.rs`, root classes from
`inventory.stemClasses`, and typed refusals from `cascade_intersect/refusal.rs`.

Four smaller pieces support it: a morpheme vocabulary export, POS and features on analysis rows, a
helper from a morpheme path to a `generate` request, and the P0 measurements.

## What the caller needs

linguistic-assistant `research/morphlm` trains and decodes with the mask, so it needs:

1. **The vocabulary.** Every morpheme with a stable id and its "class token" (the two-token idea:
   what kind + which one).
2. **The automaton as data**, exported once per grammar. Training queries the mask millions of
   times, and a serve round trip per step is too slow.
3. **A runtime query** (serve op) for apps, later Vern's predictive typing.
4. **A way to spell a path:** morpheme path → `generate` request → surface.
5. **Analysis rows with POS and features**, to build the factored word-slot streams.

## The root-first problem, and why the two-token idea solves it

In surface order a word may start with prefixes, before the root is known. Which prefixes are legal
depends on the root's POS, inflection class, MPR features and stem name. The investigation found
this to be the main risk.

The fix is the owner's own two-token split. The automaton's alphabet has **root-class tokens**:
`inventory.stemClasses` signatures (POS + features + MPR, plus stem-name and inflection-class
distinctions where a rule reads them). Each word path is:

```
prefix* · ROOT-CLASS · root · suffix*
```

Before the root, a state carries the set of root classes still compatible. The class token narrows
that set to one. The root token then chooses an entry within the class, which the mask lists from
the lexicon. For stem-first decoding (the LM design), the query starts with the class: the same
automaton, entered at the class token.

## Work items

| # | Item | Size | Depends on |
|---|---|---|---|
| W0 | Owner calls (below) and one tracking issue naming the caller | small | — |
| W1 | Morpheme vocabulary export | small-medium | W0 |
| W2 | The morphotactic automaton (core) | large | W0 |
| W3 | Export the automaton as data, and add a serve op plus CLI twin | medium | W2 |
| W4 | Soundness gate and exactness measurement | medium | W2 |
| W5 | Morpheme path (surface order) → `generate` request helper | medium | W2 |
| W6 | POS and features on `batch --analyses` rows | small | W0 |
| W7 | P0 measurements from `PLAN.md` | small | W5, W6 |

W1 and W6 can run beside W2 from day one. W3, W4 and W5 follow W2.

### W1: vocabulary export

Extend the existing serve `inventory` and `templates` ops (no new op; principle 11 of the API-design
skill). Every morpheme: wire `signature` (`entry:msa[:inflType]`, the authored, stable key),
gloss, kind (root, prefix, suffix, circumfix, clitic, derivational), stratum, template and slot,
required and output features. Every root class: its signature and member entries. Include
derivational and compounding rules, which `templates` currently leaves out.

HC-XML grammars have no authored identity (`authored_identity_unavailable`). For those, the export
uses the dense `MorphemeId` and says, in the document, that it is stable only for one compiled grammar.

### W2: the automaton

A new module, probably in a new crate `pg-morphotactics`, so that `pg-cascade` stays the screen.
Built once per grammar, on the explicit request of an export or a serve session. It is a per-grammar
index, not a word-keyed memo, but the owner should confirm (W0).

- **Alphabet:** morpheme signatures plus root-class tokens.
- **State:** stratum; template and slot position; projected feature structure (only the features some
  rule requirement names, the `pass_model.rs` projection); pending circumfix halves; the compatible
  root-class set before the root; compound depth.
- **Order:** the compiled slot list is synthesis order (suffix slots, then prefix slots reversed;
  `pg-grammar/src/compile/templates.rs:141-153`). The automaton is stored in **surface order**
  (outermost prefix first), with each arc keeping its synthesis position for W5.
- **Strata:** a linear stratum is a chain; an unordered stratum is a pool (`Pre* · id · Suf*`, as
  `zone.rs` does).
- **v1 is a superset that ignores:** MPR gating, `max_apps` counts, morpheme co-occurrence and
  adjacency, `blockable`, phonology. Its documents say `exact: false`.
- **v2 tightens:** MPR as a u64 bitset in the state (cheap); `max_apps` as bounded counters;
  co-occurrence where adjacency is local.
- **Refusals by name**, never guesses: infix, interdigitation and reduplication shapes have no linear
  "first k morphemes"; compounding beyond a depth cap; whatever `refusal.rs` already refuses. A
  refused construct makes the answer `complete: false` with a `stopReason`. It never silently narrows
  the set.
- **Size bound:** the projected feature state could blow up (`pass_model.rs` caps at 256 and falls
  back). Measure states and arcs per grammar (W4) before choosing caps. If a cap is hit, merge states
  (superset), never drop them.

### W3: export and query surface

- **Export** (primary, for training): `pangloss morphotactics --out <file>` writes one JSON document
  (`pangloss.morphotactics`, `schemaVersion: 1`): vocabulary reference, states, arcs (with synthesis
  position), final states, refusals. Python loads it and masks offline.
- **Query** (for apps): serve op `next-morphemes` `{ prefix: [signature…], rootClass?, limit? }` →
  `{ next: [{ signature, kind, classToken }], mayEnd, exact: false, complete, truncated }`, with a CLI
  twin `--request(s)`. Sorted, bounded, refusals typed. Absent flag means old bytes.
- **D19:** the mask is not top-k completion. It returns a full superset with no ranking, so D19's
  "top-k, no recall claim" contract does not describe it. Its contract is the opposite: **recall
  claimed (superset), precision measured**. Recorded here so no one reads it as a proposer mode.
- Docs: `--describe` entries, `docs/formats/morphotactics.md`, an INTERFACES row, a
  `changes/unreleased/` fragment.

### W4: soundness gate and exactness

There is no `hc.dll` counterpart, so the oracle is HC's own output, used the way the screen's fuzz
gate uses it (ADR 0017: "a `no` is never a wordform HermitCrab parses").

- **Soundness (gate, must be 100%):** every morph sequence from `batch --analyses` on the conformance
  fixtures, and on the tam, swh and sme corpora, is a path in the automaton. One miss is a bug.
- **Exactness (measured, not gated):** sample paths, spell them via W5 and `generate`, and report the
  fraction `generate` rejects. That is how much the superset over-allows, per grammar.
- **Size:** states, arcs and build time per grammar.
- Synthetic conformance-style fixtures for each construct: optional slots, circumfix, unordered
  stratum, derivation changing POS, compounding, a refused infix.

### W5: path to `generate` request

`generate` takes affixes in **generation order**, not surface order (`docs/generation.md`: surface
`SM + stem + FV + RELSUF` is requested `SM, RELSUF, FV`). The automaton's arcs carry synthesis
positions, so the helper reorders from data it already has instead of re-deriving it. Output: a
ready `generate` request, or a typed refusal (missing authored identity, a `formGuid` on an affix).
Ships as a field on `next-morphemes` paths and in the export, or as a small serve op; decide in W0
with the API-design skill.

### W6: POS and features on analysis rows

The `batch --analyses` wire row has morphs but no POS and no `syn_fs`. Add both behind
`--query-fields` (additive within the version): POS name and abbreviation, and the feature structure
as flat `feature=value` pairs. The LM's class tokens and feature factors come from these.

### W7: P0 measurements (research, no product code)

From `PLAN.md` P0, on tam and swh NTs: token and type coverage, ambiguity, OOV rescue rate, and the
wire round trip (`batch --analyses` → W5 → `generate` gives back the word). Results go here as a
report. Kill criteria stay as `PLAN.md` states them.

## W0: owner calls before code

1. **Caller and placement.** One PanGloss tracking issue naming linguistic-assistant `morphlm` as the
   caller (API-design principle 1), with W1-W7 as its checklist. ADR 0027: the mask is deployable
   tech (Vern would need it), so it lives in PanGloss.
2. **Per-grammar index.** Confirm that an automaton built once per grammar and keyed by state is not
   a memo under the memoization rules.
3. **Oracle.** Accept "soundness by replaying HC's own analyses" as the correctness contract for a
   PanGloss-only surface with no `hc.dll` counterpart.
4. **D19 reading.** Confirm the mask is outside D19 (superset, not top-k).
5. **v1 exactness.** Ship v1 as an honest superset (`exact: false`) and tighten in v2, or hold until
   MPR and `max_apps` are in.

## Not now

- **Typing-prefix constraint** (automaton B in `research/morphlm/DESIGN.md`: intersect the mask with
  the letters typed so far). It needs surface-side machinery, and it is the top-k entry point D19
  governs. Plan it after W2-W4 give real sizes.
- **A morpheme-level n-gram or LM inside PanGloss.** Models stay in linguistic-assistant until one
  beats the count baselines (`PLAN.md` P1). Only then does deployment (ADR 0027) bring one here.
- **Vern wiring.**

## Evidence

From an investigation of `main` at `1bfcf288a` (2026-12-21), read-only:
- `rust/crates/pg-foma/src/cascade_intersect/{zone.rs,pass_model.rs,head_class.rs,refusal.rs}`
- `rust/crates/pg-cascade/src/{layer.rs,readout.rs}`
- `rust/crates/pg-grammar-model/src/model/` and `rust/crates/pg-grammar/src/compile/templates.rs:141-153`
- `docs/parse-analysis-format.md`, `docs/generation.md`, `docs/formats/serve-protocol.md:631`
  (`templates`), `docs/formats/screen.md`
- `docs/adr/0017`, `0026`, `0027`; `docs/research/spellcheck/PLAN.md:2430-2455` (D19)

Stale docs found on the way: `docs/research/technique-index.md` (cites the removed
`pg-foma/src/emit.rs`) and `docs/research/predict-census-design-notes.md` describe deleted code.
