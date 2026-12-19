# Speller 1.0

Design of the Speller 1.0 release: vernacular and Hunspell spell checking in vern, with suggestions.
Terms (Check verdict, Suggestion, Spelling source, Wrong-script word, Cost table, Added stem) are in `CONTEXT.md`.
Owner decisions of 2026-12-09, epic [#1056](https://github.com/sillsdev/PanGloss/issues/1056), parent
[#908](https://github.com/sillsdev/PanGloss/issues/908). Decisions are recorded in ADRs 0020, 0021 and 0022.

## Purpose

Speller 1.0 is a demo in vern, built to learn what people actually want and to iterate quickly. It is
pre-n-gram: ranking is structural and a-priori only, with no frequency or typing data. vern is the only
1.0 client; PanGloss extends or adapts for other clients later.

## Spelling sources

Each language has exactly one Spelling source: a grammar or a Hunspell dictionary, never both
(ADR 0020, [#914](https://github.com/sillsdev/PanGloss/issues/914)).

Selection rule, per language:

1. the project's grammar, if it has one;
2. else a Hunspell dictionary;
3. else no source, which is quiet (no diagnostics) and answers `unknown-language`.

vern can override the choice per language (`vern.spell.sources`). A session rejects a second source for a
language it already holds. Across different languages the existing order and any-accept rule stand.
Every `check` and `suggest` answer names its source (`grammar` or `dictionary`,
[#1057](https://github.com/sillsdev/PanGloss/issues/1057)).

Hunspell packs:

- one `serve` holds one grammar plus M dictionary packs (multi-pack session, #914);
- vern downloads packs on demand from a pinned list of wooorm/dictionaries releases and shows each licence;
  users may supply their own packs; PanGloss never bundles them (most are GPL or LGPL);
- the Hunspell engine is Spellbook (alpha, MPL-2.0), accepted behind a gate: a benchmark plus an accuracy
  check on en, fr, es, pt, id and sw. Spellbook bugs go upstream as issues and PRs; fork only if the
  maintainer is unresponsive.

## Verdicts and wording

| Verdict | Wire status | Shown when | Wording (vern, from the status and `source`) |
|---|---|---|---|
| accepted | `accepted` | the source accepts the word | none |
| not recognized | `misspelled`, `source: grammar` | a grammar does not accept it | "not recognized by the grammar" |
| misspelled | `misspelled`, `source: dictionary` | a dictionary rejects it | "misspelled" |
| wrong-script | `wrong-script` (new, #1051) | look-alike letters, and the fixed word is accepted | names the letters, for example "Cyrillic а in a Latin word" |
| no source | `unknown-language` | no source for the language; quiet | nothing |

The other wire statuses in `docs/formats/serve-protocol.md` are unchanged: `incomplete` (the search
stopped), `mixed` (more than one language) and `skipped` (a cancel). PanGloss keeps `misspelled` on the wire
for both sources and adds `source`; "not recognized" is vern's display wording, not a wire status. A grammar
is the project's own account of its words, so a grammar language suggests and never accuses; a published
dictionary does accuse. A wrong-script word carries its fix (ADR 0021,
[#1051](https://github.com/sillsdev/PanGloss/issues/1051)).

Two overlays apply after the source decides:

- FieldWorks SpellingStatus, read-only: an approved word is accepted even if the source rejects it, a
  rejected word is flagged even if it parses. Approved words preseed the accepted list.
- The vern ignore list, applied last, with an "Ignore word" quick fix.

## Normalization

Input in any form (NFC, NFD or mixed) is normalized once at the operation boundary, the verdict cache is
keyed on the normalized form, and every returned form is NFC. Matching and the cache use NFD internally. Only NFC and NFD are used, never NFKC or
NFKD ([#1057](https://github.com/sillsdev/PanGloss/issues/1057)).

## Candidates and ranking

`suggest` ([#912](https://github.com/sillsdev/PanGloss/issues/912)) tries candidate tiers in this order,
and the source verifies every candidate:

1. case variants;
2. wrong-script fix, at zero edits ([#1051](https://github.com/sillsdev/PanGloss/issues/1051));
3. diacritic variants, at zero edits;
4. edit 1 (delete, insert, substitute, transpose), then edit 2, which runs only while time is left.

Default budget is 1 s in total and 10 suggestions, both configurable in vern. If the screen refuses a
grammar, suggest is still offered, with edit 1 only, and labelled slow.

Order within a tier is structural. With a Cost table, candidates are tried cheapest first and ranked by
total cost within each kind; without one every edit costs 1.0. `maxEdits` still counts raw edits, and an
optional `maxCost` cuts off costlier candidates ([#1058](https://github.com/sillsdev/PanGloss/issues/1058)).
Dictionary sources use Spellbook's own suggest.

## The cost table boundary

PanGloss reaches keyboard knowledge only through the Cost table: it builds the table from a keyboard and
`suggest` consumes it as numbers (ADR 0022 for the format, ADR 0023 for who builds it). The format is `pangloss.costTable/1`: sparse weighted edits for substitution, insertion,
deletion and transposition, asymmetric, keyed by grapheme, with default costs, a version and a source.
`suggest` takes the table inline and caches it by content hash. Diacritic and wrong-script equivalences are
built into PanGloss and are not in the table. Later, typing data converts into the same table, and the
#919 cascade can consume it.

## Keyboards

PanGloss builds the keyboard cost table (ADR 0023, [#1052](https://github.com/sillsdev/PanGloss/issues/1052));
vern finds the keyboard and sends its id or its `.kmx` bytes, and passes the returned table to `suggest`
once per project. Spelling logic and its data live in PanGloss; vern is plumbing.

- Prefab layouts are CLDR release-42 data embedded in PanGloss, chosen by layout id or language tag; a
  language with no layout uses US QWERTY.
- The user can import a Keyman keyboard; vern unzips the `.kmp` and sends the compiled `.kmx`, and PanGloss
  reads base, Shift and AltGr layers from it.
- Diacritic variants are not in the table: PanGloss generates them itself, with their own built-in low cost (zero today).
- The default, US QWERTY when nothing is known, is shown in status and can be overridden. The keyboard
  actually in use cannot be detected, so the override stays visible.

## The screen and slow mode

The screen must work on every rig grammar before any release: it rejects candidates before the parser sees
them. Its rejection rate is reported; 97% is a nice-to-have, not a threshold. When the screen refuses a
grammar, suggest runs in slow mode (edit 1 only, labelled) instead of failing.

## Settings

All in vern; PanGloss keeps no settings.

- `vern.spell.sources`: per-language source override.
- `vern.spell.severity.<category>`: severity per category (`notRecognized`, `misspelled`, `wrongScript` and
  `incomplete`). The default for not-recognized and misspelled is Information, so they show blue and apart from other lint. The Problems panel is kept
  and the theme sets the colour; no custom decorations.
- Suggestion budget and count.
- Keyboard override.
- Ignore list, and the quick fixes "Ignore word" and "Fix all wrong-script letters".

## Release gates and reported metrics

Gates:

- the screen works on every rig grammar;
- the #919 budgets on the rig set: edit 1 p50 at most 0.3 s, edit 2 p50 at most 1 s. If edit 2 misses,
  edit 1 becomes the default;
- the Spellbook benchmark and accuracy check;
- repo reviews.

Reported, not gated ([#1059](https://github.com/sillsdev/PanGloss/issues/1059)): top-1 and top-5 recall on
a synthetic typo set of about 500 words per rig grammar (edit 1 and 2, keyboard-weighted when a table is
given), p50 and p99 latency, the incomplete rate, and the screen rejection rate.

## Added stems

Every unknown word in a grammar language can get "Add stem..." beside "Fix to...". Dictionary languages
keep a plain word-list add. Decisions of 2026-12-09 (owner rounds 3 and R4).

- **Names are not special.** A name is an Added stem in a proper-noun class. If the grammar has none, PanGloss
  offers the grammar's noun classes, ranked by which make the word parse. When Motif imports the file it asks
  whether to create a proper-noun class.
- **Stem proposals.** For a word the grammar does not recognize, PanGloss returns as many choices as it can
  find, ranked, within the deadline (`complete: false` when cut off; stable order). A choice is one stem
  carrying the ranked list of word classes that fit it, each choice with the parse it yields; it is not one
  row per stem and class. The whole word is just a stem whose classes are the ones that parse it whole.
  It strips inflection and guesses roots, then ranks the choices by which make the word parse. `limit` is
  optional and defaults to unlimited. Clients (vern) show 5 by default and let the person expand. Saving
  writes one class per stem (a FieldWorks MSA holds one inflection class), so the host picks from the list.
  Owner decisions of 2026-12-15 ([#1256](https://github.com/sillsdev/PanGloss/issues/1256)).
- **Class detail (part B, [#1262](https://github.com/sillsdev/PanGloss/issues/1262)).** Static class info is built (PR 1a): `info` (name, parts, sample roots) on every `inventory.stemClasses` item and, once per class and keyed by the `id` the choices carry, in the `stems` reply's `classInfo`; abbreviation and description are not built yet. Per-choice detail is not built yet. Each
  candidate class can carry what it would look like: examples built with `generate`, chosen where the
  candidate classes differ, not a full paradigm. Detail is scoped to the top 5 choices by default, and
  follow-up queries fetch it for more. Per class: name and abbreviation, description, example roots already
  in the class, and example derivations that differ from the other candidates. Static class info goes on
  the existing `stemClasses` surface; per-choice derivations come from `stems` with an opt-in detail field.
- **Lazy, same deadline.** Proposals are computed when the menu opens, with the Suggestions, under the same
  deadline and cancel. A stopped computation is never cached.
- **Placement is decided: the `stems` serve op,** separate from `suggest`, with two modes. Mode 1 is proposals:
  given a list of words (a single word is a list of one, at most 500), it returns the stem choices per word
  (each with its ranked classes and a parse; at most `limit` when named, default every one found), in input order; a deadline or cancel returns the finished prefix
  ([#1084](https://github.com/sillsdev/PanGloss/issues/1084)). Mode 2 is the "Other..." preview: given a
  word, a stem and a class, it shows whether the word parses with that one root added, and with which affixes.
  ([#1080](https://github.com/sillsdev/PanGloss/issues/1080) tracks it.)
- **"Other..." form.** The person types a stem and picks a word class, optionally adds a gloss, and sees a
  live parse preview. The form refuses to save unless the original word parses with that stem.
- **Gloss.** Blank unless typed. A name's gloss is the name.
- **One file.** Added stems live in one file per grammar: the existing PanGloss `LexiconDocument` (`pg-lexicon`
  schema 2, the roots file vern reads, [vern #119](https://github.com/johnml1135/vern/issues/119)). That file is what is handed to Motif. It holds Added stems
  only: Fix-to changes the text, and Ignore stays per document.
- **Client menu order** (vern): Fix to... (up to 5), Add stem... (5 shown, expandable), Other..., Ignore word, Edit added
  words... (opens the file).

## Build order

1. #912 suggest v1 (lands first; cost, source and the script kind are additive after it);
2. #1057 check normalization, SpellingStatus overlay and `source`;
3. #914 multi-source session, Hunspell and the Spellbook gate;
4. #1051 wrong-script;
5. #1058 cost table, in parallel with vern keyboards (#1052);
6. Added stems (the stem-proposal function and the vern menu), after the core pieces above and still in 1.0;
   it moves to 1.1 only if it would delay the demo.

The vern-only items run in parallel throughout. Measurement (#1059) runs against the rig grammar set.

## Later

- Deadkey and multi-keystroke sequence slips.
- Typing-data capture: opt-in, local and per user, recording accepted fixes and fast delete-retype, with an
  explicit plain-text export. Design only, in an issue; not built now.
- Harvesting words people approve in FieldWorks back into Motif.
- N-grams and frequency ranking.
- A bulk "approve and replace across the project" action and an invalid-character verdict (both listed as later in the #1051 design comment).

Related: [modular warm runtime and pluggable ranking](../adr/0025-modular-warm-runtime-and-pluggable-ranking.md) and [suggest weights format](../formats/suggest-weights.md).
