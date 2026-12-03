# screen-morpheme-query

`pangloss screen --query` (#699): which wordforms may contain a root, a morphological rule, a phonological rule application or a compound, answered from the cascade without parsing. Tags: VERIFIED (code read), MEASURED (real runs), PROPOSED (not built).

## VERIFIED

- **Engine.** The marked screen. `NfaLayer::marked` (`pg-foma-runtime/src/cascade/layer/mark.rs`) copies a layer twice. An arc that carries a queried tag moves copy 0 to copy 1, copy 1 repeats every arc, only copy 1 is final. A word is then accepted exactly when some accepting path crosses a marked arc. The marked layer is reduced by `ScreenLayers` and run through the memoised `Screen` in place of the unmarked layer (`cascade/query.rs`). Weights and edits are kept, so a layer with edit arcs still makes the screen answer `undecided`.
- **Phonological rules carry no tag.** A rule layer's arc is marked when its output differs from its input; a class arc is split into the members that change and those that do not, so it stays symbolic. The layer also gets a skip track (the same paths written back as the identity), so a word is marked when the rule could have fired on it, fired or not: an edit or deletion changes derivations that did not fire the old rule (#728). `CascadeLayers::phonology` names each layer's rule (`PRuleId`), so the resolver never parses layer names.
- **Sound by one-sidedness.** T1 (every root and rule of an HC derivation is tagged on some accepting path of the word's product) plus language-exact marking give: no accepting path crosses a marked arc implies no HC analysis uses the member. A refused grammar, an unmodelled rule or a budget stop is `undecided`, never `no`.
- **Names resolved once.** `pg_foma::cascade_intersect::query::resolve` maps authored ids to tags and layers; the CLI and the tests call it. A root id counts both its head tag and its non-head tag. A compound query is every non-head tag plus every compounding rule.
- **Surface.** `docs/formats/screen.md`, ADR 0017 (morpheme queries keep the same one-sidedness), `--describe`.

## Limits found while testing

- **Deleted material.** A deleting phonological rule in a grammar with partial rules (`partial-rule-deleted-material`): HermitCrab keeps the deleted material for a partial rule to re-spell, so the surface pairs of the rule's layer are all identity on a word whose derivation did apply it. The marked screen answered `no` where the synthesis trace shows the rule changed the shape. This construct is `undecided` (`construct.phonology-deletion-with-partial-rules`) and the conformance test skips those queries.
- **The unreduced product can run unbounded.** On one fuzz grammar `Product::run` over the raw layers with a 2 M step budget did not return for one word. The test reference runs on a thread with a 2 s allowance and reports nothing for that query. Not the screen's path (reduced layers).
- A phonological `no` assumes that where HC fires the rule at a spelled form, the layer can fire there; carried by the gates and the guard (#728).

## MEASURED

See the pull request body for the lane tables. Fuzz gate: 204 queries, 9,828 word checks, 1,072 HC positives (495 compound), 75 phonological, 0 misses, 0 disagreements with the projection reference, 0 undecided.

## PROPOSED

- Allomorph, slot, count and co-occurrence queries (tag the allomorph and slot positions; counter copies for counts).
- Part-of-speech (#700) and reduplication (#701) queries.
