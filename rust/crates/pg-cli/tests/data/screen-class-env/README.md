# Natural class and environment marks on a `.fwdata` project

Both files are the `pg-parse` `adhoc-affix-environment-copies` project (prefix `ta-` restricted to the environments `afterVowel` `/[V]_` and `beforeD` `/_d`; root `da`; the class `V` is named by `afterVowel` and by the `Voicing` rule's left context). `phon.fwdata` is that project unchanged. `env-only.fwdata` disables `Voicing`, so only `afterVowel` names `V`. Provenance is Rust-only (hand-written, not produced by LibLCM; no C# loader run); `screen_query_cli.rs` reads them.
