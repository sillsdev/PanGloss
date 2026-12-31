# `.pgpack` `RUNT` and `META` payloads

The container (magic, section directory, gzip flag, digest) is version 2 and is documented in `pg-pack` (`rust/crates/pg-pack/src/format/v2.rs`). This page covers what the `RUNT` and `META` sections hold, after gunzipping.

The manifest's `required_runtime_features.payload_format_version` names the payload format. It is not the container version.

| Format | `RUNT` | `META` |
|---|---|---|
| 1 | JSON | JSON |
| 2 (written now) | header, GUID table, JSON with references | header, JSON with references |

This build reads both. An older build refuses a format 2 pack with `IncompatibleRuntimeFeatures`.

## Format 2

A FieldWorks GUID is 36 bytes of near-random text and most occur several times, too far apart for gzip to find. Format 2 stores each distinct GUID once, as 16 bytes, in one table that both sections use.

```text
RUNT  "PGGT" | version u32 LE (= 2) | guid_count u32 LE | guid_count * 16 bytes | JSON with references
META  "PGGR" | version u32 LE (= 2) | JSON with references
```

- A reference is four bytes: `0x01`, then the table index as three base-128 digits, most significant first. The table holds at most 2^21 GUIDs.
- A reference stands for the lowercase hyphenated text of its GUID, wherever that text occurred, inside a longer string included. Any other spelling stays as text.
- The GUIDs are numbered in order of first occurrence, `RUNT` before `META`.
- JSON escapes control characters, so `0x01` never occurs in the text being encoded.

Expanding the references gives back the format 1 bytes exactly, so `grammarId`, the semantic hash, the writing-system digest and every id a host sees are the same in both formats. A table index never leaves the loader.

The section byte limits (`PackLimits`) apply to the stored section and again to its expanded JSON. The total unpacked limit (`max_total_unpacked_bytes`) also counts the bytes expansion adds.
