---
semantics: false
---
- Screen mark queries (affix, grammar-root, category, template, slot, feature, compound-head, mixed, and `pgl_...` supplied-root IDs, with or without `casePolicy`) over active supplied roots through the bounded root-only overlay layer (`ExtraTop`), evaluating all four distributive terms (`Lex ∘ M(Z)`, `S ∘ M(Z)`, `M(Lex) ∘ Z`, `M(S) ∘ Z`) without reusing `Lex`'s `CoReach` or `narrow_null_rules`. Active `pgl_...` IDs mark the supplied entry, superseded IDs delegate to the official entry, inactive IDs resolve as `absent`, official-entry queries also mark active overrides, unknown `pgl_...` IDs keep `mark.unknown-id`, and ineligible overlays still fall back honestly to `undecided(lexicon.supplied-roots)` (#1582).
