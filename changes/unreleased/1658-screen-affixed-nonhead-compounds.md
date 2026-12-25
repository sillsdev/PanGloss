---
semantics: false
---
- Admit compounding rules with `inflectBeforeCompounding` or `deriveBeforeCompounding` in the cascade screen when all allowed non-head affix rules are edge, reduplication, or null shapes (#1658). Non-head blocks are built as a factored `before · P_{<=2} · T_nh · S_{<=2} · after` automaton with independent prefix and suffix bounds (preserving circumfix pairs), per-`(stratum, rule)` backward `syn_fs` closure reusing `pg-rules`'s `Chains` (keeping MPR wide and earlier-stratum roots admitted), boundary-skip edges, `Tag::nonhead` support in `narrow_null_rules`, and `follow::non_head_names` coverage for allowed affix rules' syntactic features; allowed interior non-head affix rules remain refused under `construct.before-compounding-compound-rule-option`.
