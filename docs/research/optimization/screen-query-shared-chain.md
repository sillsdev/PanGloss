# screen-query-shared-chain

Ledger entry (format: `.claude/skills/optimization-research/references/ledger-format.md`). Back to the [ledger](README.md).

Tags: VERIFIED (code read), MEASURED (real runs), PROPOSED (not built).

- **Status:** landed (PanGloss #1078). The plain pre-image chain of a word is computed once for all the queries of a run that share a layer stack.
- **Blowup it targets:** after [screen-query-one-chain](screen-query-one-chain.md) a query still re-ran the whole plain chain `U` for every word, so Q queries cost Q plain screens. MEASURED (diagnosis, Northern Sami lane grammar, one thread, loaded box): about 2 ms per query and word, flat in Q; the marked automaton added 2.8% pre-images over the plain screen. 2,000 words x 600 queries was extrapolated to about 2,600 s.
- **Mechanism:** the word loop is outside, the query loop inside. `Screen::trace` builds `U` for one word, keeping for each block of identical layers the automata its iterations were fed up to the first repeat; a query reads the automaton a carrier layer is fed (`UTrace::fed_to`) and runs only `M_c = pre_marked(U_{c+1})`, `M_k = pre_k(M_{k+1})`. A block's repeat is the first pair `(U, M)` seen twice, with `U` read from the trace at the input of the unit's highest carrier layer (that one input fixes every later carrier's, and only carriers are traced); where a unit has no carrier the repeat is on `M` alone. `QuerySet` holds the queries of one stack and the plain screen that builds the trace; the passes of a compound-head query on the restricted stack are sets of one with their own trace.
- **Caps:** `U`'s pre-images are charged to one step counter per word (kept with the trace), each query's `M` to its own. A cap hit in `U` stops the trace at the layer it reached: a query that reads below that layer is `undecided` (never `no`), one that reads above is unaffected. A cap hit in `M` is `undecided` for that query.
- **Memo/cache?** no. The trace belongs to one word and is dropped before the next; nothing is kept across words. A set holds at most 1 GiB of tables (`SET_TABLE_BYTES`); more queries are run in further sets, each recomputing `U`.
- **Where in PanGloss:** `rust/crates/pg-cascade/src/screen/trace.rs`, `screen/chain.rs`, `query/set.rs`, `rust/crates/pg-service/src/screen/query_run.rs`.
- **Parity risk:** none for HermitCrab parses; the screen has no C# counterpart. The arithmetic is the same pre-images in the same order. Guarded by `the_one_chain_equals_one_screen_per_carrier_on_random_stacks`, `queries_over_one_trace_give_the_answers_each_gives_alone` and the mutation `a_trace_reused_for_the_next_word_goes_red`.
- **Counters:** a query's `screen.preimages` and `cycleSkips` now count its marked chain; the plain chain's counters belong to the set and appear in no query. A query's `runSeconds` and `buildSeconds` are its share of its set's.
- **Measured (MEASURED, Linux, provisional: one thread, box load 50 to 110, `--guess=false`, 2,000 Northern Sami lane words, per-root queries; wall seconds):**

| queries | before (#1073 head) | after |
|---|---|---|
| 7 (scoreboard file) | 52.9 | 18.6 |
| 50 | 328 | 32.5 |
| 600 | over 900 (timed out) | 240 (222 of it query build, 8.7 run) |

  Rows are byte-identical to the #1073 head on tam, swh, sme (plain, the 7-query scoreboard file, the 500-word 12-query file) and Aweti (60 words x 8 rule queries); sme rows at 7 and 50 queries equal the before run's. What is left at 600 queries is the per-query build (about 0.37 s each, not shared: a separate slice).
- **History:** 2026-12-09 built and measured.
