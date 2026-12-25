---
semantics: false
---
- Prune affix-process candidates early when `AffixAllomorphDef::required_syn_fs` constrains syntactic feature paths that no rule or stem family swap can modify: propagate the generalized common requirement onto `syn_fs` during analysis and reject non-subsumed roots in `lookup_replay` before synthesis (#1691).
- Skip suffix rules whose required environments all demand a following segment when nothing has been stripped to their right and no rule in the grammar can insert or move segments after the suffix (#1691).
