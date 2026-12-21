---
status: accepted (target, not implemented: the compiled proposer was removed in #1270; see [ADR 0026](0026-cascade-runtime-compiler-seam.md))
---

# FST complexity budget

Owner decision, 2026-11-09, amended 2026-11-10. Keep the FST a conservative proposer and spend
precision, rather than combinatorial resources, when construction becomes expensive. HermitCrab
confirms the proposals; a word whose acceleration budget is exhausted takes the plain HC-Rust
parse path. This is a target architecture, not a claim that it is implemented.

## Context

This is research work: capabilities drive requirements and measurements may change the working
budgets. A finished FST can reasonably be up to about 50 MB; keep it as small as reasonably
possible by minimizing, widening and factoring before growth.

The intermediate-bundle inclusion contract retains feature-only material between phonological
rules. At decision time, alpha output lanes enumerated every subset of their feature mask: `2^k`
choices for `k` bits, multiplied across alpha outputs, so raising limits could not fix that shape.
Measured on Cebuano and Amharic inputs, construction was refused at 65,537 rows before a 226 to
243 MB allocation. Numbers: [measurements](../research/fst-complexity-budget-measurements.md).
The safe fallback remains plain HC-Rust: correct, with less acceleration.

Decisions follow the
[stress/admission contract](../superpowers/specs/2026-08-23-stress-grammar-construction-and-production-admission.md):

- **Correctness/representability:** every HC-accepted analysis must remain proposed; final
  confirmed identity multisets must agree, including multiplicity.
- **Production readiness:** a completed accelerator must save HC work. Structure-size warnings
  do not establish `CannotRepresent`.
- **Resource containment:** deterministic budgets and the worker envelope bound an attempt.
  Partial machines and partial confirmation results never become successful output. No limit
  increase repairs unproven output.

## Decision

### Widen output and retain the inclusion contract

Represent each alpha output lane once, as **any value** of that feature; never generate its
subsets or a Cartesian product of alpha bindings. This abstract value includes concrete unions,
negation outcomes, zero/absent/default material and unspecified values; it is not a new spelled
phoneme. Preserve non-alpha pins and segment type. Targets, environments, updates and final
spelling must interpret the abstract value conservatively. Widening may add proposals, but must
never delete an HC derivation, replace a relation by identity, skip a rule with narrower
semantics, or truncate an inventory or worklist. Unsupported shapes keep their explicit
representability outcome until separately proved.

- If a concrete HC row is represented before a rewrite, its updated row is represented
  afterward, and every compatible eventual spelling stays reachable.
- Correlations between alpha sites may be forgotten.
- Fresh-node, expansion, deletion, boundary, LTR/RTL and simultaneous/iterative cases remain
  obligations of the existing supported-shape contract.
- Slot-membership and final-spelling compatibility work, emitted pairs and construction
  temporaries are charged to the shared construction allowance before scanning or allocating
  (charge before allocate). Rule-regex, boundary/skip cleanup and spelling construction are
  preflighted as well as composition.
- Minimization is not relied on to rescue an already over-budget allocation.

### Filter shape: rule admission (amendment, 2026-11-10)

The filter in front of HC is *rule admission*, not identity candidates. For a surface word it
yields a superset of the affix rules that can take part in any analysis; HC then runs one
restricted parse that attempts only those rules, with every stratum, template and the whole
lexicon still on. One determinised table per rule (the surface image of `any* piece any*`
through the phonological cascade) answers it. A rule with no usable surface piece is admitted
for every word; a typed refusal means the word is parsed plainly. The filter may over-admit and
must never exclude a rule of a true analysis; the restricted parse returns exactly the plain
parse's analyses with their multiplicity. Never return only the confirmed subset or union it
with fallback output.

Identity-candidate filtering and merging (first-pass filter, merge by morpheme sequence) was the
original shape. Measurement showed it removes at most 0.2 points of work on the reference grammar
and needs 10.9 times the structure budget on Cebuano, so it applies only if such a stage is
added later; none is planned. If it is, a candidate dies only when every witness is proved
impossible, unknown facts retain it, and it starts in shadow mode compared in both directions.
It shares one per-word allowance of at most 1,023 merged identities. Proposals for the same
ordered morpheme sequence merge once, with designated root position kept and alternative
witnesses retained without a cross product; merely equal rule sets are not merged and
genuine analysis multiplicity is not erased. Grouping is a temporary exact-key radix/trie,
linear in identity/witness units, with stable output order.

**Second stage, per grammar.** A *tiled acceptor* rejects a word before the restricted parse
when no tiling of affix pieces around a lexicon root can spell it. It is valid only without root
guessing and switches itself off where its model does not hold. By the net-cost rule it is on
for Tamil, Sena, Swahili, Indonesian and the Cebuano reference grammar and off elsewhere.

No parser memoization or keyed parse/confirmation-result caches are permitted.

### Budget every stage

No FST feature may cost `O(2^n)` or unbounded `O(n^2)`. Permitted incremental shapes are
`other + O(n^2)` with **n < 1024**, `other + O(1024*n)` with **n < 1024**, and
`other + O(n log n)`. `other` is separately accounted input reading and independent stages; it
cannot conceal a Cartesian product. Count variable-length rows, atoms, candidates and witnesses
as input units. Quadratic code needs an enforced local `n <= 1023`; larger inputs take a proved
widening or a bounded path. Do not implement an exponential algorithm and merely stop it late.

**B = 1,000,000** logical entries is the working expectation per structure; exceeding an
expectation warns rather than fails. Hard resource controls and representability bounds remain
backstops; there is no automatic bound escalation. Any new operation declares its `n`, cost and
widening path. The expectations assume roughly at most 100 rules, 100 phonemes and 100
environments; these are not admission gates, and larger grammars are judged by the structures
they require.

| Stage | Bound | Action before exceeding it |
|---|---|---|
| Grammar facts and indexes | Linear or `O(n log n)`; no all-pairs scan | Warn; defer optional precision |
| Alpha RHS lowering | Linear; one abstract value per alpha output | Widen that lane to any value |
| Intermediate inventory and transfer | Indexed `O(n log n)`; B charged entries; 65,536 rows, 100 MiB, 6,400 token IDs | Join abstract rows before allocating a crossing; never drop pending successors |
| Rule lowering and cascade composition | Minimize after each composition; B states+arcs per intermediate | Preflight at the allocation seam; widen before a product grows |
| Morphology/phonology connection | Linear preparation; B states+arcs | Forget phonological constraints, keep the analysis tape; else explicit refusal |
| Final machine size | About 50 MB | Warn with size and contributors; not a failure threshold |
| Apply and peel | Existing path/depth limits plus B charged query entries | Abandon acceleration for this word; plain-parse it |
| HC confirmation | One restricted parse under the plain parse's own work cap | Stop in the current HC call; discard partial output and plain-parse |

Growth across stages is additive, not multiplicative: charge each unit once to its stage;
repeated visits count again. A composition must not materialize a product of two budget-sized
operands. A raw `fsm_compose` followed by a size test cannot enforce this; permit a native
operation only with a conservative preflight bound or cooperative accounting. Prefer
progressively coarser abstractions, ultimately a compact relation permitting any admitted
phonological segment string while keeping the analysis tape, with an inclusion proof. If no
proved bounded representation exists, refuse explicitly and use plain HC-Rust. The killable
worker never delivers a partial artifact.

### Measure saved work: the net-cost rule

**Owner, 2026-11-10:** "We can't always do 75% but we should use filters as long as it is easier
(faster) to filter than to have HC check it." A filter stage stays for a grammar only while it
removes more HC work than it costs. With `I_plain`, `I_filter`, `I_confirm`, `I_fallback` the
retired instructions (callgrind, stage functions only) of the plain parse, the stage's own work,
the restricted parse and any fallback, summed over the frozen corpus, a stage is admitted when
`I_filter + I_confirm + I_fallback < I_plain`; report
**net % less = `100 * (1 - (I_filter + I_confirm + I_fallback) / I_plain)`**. Stages are judged
one at a time against the pipeline without them, and per grammar. Also report the per-word
distribution (share of words where the stage wins, net figure by plain-work quartile). Work
steps remain the unit for HC work; instructions are the unit whenever a filter's own cost
counts. Do not divide confirmation work by candidates or report milliseconds as savings.

Production runs no extra plain reference parse; it runs one restricted parse and falls back only
on a typed refusal, which is routing to a complete parser, distinct from killing a word on low
yield in [ADR 0003](0003-apply-time-containment.md). For a frozen corpus, "% less work" is
`100 * (1 - sum(A_i) / sum(P_i))` over every occurrence including fallback, where `A_i = C_i + F_i`
(confirmation plus fallback steps) and `P_i` is the plain parse. Report it beside the oracle ceiling; a zero denominator is undefined. Publish
`100 * (1 - sum(C_i) / sum(P_i))` only as a separately labelled confirmation-only figure.
Production never fabricates an unseen word's `P_i`. Missing, capped or errored rows
preclude a complete savings or parity claim. A grammar or stage with no positive net saving runs
without that stage until a new configuration passes; an uneconomic but correct FST is readiness
evidence, not `CannotRepresent`.

### Warn on representation size

Every structure in the budget, including the serialized machine, warns when its observed or
projected size exceeds its expectation, naming the structure, size, bound, grammar items driving
it, and the action taken, with the sentence: **"This is a sign that there may be a better
representation, such as widening, factoring or filtering."** A projected crossing is reported
before allocation. Rule, phoneme and environment counts never warn by themselves. Provenance
comes from the operation producing the entries, with no extra scans. Widening must be observable
by fire counts and before/after work or size. Warnings are advisory; hard controls widen,
fall back or refuse independently.

## Consequences

- Widening removes the subset explosion but can greatly increase proposals; the filter and
  per-word budget are necessary parts of this decision, and Stage 1 completion alone is not its
  success criterion.
- The 1M and 1,023-candidate values are initial operational choices; raising them needs fresh
  two-sided work, recall and containment evidence.
- The net-cost rule is a measured per-grammar, per-stage gate, not a per-word speedup claim.
  Newly measured regressions disable the stage for that grammar; no adaptive word cache is added.
- Native foma operation accounting and the bounded universal phonology relation still need
  implementation and proof; if either cannot act it must name the unavailable control, never
  skip silently.
