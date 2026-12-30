---
breaking: false
---
- Skip candidate `<PhoneticOutput>` blocks that reference out-of-scope `<AlphaVariable variableFeature="..."/>` ids when generating `RhsOther` edits in `cascade_phon_edit_differential`, dropping unloadable edits from 21/1068 (24/986 on the 2026-12-29/30 nightlies) to 0/1068 (#1887).
