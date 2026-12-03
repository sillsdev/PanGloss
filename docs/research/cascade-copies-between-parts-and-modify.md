# Cascade backend: copies between the faithful parts, and `Modify`, as sound over-approximations

**Evidence: MIXED.** Sections 1 and 2 are VERIFIED (HC code read on `origin/main` 74e13dc38, W9 at
33d03c41d, W10 at 708fc0079). Section 3 was PROPOSED and is now built (section 5, MEASURED).
Section 4 is MEASURED for counts read from the lane grammars (aggregate counts and abstract shapes
only, no forms).

The cascade proposer must over-approximate HC: every HC analysis of a word is proposed, and
"never a word" stays sound. Two morphology refusals were left after W9 (#433) and W10 (#671): an
affix process allomorph with a `Modify` action, and a reduplicating allomorph whose extra copies lie
between the parts that are copied faithfully. This note gives a regular construction for each, the
argument that it contains HC, its size, and what stays refused.

## 1. What HC does (VERIFIED)

`synth_process_allomorph` (`rust/crates/pg-rules/src/morph.rs:2851`) matches the lhs parts anchored
and writes the rhs actions in order. Every action is independent:

- `Copy(i)` calls `copy_part` (`morph.rs:1757`): a clone of part `i`'s nodes, plus the skipped
  boundary and optional nodes at its left edge (`:1767`). A clone keeps lanes, char-def and
  `cd_set`, so in the cascade a copy is the **same token** as its source.
- `Modify(i, c)` (`:2888`) is `copy_part` with a class: every segment node gets
  `lanes := lanes ⊕ ctx_pins(c)` (priority union, alpha features unpinned, `morph.rs:1161`),
  `char_def := NO_CHAR_DEF`, `cd_set := ctx_cd_set(c)` (`morph.rs:1199` →
  `pg-grammar-model/src/segment.rs:347`). Boundary nodes are cloned unchanged.
- `InsertContext(c)` (`:2908`) writes one node with the class's lanes and `cd_set`.
- Spelling (`pg-parse/src/surface.rs:97-140`): a node without a char-def is spelled as the members
  of its `cd_set` that unify with its lanes; with none, it is spelled as nothing.
- `classify_redup` (`morph.rs:2771`) only attributes each occurrence of a repeated part to the old
  morph or to the affix. It never changes the output.

So a repeated `Copy` writes the part's string again, and `Modify(i, c)` applies a token
homomorphism `h_c` to part `i`.

## 2. What the cascade has (VERIFIED)

- Recipe T (W9, `pg-foma/src/cascade_intersect/recipe.rs` at 33d03c41d): reads the lhs parts in
  order, copies a chosen increasing subsequence of `Copy` actions faithfully, writes the rest from
  the part's pattern (`Mode::Emit`), and tags the first arc that is not a faithful self-loop. It
  refuses `Modify`, `InsertContext` and "a part is copied more than once" (`recipe.rs:388-417`).
  Its node sets come from attested segments only (`RecipeCtx::members`, `recipe.rs:109`).
- W10 (`zone.rs` at 708fc0079): reduplication whose faithful copy is one adjacent run sits in the
  edge zones. Other copies are free strings of at most `bound` units over every token. The rest is
  refused as `reduplication with copies between the faithful parts`.
- Joint closure (`pg-foma/src/lower/intermediate.rs:128`, `build_joint`, on main): the fixpoint of
  rows under every rewrite update and every `Modify` pin set, plus `InsertContext` rows. Private
  rows get ids from `table.len()` on. `compile_nets` builds it only when the grammar has rewrite
  rules (`pg-foma/src/cascade_intersect/phon.rs:139-142`).
- Runtime image arcs: `Output::Image(table)` (`pg-foma-runtime/src/cascade/layer.rs:260`,
  `add_image` `:560`) writes `table[t]` for the token read on a class arc.

## 3. Constructions (PROPOSED)

### 3.1 `Modify` and `InsertContext`: image arcs over the joint closure

1. Build the joint closure whenever any rule has `Modify` or `InsertContext`, not only when there
   are rewrite rules.
2. For each `Modify(i, c)`: `img_c[r]` = the closure row of `row(r) ⊕ ctx_pins(c)` (the class's type lane
   included, alpha features kept at the source's value) for every row `r`. The fixpoint guarantees that the row exists. The build
   asserts it for each row in the part's node sets.
3. In Recipe T, `Modify` is a copy whose node arcs are `Class(tok(n)) → Image(img_c)`. Boundary
   loops stay keep-or-drop. Off the faithful path it writes `h_c(L̂(P_i))`. `InsertContext(c)`
   writes the class's row.
4. An image arc always commits the instance and carries the rule tag, also where
   `img_c(t) = t`.
5. Spelling: HC's spellings of an image row are contained in the row's own (compatible char-defs).
   They differ only when HC spells the node as nothing and the row has a spelling. For such rows,
   add ε to the row's spellings. That only adds strings.
6. Every Recipe T node set is drawn from closure rows (`member_rows`), not attested segments, so a
   rule that reads an image or a phonology row is not missed.

**Soundness.** `h_c` is exact per token, the closure contains every row HC can build, the class
arc's set contains every row HC's pattern matches, and the spelling contains HC's. Everything else
is Recipe T's argument.

**Size.** Two states and one image arc per action. One table of `universe` entries per `Modify`.
The closure grows by at most one row per row for each idempotent pin set.

### 3.2 Generalized Recipe T (GRT): any number of copies of a part

Choose one occurrence of each part as faithful, increasing in both part index and rhs position,
with every unbounded part chosen. Every other occurrence of a part is written as one of:

- **free**: any string of the part's pattern language `L̂(P_i)`, boundaries anywhere,
  `min_i..max_i` units (always sound);
- **exact eager**: when the copy is written after its source has been read, the source's
  non-boundary tokens are stored in the state and written again, with boundaries free. That
  multiplies the copy span's states by `B = Π N_i` (strings of each bounded part). Used up to a cap.
- **exact lazy**: the same buffer created per word from the surface (#674), for larger `B`.

A choice exists iff the ascending unbounded parts embed as a subsequence of the rhs part
references. Greedy left-to-right selection finds one in `O(m·n)`.

**Soundness.** In HC's run, the faithful occurrences copy the match. Every other occurrence is a
string of `L(P_i) ⊆ L̂(P_i)` within the part's bounds, which the free copy contains. The exact copy
writes the tokens read, which are HC's. The output order is the rhs order, because the faithful
occurrences increase in both orders.

**What stays refused.** An unbounded part that is never copied, or unbounded parts copied only out
of order: a regular superset would have to read and discard an unbounded stretch with no surface
trace. No lane grammar has one.

### 3.3 State of the art, and where it applies

| Source | Result | Use here |
|---|---|---|
| Dolatian & Heinz 2018, "Modeling reduplication with 2-way finite-state transducers" (SIGMORPHON) | total reduplication is not 1-way rational (the copy language is not regular); bounded copies are 1-way rational but cost states exponential in the copy length (their estimates: 22, 110 and 2,420 states for CV, CVC and CVCV copies over 22 consonants and 5 vowels); 2-way deterministic FSTs compute both compactly | the free copy is the regular superset; the exact eager copy is the bounded 1-way construction, capped |
| Dolatian & Heinz 2020, "Computing and classifying reduplication with 2-way finite-state transducers" (J. Lang. Model.) | a typology of attested reduplication as 2-way FSTs (equivalently MSO transductions and streaming string transducers) | a 2-way machine cannot be a lazy-product layer, but per word the surface bounds the register, which is the #674 lazy buffer |
| Beesley & Karttunen 2000/2003, compile-replace (Finite State Morphology, ch. 8) | copying made regular by expanding a regular-expression description over a finite lexicon at compile time | the exact eager copy is that expansion over the part's finite string set |
| Hulden, foma `_eq(L, LD, RD)` (equal-substrings filter; Hulden 2009, PhD thesis, ch. on reduplication) | filters for strings whose delimited substrings are equal; does not terminate for unbounded substrings (warned in foma-rs 0.5.2 `fsm_equal_substrings`) | the exact copy is that filter fused into the layer, applied to bounded parts only |
| Cohen-Sygal & Wintner 2006, "Finite-state registered automata for non-concatenative morphology" (Comp. Ling. 32(1)) | registers over a finite alphabet give compact automata for bounded copying and root-and-pattern | the same idea as the state-stored buffer |

## 4. Measurements

### 4.1 Lane grammars (MEASURED, counts only)

| Grammar | Reduplicating allomorphs | Copies between the faithful parts | `Modify` / `InsertContext` |
|---|---|---|---|
| Grammar A | 89 | 24 (in 12 rules, all `max_apps` 1, one Unordered stratum) | 0 |
| Grammar B | 0 | 0 | 1 `Modify` (last segment, a feature class with one pinned feature) |
| Grammar C | 58 | 0 | 0 |
| Grammar D | 12 | 0 | 0 |
| Grammar E | 3 | 0 (1 reorders: `1 i i 0 i 1`) | 0 |

The 24 are five abstract shapes. Every copy is of a part of exactly one unit, and the faithful run is
in part order: `0 1 i 1 2 i i` (6), `i i i 0 1 i 1 2` (3), `0 1 i 1 2` (3), `0 1 2 3 i 1 2 3 4` (6),
`0 1 2 3 4 i 1 2 3 4 5` (6). Exact buffers over the attested tokens: 3, 3, 3, 198 and 4,356 strings.

After a W9+W10 merge as both branches stand, 15 edge-reduplicating allomorphs of 11 interior rules
(grammar C) and 42 of 9 (grammar A) would reach Recipe T and be refused for "a part is copied more than once",
because `rule_h`'s interior-only filter skips only `AlloShape::Edge`.

### 4.2 Prototype (MEASURED, before the build)

Scratch change on W9's head (33d03c41d): Recipe T's "a part is copied more than once" refusal is
replaced by the greedy faithful choice of section 3.2. Non-faithful copies use Recipe T's existing
free emission. Synthetic grammars over five one-hot segments: seven shapes (`0 1 i 1 2`,
`i 0 1 i 1 2`, `0 1 i 1 2 i`, `0 1 2 i 1 2 3` with an unbounded tail and fully bounded,
`1 i 0 i 1`, `0 i 0`) × Linear and Unordered × alone, or with a suffix and an infix rule. Words: each
root's output, the output plus the suffix, and every one-edit neighbour. Result: the cascade's
analysis multiset equals plain HC's on every word in all 28 configurations (2 to 18 words analysed
per configuration). No mutation was run against the prototype; the build slots were busy for 30 minutes.

Not measured: exact copies, `Modify` image arcs, interaction with phonology.

## 5. The build (MEASURED)

Built on `cascade-grt-modify` (PanGloss #740), rebased on main 464957b72. All numbers below are
MEASURED unless marked.

**Census** (`cascade_admission_census`, static `check_all` only; it does not build the cascade):
Amharic 1 to 0, Indonesian 1 to 0, CEB 33 to 9 (3 overlapping simultaneous multi-token focus, 6
phonology rule shape), Mbugwe, Aweti, Sena, Tamil, North Sami and Swahili 0 refusals. Amharic is
not shown screenable: no build, layer count or screen-versus-HC run exists yet (#741).

**Gates** (small scale unless noted): w9 53 passed, w6 53 passed, w5 40 passed, fuzz gate 12 passed;
w9 at full scale 52 passed before the last three tests were added. w6 at full scale timed out twice
at 600 s on a machine at load 50 to 90 and was not shown green; the queue runs it.

**Mutations** (each compiled, run against w9 at small scale, and reverted):

| Id | Mutation | Red on |
|---|---|---|
| G1 | free copies write nothing | 8 tests, among them `an_unbounded_copy_before_its_source_agrees_with_hc` |
| G2 | free copy max minus one | `a_free_copy_may_write_as_many_units_as_its_part_can_hold` |
| G3 | faithful choice always takes the first occurrence | `an_unbounded_part_copied_after_a_bounded_one_is_faithful_at_its_later_occurrence` (the proposal for `tksssat` is not empty) and the `choose_faithful` unit test |
| G4 | node sets from attested segments only | 8 tests, among them `a_between_copy_in_a_later_stratum_reads_a_private_row`, `a_modify_then_an_infix_reads_the_image_row` |
| G5 | no boundary loops on emitted copies | `a_typed_boundary_inside_a_between_copy_is_written_like_hc` |
| G6 | exact copy stores boundaries and compares them | excluded by representation: the buffer holds no boundaries and `write_string` writes them freely; G5 and a variant that drops the read-side boundary loops both go red on the same test |
| G7 | `interior_only` skips `Edge` only | `an_edge_redup_allomorph_of_an_interior_rule_stays_in_the_zone` |
| G8 | between-copy allomorphs of a Linear rule left out of its layers | 13 tests, among them `a_between_copy_allomorph_of_an_interior_linear_rule_sits_in_the_rule_layers` |
| C12 | `Modify` image is the identity | 7 tests, among them `the_last_segment_modified_agrees_with_hc` |
| C68 | a copy under `Modify` writes the stored token | `a_copy_under_modify_writes_the_image_of_its_source` |
| M1 | image arc counted as a faithful self-loop | not red, and equivalent on this construction: the tag is added when the machine leaves `waiting`, and `faithful_only` covers a machine whose start is final |
| M2 | image table from attested rows only | 4 tests, among them `a_modify_with_an_alpha_variable_agrees_with_hc` |
| M3 | no epsilon widening | `a_segment_class_modify_whose_image_no_member_spells_is_dropped_like_hc` |
| M4 | closure not built without rewrite rules | 10 tests, among them `a_modify_in_a_grammar_without_phonology_spells_its_image` |
| M5 | the `Modify` rule left out of `A_s` | 11 tests, among them `a_modify_that_changes_nothing_is_still_tagged` |

Test 8 of the design is `a_between_copy_allomorph_of_an_interior_linear_rule_sits_in_the_rule_layers`:
since #433's interleave an edge-redup allomorph of a Linear interior rule stays in the zone, so the
case "GRT builds it" does not exist; the redup-then-infix tests cover it.

Not measured: Amharic cascade build and screen (#741); attested-row epsilon widenings are not counted
in `Accounting`.

## 6. Open questions

- Width: W9 builds the Unordered block with fixed layers. Admitting 12 more interior rules raises
  `A_s` from 10 to 22 on one grammar, and placements of a word grow by about `C(22,k)/C(10,k)·(23/11)^e`.
  The slot-list schedule (plan S.4c) removes this; the undecided rate must be measured first.
- The exact eager cap (256 proposed) against memory: `H` is cloned `A_s` times.
