---
semantics: false
breaking: false
---
- The Morph-LM scorer now takes `root_pos_id` from the root's own lexical part of speech, so a derived word is no longer scored as if its root had the derived part of speech.
- Raised the `pg-train` deploy gate's default `min_verses` from 500 to 2000.
- The `pangloss` binary now builds with the `morphlm` feature and loads a pack's `MLM1` section. The default language-model weight stays 0, so results do not change.
