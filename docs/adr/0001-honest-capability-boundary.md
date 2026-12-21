# Honest capability boundary: parity-or-explicit-carve-out, fail-closed by default

## Decision

PanGloss compilation is gated by a **characteristics check**: a grammar (plus its stem
data) is projected into a **characteristics profile**, matched against the composed
**capability envelope** of the compilation stages, and either compiled or **hard-failed at
compile time** with a typed diagnostic naming what cannot be done faithfully. "Faithful"
means recall-preserving (the propose-and-confirm invariant: never omit a valid HermitCrab
analysis). The goal is full parity with the frozen HermitCrab model, or an **explicit,
declared carve-out** ("we cannot compile these"). Silent overapproximation-that-loses is
never acceptable. Capability work then proceeds construct-by-construct in parallel, each
construct shipping with its full kit (detection predicate, oracle-backed witnesses,
conformance grammars, big-O characterization + resource thresholds, diagnostics); completing
a construct flips its configuration from fail-closed to supported.

## Why

Silent recall loss (e.g. `Compounding` and `MorphRuleOrder::Unordered` are fully implemented
in the confirm engine but the FST proposer never proposes them → 0 recall, no error) makes
the product quietly wrong rather than loudly failed. A comprehensive, enforced,
default-deny boundary converts "silent recall loss discovered in production" into "loud gap
discovered at the ledger," which is the only mechanically enforceable form of "never
overclaim."

## Key consequences

- **The characteristics check is the contract**, not a passive ledger or lint: it decides whether a
  grammar compiles at all, assembled per plan from per-stage capability predicates, interaction
  predicates and cardinality bounds. If the parts cannot fit the grammar, the result is a hard
  compile-time failure with a typed diagnostic, never a degraded or partial compile. Every
  not-yet-proven configuration starts fail-closed (including `MorphRuleDef::Compounding`,
  `MorphRuleOrder::Unordered` and `MprGroup`); constructs are promoted one at a time, each with its
  full kit. The coverage ledger supplies evidence into this gate; it is not the gate.
- **Granularity is configuration-predicate, not variant.** "Simultaneous rewrite" is supported
  unless two subrules' environments can overlap at one position. Each predicate is an
  oracle-verified, conservative proof obligation: it may over-refuse, never under-refuse.
- **Default-deny lives at the characterizer.** The enumerator is exhaustive over the frozen model
  with no catch-all, so a new `model.rs` variant breaks the build until characterized.
- **Capability is a joint proposer+confirm claim.** Where the oracle is unverified for a
  configuration, it is unsupported by definition.
- **Confirm-only by default.** The FST proposer overapproximates and the confirm engine prunes to
  the exact HermitCrab set. Admission-filtering in the proposer is an optimization that needs a
  proven no-false-negative argument; without one the construct is confirm-only.
- **Interactions do not compose for free.** Orthogonal branches compose by union; non-orthogonal
  ones need a proven interaction predicate at the node, else fail closed.
- **"Supported" is mechanically gated on conformance.** CI cross-checks the capability registry
  (per-construct supported/unsupported, distinct from a per-`.pgpack` pack manifest; bare "manifest"
  is banned) against conformance coverage (`constructs.txt`, per-word `exercises:`, `rules.csv`);
  marking anything supported without a covering, passing fixture breaks the build. Ground truth is
  the committed per-fixture `words.yaml`, authored from the C# HermitCrab oracle and human-accepted
  (never blindly regenerated); `expected.tsv` is materialized at runtime by `FixtureMaterializer`,
  so there is no second copy, and PanGloss is validated through the adapter contract
  (`PROTOCOL.md`). There is no separate certification stage.
- **Correctness, readiness and containment are separate axes.** Capability is a binary,
  recall-preserving claim: an unproven or omission-prone route refuses the normal build. Readiness
  is graded (`Ideal`, `Info`, `Warning`, `Error`); `Error` means not production-ready, though it
  may still be attempted under configured finite execution limits. Limits are configurable but
  cannot be disabled; exceeding one emits no artifact. `--remove-size-limits` is retired. No
  readiness control makes partial output accurate.
- **The correctness override is narrower still.** Hidden developer-build-only `--allow-unproven`
  may expose a refused route for grounding and may omit valid parses; it is rejected for
  production, publication and certification and never removes execution limits.
  `--no-enforce-capability` is retired without an alias.
- **Capability evidence provenance** is recorded on the profile. It has one value today,
  `structural`; `behavioral` is not a variant until a predicate actually constrains on an oracle
  witness, because a variant nothing constructs is a control that cannot act.

## Considered and rejected

- **Variant-level granularity** — cannot express "supported except when…", so it either
  overclaims (whole variant marked supported, bad config leaks) or over-refuses (whole
  variant refused for one unproven config).
- **Strict n-way interaction proof** — maximally honest but never ships a real language
  (real grammars are rich n-way combinations).
- **Pairwise-confidence as a trust level** — rejected. The trust axis is **binary** (proven
  vs unproven; see ADR 0005): there is no "pairwise-confident" middle tier a grammar can be
  admitted at. Interaction coverage is instead a *test-coverage evidence method* feeding the
  binary gate, and its right shape is **tree-structured node/subtree fuzzing** over the reified
  compilation plans (ADR 0002), not covering arrays over raw knobs: the compilation tree *is*
  the interaction surface, so fuzz each non-orthogonal composition node and its connected
  subtree, index every conformance fixture by the node/subtree it exercises, and apply
  covering-array minimization over composition-types (not raw knobs) to cover legal
  co-occurrences absent from the authored corpus. A proven-orthogonal set still retires
  combination space by union; a residual pairwise-only limitation is *declared and stamped*,
  never a hidden claim.
