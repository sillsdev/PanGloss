---
semantics: false
---
- Add read-only `mode: "patch"` to the `wordLists` serve op with a shared lossless, comment-preserving `toml_parser` byte-span splicer (`toml_patch.rs`): applies atomic `add`/`remove` edits (NFD normalization, UTF-8 code point sort order, `onConflict: "move" | "skip"`), creates fresh canonical `pangloss-word-lists/v2` documents when `document`/`path` is omitted or blank with `language`, works for non-session languages without mutating session state, `inputsStamp`, or `VerdictCache`, preserves comments/layout/CRLF/BOM byte-for-byte outside edited spans, and verifies every result via `WordListsDocument::from_text` (#1746).
