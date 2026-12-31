---
semantics: true
---
- Add opt-in `requireAffixedNonHead` on compounding rules (snapshot parser parameters, HC XML loading, engine analysis/synthesis, and `templates` service metadata), rejecting bare grammar and overlay non-head roots while keeping inflected, derived, and null-affix non-heads (#1787).
- Allow `TrailAlternative` to share matching non-empty `non_heads`, preserve earlier rules without orphaned nodes when `HeadGate::build_within` hits its byte bound, and scope `compound_head_gate` rule checks and head root admission by backward-reachable POS (#1812).
- Reuse `grammar_facts::min_segments` for left-edge non-head copy checks and remove duplicate `pattern_min_segments` (#1884).
- Match featureless segments against defined segments on phonological lanes while keeping distinct featureless segments apart in root lookup, overlay lookup, and surface rendering, removing the four pending `PanGloss#1260` rows (#1260).
