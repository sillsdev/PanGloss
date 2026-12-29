# Owner-approved memoization exceptions

No memo, cache, or retained state keyed by a word, shape, or request is permitted without prior owner approval (`docs/research/optimization/README.md`, "Owner policy on memos"). The owner gave standing approval (2026-12-21) for memos and memo-exception sites capped at 1 MiB of real bytes or less, each still listed here. Seven owner-approved exceptions exist today; every other memo or cache requires owner approval before implementation.

Also listed under the standing approval: `LetterScripts` (`rust/crates/pg-analyzer/src/script.rs`, #1527), a 4 KiB table keyed by character, built for each pass over a dictionary's words at load and dropped with it.

Also listed under the standing approval: `HeadGate` (`rust/crates/pg-parse/src/morpher/head_gate.rs`, #1812), the root-trie nodes under which a root with a compounding rule's head feature lies, keyed by stratum and the roots admitted (head features, and what head-last rules ask of a left member), built once per parser at load and dropped with it. Its node bits are capped at 512 KiB; a grammar past the cap is not gated. The small map and vectors that index them are not counted. It holds the grammar's roots only: a parser with added stems uses the same table and walks the stems' own trie, keeping nothing for them.

Also listed under the standing approval: `RequiredRootGate` (`rust/crates/pg-parse/src/morpher/required_root_gate.rs`, #1820), per stratum, one bit per distinct set of exception features a gated null affix requires, marked on the root-trie nodes under which a root that has the set lies, built once per parser at load and dropped with it. Its node bits count under `HeadGate`'s 512 KiB; past it no affix is gated. The maps and vectors that index them are not counted. What it answers for a word is one 64-bit set, kept for one stratum analysis of one word and dropped with it.

## 1. Root-trie cache

A per-word cache for root-trie searches, keyed by exact stratum and shape, capped at 1 MiB of conservatively accounted allocations. It may retain only immutable index results. Overlay suppression, filtering, deduplication, and materialization still run on every lookup. The cache is discarded at the end of each word.

## 2. Analysis shape graph (owner-approved 2026-11-25, #481)

Covers analysis-side matching of affix and realizational rules only (compounding is excluded because its match also reads the non-head root filter).

- **Structure:** A bounded per-word table keyed by shape. A node is an interned `Shape`; a row, keyed by rule id, node, and `prune_disagreeing_copies`, holds the ordered `(allomorph, output node)` edges one rule's patterns give on that shape, an empty row meaning no match.
- **Population & bounds:** The first application of a rule to a shape matches and stores its row, and every later arrival reads it; nothing is admitted on a heuristic and nothing is evicted. Its bound is `rows <= distinct shapes x rules`.
- **Memory & work accounting:** Under a word memory cap, it is charged in real heap bytes (`Shape::heap_bytes` per interned shape, hash tables by capacity with the resize transient, edge arrays by their chunk) to the word memory meter as optional state: at most an eighth of `--word-mem-cap-mib`, and at most what the search's own retained state leaves free, so it never changes whether a word is `MEMCAP`. Without a word memory cap (`--word-mem-cap-mib unbounded`), there is no byte charge and the graph is bounded only by `rows <= distinct shapes x rules` and the work cap. When a charge is refused, the whole graph is dropped and the word carries on without it. The accounting model (glibc's 8-byte header and 16-byte steps) is checked against the allocator on glibc only and assumed elsewhere, such as Windows x64 with its 16-byte header.
- **Isolation & determinism:** The gates, rule counts, trail, template state, and cascade recursion around the match still run on every arrival. A row read is charged `1 + edges` work units, never more than the search that computed the row cost, so `--work-cap` still bounds work, and the charge is the same under a trace recorder or stats collector (an observed application pays the row, then re-runs the match with its own reservations suspended). A row is never stored from a search the work cap stopped. The graph is discarded at the end of each word.

## 3. FST cascade ways-down table (owner-approved 2026-12-04, #854)

In the FST cascade product (not the parser): the per-expansion **ways-down table** of `Walk::below` in `rust/crates/pg-cascade/src/product.rs`.

- **Structure & bounds:** Below a layer, a chain depends only on that layer, the token it reads, the tuple, and the word position, so within one expansion the ways down from each `(layer, token)` are walked once and kept. Two ways with the same states, weight, edits, and word read are merged into one carrying the union of their tags, as product arcs union their tags anyway. The table is keyed by `(layer, token)`, lives for one expansion (cleared at the start of every `all_moves`), and has at most `layers x tokens` keys.
- **Memory & lifetime:** The ways per key are bounded by the word's byte limit (the pre-pass's in the pre-pass). Its bytes are held on the `WordMeter` against the same limit as charged bytes and released after each expansion, and the reported bytes are the peak of the two. A refused hold ends the word with `ProductBytes`; there is no fallback. Nothing carries over across expansions or words. It is the structural removal of a re-walk that cost the product of the layers' fan-outs (#765).

## 4. Template-battery twin replay log (owner-approved 2026-12-15, #890)

In the analysis template battery: the **twin replay log** of `rust/crates/pg-rules/src/stratum/analyzer/twins.rs`.

- **Equivalence class:** A battery holds one word per way its templates unapply; words that differ only in the allomorph ids of their trail's slots (same shape, syntactic features, rule position, template state, and rule in every trail step, compared exactly, hash only to find candidates) are twins, because nothing in the analysis search reads a trail's allomorph ids (only the dedup keys do, and C# `Word.ValueEquals` keeps those words apart too).
- **Replay & work accounting:** The first twin of a class searches as always while a log keeps each word it pushes, as the trail steps added past its own trail and the word without a trail; every later twin pushes the logged words in the same order with its own trail and the logged steps, so the output, its order, and every dedup key are what the search would have produced. A replay is charged `1 + words` work units, never more than the first twin's search cost, so `--work-cap` still bounds the word and the charge is the same at any thread count.
- **Memory & lifetime:** The log is held in real heap bytes (the entry buffer by capacity with the growth transient, each word by `estimate_word_bytes`, each step list by its chunk), at most 256 KiB per word (under 10 MB worst case across 20 threads; ideally under 1 MB) and, under a word memory cap, charged to the word meter as optional state: at most an eighth of `--word-mem-cap-mib` and at most what the search's own retained state leaves free. It lives only while its battery's loop runs, so nothing carries across batteries or words, and it is discarded, never stored, when the first twin's run was stopped by a cap, a deadline, or the output limit; a refused charge drops the class and its twins search as before.
- **Tracing & stats:** Under a stats collector, a tree trace, or a recorder, every event of the real search must be seen, so a twin is not replayed: it pays the same charge and then searches with its reservations suspended, bounded per word: its work spent plus the work done free may not pass twice the word's work cap (the step limit and its confirmation reserve), after which the word stops as capped exactly as at the limit, and cancel and deadline still stop it. On that path steps fall and time does not.

## 5. Free-rule cascade twin replay (standing approval 2026-12-21, #1344)

In the analysis stratum's morphological-rule cascade (`Cascade::permutation_prepared` and `combination_prepared`, `rust/crates/pg-rules/src/cascade.rs`, with the classes in `rust/crates/pg-rules/src/stratum/analyzer/twins.rs`). Synthesis cascades and the phonological cascades are not wired to it.

- **Equivalence class:** The results of one `apply_rule(i, input)` call are twins under exception 4's rule (`DeltaWord::is_twin_of`, taken against the shared input): the same shape, syntactic features, rule position, template state and rule in every trail step, and every other field equal to the input's, differing only in the allomorph ids of their trails' slots. Nothing the cascade runs below a result reads those ids (only the dedup keys do).
- **Replay & work accounting:** The first twin of a class recurses as always, noting the range of the cascade's own accumulator items it added. Each later twin adds copies of that range in order, with its own trail prefix and the first's later steps, through the accumulator's own dedup, so output, order and every dedup key are what the recursion would have produced. A replay is charged `1 + words` work units, never more than the first twin's cost, and adds the first's invocation count to the cascade's, so `--work-cap` and the invocation cap still bound the word. Only a first twin whose every attempted add became an item (nothing deduplicated away, nothing refused, no cap, deadline or stop) is replayed; otherwise its twins recurse as before. A twin class never nests inside a recording first twin.
- **Memory & lifetime:** No log or copy is retained beyond the accumulator the cascade already holds: the replayed items are charged to the word memory meter by the accumulator like any other item (the cap for this site is that meter, at most 256 KiB of state of its own, which is zero here). Each replayed item is cloned and added one at a time, so nothing is copied before the accumulator has charged it. Structural removal: #1536 (merging the environment passes into one HC allomorph, so same-form twins are never produced). The range and trail base live only while one rule application's results are looped, and nothing carries across inputs, cascades or words.
- **Tracing & stats:** As exception 4: under a stats collector, a tree trace or a recorder a later twin pays the same charge and then recurses for real with its reservations suspended, bounded by twice the work cap.

## 6. Affixed first members of a compound (standing approval 2026-12-21, #934)

In the pass that finds a compound's first member with its affixes on (`AffixedMemo`, `rust/crates/pg-rules/src/morph/affixed_memo.rs`). Only a compound rule that sets `inflectBeforeCompounding` or `deriveBeforeCompounding` reaches it.

- **Key and value:** By rule, stratum and exact shape: where the first members of a shape can end, and the members the pass found at a split. The pass starts from a new word with no trail, so those three determine the answer.
- **Work accounting:** A repeat is charged 1 unit for the ends and `1 + words` for the members, never more than the first search cost. The capped flag is stored with the members and raised again on a repeat. Nothing is stored while the work meter is suspended or has stopped the word.
- **Memory & lifetime:** At most 1 MiB of accounted heap bytes for one parse. A full memo stores nothing more and the search runs as without it. It is dropped with the parse.
- **Tracing & stats:** The members carry their own trail, so a trace names the same rules on a repeat. A branch census turns the memo off, because it counts each search.

## 7. Compound rows (standing approval 2026-12-21, #1685)

In the analysis of a compounding rule (`SplitMemo`, `rust/crates/pg-rules/src/morph/split_memo.rs`, read by `ana_compound_cached`). The module's doc comment argues the key input by input.

- **Key and value:** By rule, stratum and exact shape: each head shape with its resolved first member. The word's syntactic features are not in the key and not in the value; they gate the rule and label the output for every arriving word, and everything else on a head output is cloned from that word.
- **Work accounting:** A repeat is charged `1 + splits` work units, never more than the search costs. Nothing is stored from a search the work meter stopped or did not pay for.
- **Memory & lifetime:** At most 1 MiB for one parse, counting every shape as `Shape::heap_bytes` (as if held here alone), each first member by `estimate_word_bytes`, and three table entries a row. A full memo stores nothing more and the search runs as without it. It is dropped with the parse.
- **Tracing & stats:** A tree trace never reads a row. Under a recorder, statistics or partials a repeat pays the same charge and then searches again with its reservations suspended, so the steps are those of an ordinary parse. A branch census turns the memo off.
