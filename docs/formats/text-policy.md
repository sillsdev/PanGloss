# Text policy: `pangloss-text-policy/v1`

A language's orthography normalization, non-word rules, segmentation joiners, and contact-language order in one sparse TOML document. Hosts store the override file; `.pgpack` manifests may embed a baseline policy in `PackManifest.text_policy`; PanGloss merges the layers at run time and never fetches URLs.

The serve op that inspects, sets, or clears the workspace layer is in [serve-protocol.md](serve-protocol.md), "Op `textPolicy`".

## Three-layer merge

1. **Layer 1 (`default`):** PanGloss built-in defaults (`unicode = "nfc"`, `case_policy = "preserve"`, `non_word_rules.no_letter = true` and every other `non_word_rules` key `false`, `all_caps_min_len = 2`, empty `equivalences`, `joiners`, `strippable_edge_chars`, and `contact_languages.ordered`). Sessions with no policy loaded therefore treat tokens with no letter (`123`, `--`) as non-words (`policy.no-letter`) in `check` and `classify`; a higher layer turns that off with `no_letter = false`.
2. **Layer 2 (`pgpack`):** optional `PackManifest.text_policy` embedded in a `.pgpack` container (capped at `256 KiB` by `PackLimits::max_text_policy_bytes`).
3. **Layer 3 (`workspace`):** optional sparse override loaded via `pangloss serve --text-policy <path>` or the `textPolicy` serve op.

### The `no_letter` rule and evaluation order

- `no_letter` runs before grammar and dictionary evaluation. A word with no letter that the grammar would accept (for example an authored root such as `1`) therefore reports `ignored` (`policy.no-letter`) in `check` and `non-word` in `classify`.
- A grammar whose orthography writes whole words without any letter-category character ships `no_letter = false` in its pack text policy (Layer 2), so the grammar sees those words.
- A letter is any Unicode letter, including modifier letters (Lm) and other letters (Lo). Marks such as U+02BC (`ʼ`, modifier apostrophe) and U+01C3 (`ǃ`, click) count as letters, so a token made of them is not a non-word.

Every field tracks per-key provenance (`"default"`, `"pgpack"`, `"workspace"`, or `"request"`).

## Document shape and caps

- UTF-8 TOML with optional leading BOM (`U+FEFF`), at most `256 KiB` (`262,144` bytes).
- `format = "pangloss-text-policy/v1"` is required.
- `language = "<bcp47>"` is optional; when present, it is validated against the session language.
- Unknown keys or tables are refused (`bad_request`) with `line:column`.
- Caps: `equivalences.len() <= 256`, `<= 1,024` entries per list field.

```toml
format = "pangloss-text-policy/v1"
language = "xx"

[pack]
url = "https://example.org/xx-policy.toml"
sha256 = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"

[normalization]
unicode = "nfc"            # "nfc" | "none"
case_policy = "preserve"   # "preserve" | "case-insensitive" | "title-case"
case_locale = "xx"

[[normalization.equivalences]]
id = "saltillo"
from = "ʼ"
to = "'"
note = "epenthetic glottal"

[segmentation]
joiners = ["'"]
strippable_edge_chars = ["\""]

[non_word_rules]
no_letter = true
urls = true
emails = true
mentions = false
hashtags = false
paths_and_dates = true
all_caps = false
camel_case = false
snake_case = false
digit_mixed = false
emoji_mixed = false
all_caps_min_len = 2

[contact_languages]
ordered = ["en", "fr"]
```

## Sparse deltas

List fields (`segmentation.joiners`, `segmentation.strippable_edge_chars`, `contact_languages.ordered`) accept either a full list (replacing the lower layer) or a sparse delta table `{ add = [...], remove = [...] }` / `{ replace = [...] }`. Combining `replace` with `add` or `remove` is refused (`bad_request`).

`normalization.equivalences` accepts either a full rule array (`[[normalization.equivalences]]` or inline array) or `[normalization.equivalences]` with `add` (array of `{ id, from, to, note? }`), `remove` (array of `id` strings), or `replace`. Empty `id` or `from`, duplicate `id`, duplicate `from`, and combining `replace` with `add`/`remove` are refused (`bad_request`).

## Equivalence rewriting and case folding

- `equivalences` run in a single left-to-right, non-recursive pass sorted by `from.len()` descending (UTF-8 bytes, tie-breaking by declaration order), with reversible `(charIndex, offset)` delta-table mapping back to the caller-sent string.
- In `check`, `equivalences` run after segmentation and before `script_inventory` and grammar lookup.
- `case_locale` selects pure-Rust locale-aware lowercasing (supporting Turkic `tr`/`az` dotted/dotless-I rules: `I` -> `ı`, `İ` / `I\u{0307}` -> `i`).

## Identity

`sourceSha256` is the lowercase hex SHA-256 over the canonical JSON serialization of the effective merged policy. When the effective policy equals the Layer-1 default, `inputsStamp` is unchanged.
