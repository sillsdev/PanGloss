---
breaking: true
---
- A host adds a user's words through the service only: the `lexicon` op (added stems) and the `wordLists` op. The C ABI
  drops `hc_lexicon_catalog_json`, `hc_lexicon_add_json`, `hc_lexicon_get_json`, `hc_lexicon_list_json`,
  `hc_lexicon_search_json`, `hc_lexicon_update_json`, `hc_lexicon_remove_json`, `hc_lexicon_clear_json`,
  `hc_lexicon_set_gloss_language_json`, `hc_lexicon_set_authority_json`, `hc_lexicon_import_json` and
  `hc_lexicon_export_json`, and `hc_abi_version()` is 7. The browser class `PanGlossGrammar` drops `classCatalog`,
  `addSuppliedEntry`, `getSuppliedEntry`, `listSuppliedEntries`, `searchSuppliedEntries`, `updateSuppliedEntry`,
  `removeSuppliedEntry`, `clearSuppliedEntries`, `setGlossLanguage`, `setEntryAuthority`, `exportSuppliedLexicon` and
  `importSuppliedLexicon`. The host keeps the LexiconDocument and sends the whole of it with `lexicon`; `inventory`
  lists the classes (`stemClasses`).
- `lexicon` takes an optional `expectedRevision` and answers `revision_conflict` when it is stale. It refuses a stem of nothing
  but spaces (`reason` `invalid_stem`). `inventory` answers `grammarName`, and the grammar mismatch error carries it.
