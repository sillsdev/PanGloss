# PanGloss work for the morph LM (plan, revised 2026-12-21)

**Status: PROPOSED.** Revised the same day after the owner's reframe: the morph LM models
**morphemes and the syntax between them, not word formation**. It does not care about phonology,
infixation or spelling. That removes most of the first draft: no surface-order automaton, no circumfix
pairing, no infix refusals.

The framework that uses this lives in linguistic-assistant `research/morphlm/FRAMEWORK.md` (branch
`research/morphlm`). It defines the **morph-syntax representation (MSR)** and a three-call interface:
**encode**, **constrain** and **realize**.

## Lede

PanGloss needs almost nothing new to start. The prototype *encode* is a Python adapter over surfaces
PanGloss already has (`analyze-text`, `batch --analyses --query-fields --rules-fired`, serve
`inventory`/`templates`). *Realize* is serve `generate`. The one idea that makes this cheap:

**Rule firing order is the morpho-syntactic layering.** An MSR word lists its morphemes
innermost first, as Hermit Crab applies them (`--rules-fired`). That order ignores phonology (an
infix is just a layer) and needs no surface-position logic. `generate` takes the **reverse**
(outermost first): measured 500/500 round trips on tam with the reversed order and none with
firing order. The first draft of this file said the orders were equal; that was wrong.

PanGloss work then comes in two tiers: small gap fills now if the adapter hits them, and one native
export later, once the MSR stops changing.

## Now: gap fills, only if the adapter needs them

| # | Gap | Why | Size |
|---|---|---|---|
| G1 | POS and features on `batch --analyses` rows (`--query-fields`, additive) | MSR word-level `pos` and `features`. The wire row has neither today. Skip if the adapter can join them from `inventory`/`templates` by MSA GUID | small |
| G2 | A stable link between an analysis's morphs and its `rulesFired` entries | MSR `layers` must pair each morpheme with the rule and slot that added it. If the rows only line up by position, make the link explicit | small |
| G3 | Root class id (`stemClasses` `sig_…`) on each analysis's root | The class token. Skip if it can be joined from `inventory` | small |
| G4 | Derivational and compounding rules in the `templates` inventory | The constraint table needs every layer kind, not only inflectional templates | small-medium |

Each follows the API-design skill: the caller is linguistic-assistant `morphlm` (one tracking issue
for all four), additive within the version, absent flag means old bytes, docs and a
`changes/unreleased/` fragment.

## Verdicts from the encode adapter (2026-12-21)

The linguistic-assistant adapter (`research/morphlm/interface/`, branch `research/morphlm-encode`,
pangloss 0.48.0) encoded Mark and the whole NT for tam (102,739 words, 72.6% parsed, 1.04 readings
per parsed token) and swh (142,341 words, 94.9% parsed, 1.51 readings). The encode → `generate`
round trip came back 500/500 on tam and 499/500 on swh. Gap verdicts:

| # | Gap | Verdict |
|---|---|---|
| G1 | Word-level POS **after derivation**, and features of derivational affixes, on analysis rows | **Real.** The root's POS can be joined, but a derived word's output POS is not on the wire |
| G2 | Morph ↔ `rulesFired` link | **Not a gap.** The MSA GUID pairs them exactly on all runs (0 leftovers). Make it explicit only if circumfixes need it |
| G3 | Root class id on each analysis root, or member lists on `stemClasses` | **Real.** The join works only through `lexiconSearch` feature-label matching (capped at 500 rows, fetched per form); 24 swh NT roots have no class label |
| G4 | Derivational and compounding rules (with slot or position and `msaClass`) in an inventory op | **Real.** `templates` is inflectional only, so 839 swh Mark layers have no slot, and `generate` needs an `msaClass` the adapter has to guess |
| G5 | Added roots | **Real, and blocks the pass/fail requirement.** A supplied root (serve `lexicon`, `pgl_` ids) passes `check` and shows in `lexiconSearch`, but `batch` and serve `parse` do not see it, the rows carry no provenance, and `generate` refuses a non-GUID entry id. Only the `stems` preview parses it, without `rulesFired`. Routed through the PanGloss lead (#1337) |
| G6 | Variant entries | **Real, small.** `generate` refuses a variant's MSA (`msa_not_owned_by_entry`): the row gives only the variant's own entry GUID, not the owning main entry |

## Later: native encode export

When the MSR has been stable through a few rounds of trials, move *encode* into PanGloss as one
command: text in (USFM or vref lines), MSR corpus JSONL plus grammar inventory JSON out, with
tokenizing, normalization and ambiguity in PanGloss where they belong (ADR 0027). The Python adapter
then becomes a thin caller. Version it (`pangloss.msr`, `schemaVersion`). It is a pure projection of
parse output: no memo, no new parse semantics, no oracle question.

## Later still, only if a model wins

- **constrain as a serve op**, if a hosted model needs the mask at run time. It is a walk over
  abstract slot constraints, a per-grammar table, so the memo rules are not engaged. The owner should
  confirm that before it ships.
- **Hosting a model** (~10M parameters, ONNX) inside PanGloss for Vern and other apps. The contract
  is set now in `FRAMEWORK.md` §2.3 (integer ids in, scores out). The runtime choice waits for a model
  worth hosting.

## Dropped from the first draft

The full morphotactic automaton (surface order, feature-structure states, circumfix pairing,
infix/reduplication refusals, W2-W5), and its owner calls on D19, memo status and oracle. A
phonology-free layer-order table over abstract slots replaces it. It lives in Python, and its
soundness is checked by replaying every encoded analysis through it.

## Evidence

From an investigation of `main` at `1bfcf288a` (2026-12-21), read-only:
- The foma proposer with tag-side morphemes was removed (#1270, ADR 0026). The cascade's tags ride a
  surface tape (`pg-cascade/src/layer.rs:25-44`), so they are no basis for this.
- The compiled slot list is synthesis order (`pg-grammar/src/compile/templates.rs:141-153`).
- `rulesFired` carries rule, template, slot and `slotIndex` in firing order
  (`docs/parse-analysis-format.md:90`).
- `generate` takes `morphemes[]` in generation order (`docs/generation.md`).
- `inventory.stemClasses` gives root classes; the `templates` op (`serve-protocol.md:631`) covers
  inflection only.
- Stale docs found on the way: `docs/research/technique-index.md` and
  `docs/research/predict-census-design-notes.md` describe deleted code.
