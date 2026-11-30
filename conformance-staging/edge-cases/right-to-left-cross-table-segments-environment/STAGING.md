# STAGING: right-to-left-cross-table-segments-environment

Closes `plan-construct-coverage-completion` task 4.2's residual cross-table `PatternNode::Segments`
shape. The RTL rule belongs to table `t1`, while its literal right environment is explicitly segmented
against `t0`. Both tables spell `y`, but at deliberately different raw indices (`t0`: 0, `t1`: 3).
The oracle treats a cross-table Segments atom as a feature-lane constraint without a table-local
identity lane. The FST construction must preserve that source table identity and render a recall-safe
union of feature-unifiable grammar tokens; it must never reinterpret `t0`'s raw id as a `t1` id.

Pins `ey` as ROOT1's obligatory rewritten surface, rejects raw `ay`, and keeps `a` as ROOT2's
same-table control.

## Founding-oracle verification (update)

Re-verified against the C# founding oracle (hc.dll, via `hc-conformance.exe` self-check): the
signature for `ey` matches exactly, and its `rules: []` field has been filled in from the oracle's
own trace (`[prRtlCrossTableSegments]`). `words.yaml`'s header now reads
`oracle-provenance: founding-oracle`.

## Why FieldWorks cannot produce this

PERMANENTLY KEEP-ENGINE-ONLY, not a temporary or deferred verdict (re-examined 2026-09-16): the
effect itself -- one spelling resolving to different segment identities depending on the table --
has no single-table analog. HCLoader builds one table from PhonemeSetsOS[0] and reuses it for every
stratum, and inside that table a second phoneme sharing a grapheme is dropped as DuplicateGrapheme
(HCLoader.cs:2686-2689); several PhCodes per phoneme run the other way (many spellings, one
identity). Kept because each two-table fixture pins a distinct Rust seam (see STAGING.md). Core
premise (a cross-table Segments atom in an RTL rule's own environment) requires two distinct
CharacterDefinitionTables (t0/Foreign, t1/Owning) referenced by different Stratum elements, plus an
explicit Segments@characterDefinitionTable override to the non-owning table; HCLoader builds exactly
one table per grammar and reuses it for every stratum (HCLoader.cs:204,227-233,374, 2669-2742), so
that override can never carry a meaningful value (interface-inventory row
Segments.characterDefinitionTable, producible=No) -- same gap as edge-cases/cross-table-root-
respelling.

Oracle: founding-oracle
