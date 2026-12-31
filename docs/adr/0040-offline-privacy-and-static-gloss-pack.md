---
status: accepted
---

# Offline-first, zero-backend, privacy-preserving new-stem preseeding & optional static gloss-vector pack

Owner decision, 2026-12-31. Builds on
[ADR 0027](0027-deployable-tech-lives-in-pangloss.md),
[ADR 0030](0030-user-words-enter-through-the-service-only.md), and
[ADR 0038](0038-enhancer-morphlm-pgpack-and-service-seam.md).
Refs `linguistic-assistant#44`, `#54`, `#56`, `#58`, `#59`, `#65`, `#69`.

## Context

Users and field linguists working in browser/static hosts (e.g., Vern on `gh-pages`) or offline
environments add new stems and English glosses (or proper names) to a language's working lexicon
without access to a backend ML server and without retraining the Enhancer Transformer (`MLM1`).

Two requirements constrain how newly added stems get semantic embeddings (`emb_root`) and how
gloss-guessing / thesaurus lookups work:

1. **Completely offline & static-hostable:** Deployments have no required backend server (static
   `gh-pages` + local browser cache / offline desktop). Bundling `LaBSE` (`~500 MB`) in the client
   is not viable.
2. **Strict privacy & data sovereignty:** Minority-language communities and translation teams
   frequently work on sensitive or unpublished texts and private lexicons. The client MUST NOT
   transmit user-typed words, newly added stems, or user glosses to any telemetry or inference
   server.

Because user-entered glosses for new stems are short English words/phrases (e.g. `"river"`,
`"walk.slow"`, `"person name"`), and because `UniversalC43_192` (`#69`) anchors `emb_root` to a
`64`-d `LaBSE` bottleneck via `W_sem_out (64×192)` with `delta_wd = 1.0` and `delta_dropout = 0.30`,
we can preseed newly added stems **100% locally in the client** using the same compact static
English gloss-vector table already planned for gloss guessing and thesaurus features (`#58`/`#59`).

## Decision

### 1. Zero-backend, zero-telemetry privacy invariant

- **No phone-home / no word gathering:** Neither PanGloss, Vern, nor any Enhancer feature may send
  user-typed text, newly added stems, or user glosses to a remote server for embedding, ranking, or
  collection.
- All inference, gloss guessing, thesaurus lookup, and new-stem vector preseeding execute **100%
  locally on the user's device** (native or `wasm32`).
- User-added stems remain strictly local unless the user explicitly exports or syncs their own
  lexicon (e.g., via Motif).

### 2. Two-layer optional packaging (core `.pgpack` + shared static English gloss pack)

Separate deployment artifacts into two independently cacheable, static-hostable layers:

1. **Layer 1 — Core `.pgpack` with `MLM1` (`~2.5 MiB` INT8, per language, mandatory for Enhancer):**
   - Self-contained and works 100% offline with zero external files.
   - Supports spell-check reranking, constrained autocomplete, contextual analysis/sense
     disambiguation for the shipped lexicon, and POS + affix fallback for newly added stems when
     Layer 2 is absent.
   - Stores the tiny `W_sem_out` projection (`64 × d_model` INT8/F32, `~12–48 KB`) inside optional
     `MLM1` metadata (or sidecar) when trained with semantic root anchoring (`#69`).
2. **Layer 2 — Optional static English Gloss-Vector Pack (`~1.2 MB` raw / `~0.8 MB` gz, shared once
   across ALL languages):**
   - Plain static binary file hostable on `gh-pages` and cached offline in browser storage
     (IndexedDB / Cache API) or local disk.
   - Contains `~20,000` common English words/glosses + standard proper-noun anchors (`person`,
     `city`, `place`, `group`) pre-encoded into the shared `64`-d `LaBSE` bottleneck space (INT8
     quantized, `~1.28 MB` raw) — zero `LaBSE` runtime required.
   - Unlocks **both** (a) client-side missing-root gloss guessing & thesaurus/qualifier sparks
     (`#58`/`#59`) and (b) **client-side zero-retraining preseeding of newly added stems**.
   - Strictly optional: offline deployments that omit Layer 2 degrade gracefully (POS + affix
     scoring for new stems; no error or broken UX).

### 3. Local zero-retraining new-stem preseeding path

When a user adds a new stem with English gloss `g` (or tags it as a person/place proper noun) via
the service seam ([ADR 0030](0030-user-words-enter-through-the-service-only.md)):

1. If Layer 2 (static English gloss pack) and `W_sem_out` are present locally:
   - Normalize `g` into tokens (splitting on spaces, `.`, `-`, `_`), look up matching `64`-d
     vectors in the static pack, average (or weight per `#58` ordered qualifier weights), and
     project via `W_sem_out` (`< 0.1 ms` on CPU/WASM) to obtain the `d_model`-d `emb_root` vector
     with `Δ_root = 0`.
   - For proper nouns without an English gloss match, map to the static `"person"` / `"place"` /
     `"city"` anchor vector.
   - Register the computed `emb_root` row in the warm in-memory scorer table — **zero retraining,
     zero network requests**.
2. If Layer 2 is absent or `g` has no token match:
   - Fall back cleanly to `emb_root = 0` (the transformer scores the new stem using `emb_pos`,
     `emb_root_pos`, and affix embeddings without crashing or requiring network access).

## Consequences

- **Privacy by construction:** Static `gh-pages` hosting + local lookup makes accidental leakage of
  minority-language words or unpublished texts architecturally impossible.
- **One static asset serves two features:** The `~1.2 MB` shared English gloss pack powers both
  gloss guessing / thesaurus (`#58`/`#59`) and zero-retraining new-stem preseeding (`#44`/`#69`),
  downloaded once across all languages.
- **Trade-off:** Rare multi-word English glosses whose words are all absent from the `~20k` static
  table fall back to POS + affixes (or closest anchor) until the user edits the gloss or a future
  local/Motif `pg-train` pass runs with full `LaBSE`.
