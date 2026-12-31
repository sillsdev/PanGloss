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

## `SCRN`: cascade layers and the finished screen

`SCRN` holds the compiled cascade layers (`PGCL`) and, from `pangloss pack`, the finished screen tables (`PGSR`) built from them, so a load does not reduce the layers or compute co-reachability again. The section is covered by the manifest's fingerprint and signature, gzipped by `--compress`, and bounded by `max_screen_bytes` like before.

All integers are little-endian:

| Bytes | Content |
|---|---|
| 4 | magic `PGSB` |
| 4 | envelope version, `1` |
| 8 | length `n` of the layers |
| `n` | `PGCL` cascade layers |
| rest | `PGSR` screen tables |

A section that starts with `PGCL` is bare layers: older packs, and packs whose screen has no encoding (a refused screen). The loader then builds the screen from the layers. It does the same when the `PGSR` version is not the one it reads or the tables exceed its decode limits. A damaged envelope, layers or tables fail the load.

`PGSR` version 3 stores the co-reachability bitset with equal rows, then equal columns, once: `n1` (columns in full), the two distinct counts, a row id per top state, a column id per last-layer state, then the distinct bits row by row in 64-bit words.

The layers stay in the section because queries and added stems build on them.
