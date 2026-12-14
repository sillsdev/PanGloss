---
marp: true
theme: pitch
paginate: true
header: ''
title: PanGloss in Brief
description: What PanGloss gives an app that wants spell checking and word analysis from a FieldWorks grammar
---

<!-- _class: cover -->
<!-- _paginate: false -->

# PanGloss in Brief

**Your users already wrote a grammar.** PanGloss runs it inside your app: spell checking, word search and word building for a language, from a FieldWorks project.

<div class="scripts"><span lang="am">ቋንቋ</span><span lang="ar" dir="rtl">لغة</span><span lang="hi">भाषा</span><span lang="my">ဘာသာစကား</span><span lang="en">language</span></div>

###### For developers of translation and editing tools · SIL Global · PanGloss {{VERSION}} · December 2026

---

<!-- _class: cards roomy -->
<!-- header: The gap -->

# The grammar is stuck in FieldWorks

A **grammar** says how the words of a language are built. A FieldWorks project can hold one, and **HermitCrab** or **XAmple** can run it. Many translation teams have written one. Your app does not see it.

- **Your users have a grammar** It lives in a FLEx project, next to the lexicon and the texts, and it took real work to write. HermitCrab and XAmple are the two parsers that read it.
- **Your spell checker does not** A word list knows the words it was given. A grammar knows how a language builds new ones, so it accepts a form nobody has written down and rejects one that breaks a rule.
- **Your app cannot call it** HermitCrab is a .NET library inside FieldWorks. A browser, an editor extension or a native tool cannot load it easily.

> **What would help** The grammar your users already have, running inside your app, fast and light enough to answer as they type.

---

<!-- _class: roomy -->
<!-- header: The pieces -->

# Four pieces, one engine

**PanGloss** reads a FieldWorks project and runs its grammar. Your app picks the pieces it needs; each is a request to the same process.

- **Find-a-morpheme.** A better regex for a complex language. Pick an entry or an affix, and PanGloss finds every inflected form that could use it.
- **Spelling.** Check a word, get suggestions the grammar has verified, add roots, and words a person marked correct in FieldWorks are accepted. It handles several languages at once.
- **Build-a-word.** Give the morphemes, get the properly inflected word.
- **Back translation.** Gloss every morpheme of a text, with the same answer every time.

![](figures/pieces.dc.html)

Under all four is a fast, memory-light HermitCrab, or XAmple, run from the FLEx grammar the project already has. Nothing is exported or retyped. Version {{VERSION}} is out now with all four; near-term additions are marked **coming soon** and listed together on page 12.

---

<!-- _class: roomy -->
<!-- header: Speed and memory -->

# Fast and light

> **Placeholder** Numbers from the overnight benchmark ([#1255](https://github.com/sillsdev/PanGloss/issues/1255)). This page waits for the first full run, and quotes nothing until then.

<div class="trio">

**What the benchmark will show** PanGloss and the project's own parser (HermitCrab or XAmple, one per grammar) on the same words and the same CPUs, in wall-clock time, with a memory cap.

**How the comparison is kept fair** Machine runs first. If it does not finish in the limit, PanGloss reruns on exactly the words Machine attempted, and that row is the one a speed-up claim may use. Published numbers name the machine.

**What is already true** PanGloss ships as one file of 16 to 21 MB per platform, with no runtime to install. The Alpine builds are fully static.

</div>

---

<!-- _class: cols roomy -->
<!-- header: Your grammar, your parser -->

# HermitCrab or XAmple, finished or not

FieldWorks records which parser a project uses, and PanGloss reads that setting. A project set to XAmple and one set to HermitCrab both run on the same engine, so your app does not need to ask which one a team chose.

A grammar does not have to be finished. A project with no phonological features, or only some of them, still parses ([ADR 0009](https://github.com/sillsdev/PanGloss/blob/main/docs/adr/0009-partial-feature-grammars.md)). Phonological rules the author did write still apply, even where XAmple never ran them ([ADR 0008](https://github.com/sillsdev/PanGloss/blob/main/docs/adr/0008-provisional-definitions.md)). PanGloss works wherever your grammar works.

<div class="break"></div>

### Equivalent*

> **The asterisk** PanGloss is equivalent to HermitCrab, with {{DIVERGENCES}} documented divergences. Most are HermitCrab bugs that PanGloss does not copy. The rest are work limits, a few deletion cases and a few incomplete-phonology cases. [Read the list](https://github.com/sillsdev/PanGloss/blob/main/docs/divergences/README.md).

---

<!-- _class: cols roomy -->
<!-- header: Build-a-word -->

# Give the morphemes, get the word

A person picks a root and the affixes to add. PanGloss builds every surface form the grammar allows from them, in the order the grammar's rules put them.

### One example, run on {{VERSION}}

<div class="word"><span class="root"><b>வீடு</b><i>house</i></span><span><b>+ கள்</b><i>PL</i></span><span class="root"><b>= வீடுகள்</b><i>the surface form</i></span></div>

A sample Tamil project, one `generate` request, one surface and one derivation.

<div class="break"></div>

### Where it fits

- A morphology exercise or a lexicon editor can show the full paradigm of a word and let a person check it.
- A writing tool can offer the correctly inflected form when a person knows the parts and not the spelling.
- It runs with `pangloss generate` on the command line or the `generate` op of `pangloss serve`.

> **Coming soon** Build-a-word in Vern, the VS Code extension: add morphemes one at a time and see the word.

---

<!-- _class: cols roomy -->
<!-- header: Find-a-morpheme -->

# A better regex for complex languages

A regex finds letters, so a person who wants every inflected verb, or every noun with a plural suffix, has to guess at the letters. **Find-a-morpheme** takes the entry or the affix itself: pick it, hand over a word list, and PanGloss rules out the words that cannot use it. A parse confirms the rest.

It is `pangloss screen --query`, also the `screen` op in `serve`. A query can name a root, an affix, a rule, a natural class or a feature.

<div class="break"></div>

### One example, run on {{VERSION}}

The plural affix **-கள்** (gloss PL) against four Tamil words:

| word | screen | parse | uses PL? |
|---|---|---|---|
| வீடுகள் | maybe | house-PL | yes |
| வீடு | no | not needed | no |
| மரங்கள் | maybe | tree-PL | yes |
| பசுக்கள் | maybe | cow-PL | yes |

The screen rules out words that cannot use it without parsing them; a parse confirms the rest.

**no** means HermitCrab has no analysis of that word that uses the affix, so the screen never drops a word the parser would find.

> **Coming soon** Pick a morpheme by its form or its gloss, not only by id ([#1253](https://github.com/sillsdev/PanGloss/issues/1253)).

---

<!-- _class: cols roomy -->
<!-- header: Spelling -->

# Spelling that knows the grammar

A word list marks a word it has not seen as wrong. With the grammar behind it, PanGloss accepts words the language can build, and checks each correction before it offers it.

- **Check.** One status per word: `accepted`, `misspelled`, or `incomplete` when the search had to stop. The answer names the language and the source that decided it.
- **Suggest.** Case and diacritic variants, then edits of one or two letters. Every suggestion is a word the grammar accepts. A lookalike letter from the wrong script is flagged and fixed.
- **Normalisation.** NFC, NFD or mixed input are one word.

<div class="break"></div>

- **Add roots.** Words a person marked correct in FieldWorks are accepted. A root can be added to the session with the `lexicon` op, with no restart.
- **Several languages at once.** One session holds a grammar and any number of Hunspell dictionaries, one spelling source per language, and reports `mixed` text apart.

> **Coming soon** Suggestions by sound-alike letters, from the grammar's own phonology.

<!-- Source for "ranking by how common a word is": PanGloss #923 (later: real-word errors via a POS-aware n-gram model) and docs/design/speller-1.0.md ("pre-n-gram"). -->
> **Coming soon** Ranking by how common a word is. Today suggestions come in order of edit cost.

---

<!-- _class: cols roomy -->
<!-- header: Back translation -->

# Gloss every morpheme, deterministically

A morpheme-by-morpheme back translation helps a reviewer who does not read the language. PanGloss parses each word and prints the gloss of every morpheme the grammar found. Ask twice and the answer is the same.

<div class="break"></div>

### One example, run on {{VERSION}}

<div class="word"><span class="root"><b>வீடுகள்</b><i>house-PL</i></span><span class="root"><b>மரங்கள்</b><i>tree-PL</i></span><span class="root"><b>பசுக்கள்</b><i>cow-PL</i></span><span class="root"><b>பையன்</b><i>boy</i></span></div>

That is `pangloss parse --gloss` on a sample Tamil project, one word at a time.

---

<!-- _class: cols roomy -->
<!-- header: Ways in -->

# One process, JSON lines

`pangloss serve --project name.fwdata` loads the project once, then answers one JSON request per line on stdin and writes one answer per line on stdout. The same operations are also in the C library and the WebAssembly package.

- **Release binaries** for Linux, Alpine (static), macOS and Windows, x64 and arm64, with checksums. MIT licence.
- **Vern** (VS Code extension) runs it this way today.
- **`pangloss --describe`** lists every command and field of the release you run.

![](figures/ways.dc.html)

<div class="break"></div>

```
→ {"id":"1","op":"check","checks":[
    {"word":"வீடுகள்"},{"word":"வீடுகல்"}]}
← {"id":"1","results":[{"status":"accepted"},
    {"status":"misspelled"}],…}

→ {"id":"2","op":"generate","request":{
    "root":{"entryGuid":"01a13a61-…"},
    "morphemes":[{"entryGuid":"01a1383d-…"}]}}
← {"id":"2","seeds":[{"surfaces":[
    {"surface":"வீடுகள்"}]}],…}

→ {"id":"3","op":"screen","words":[…],
    "queries":[{"name":"plural",…}]}
← {"id":"3","rows":[{"wordform":"வீடு",
    "affected":"no"},…],…}
```

A real session on {{VERSION}}, Tamil sample project; `…` marks cut fields. Full lines: `docs/pitch/example/`.

---

<!-- _class: roomy -->
<!-- header: Trust -->

# You can check what it says

<div class="trio">

**Held to HermitCrab** A shared conformance suite of more than 180 grammars holds PanGloss to HermitCrab's answers. A fix to behaviour comes with a new case in that suite first.

**Differences are listed** {{DIVERGENCES}} documented divergences, each with its reason. Most are HermitCrab bugs that PanGloss does not copy.

**Never a false no** Find-a-morpheme says no only when HermitCrab has no such analysis. Anything it cannot show, it does not say no to.

</div>

**Honest stops.** A word that hits a work, time or memory limit comes back as `complete: false` with the reason, not as a wrong answer. Limits are set per request. **Stable surface.** The serve protocol changes only by adding fields within a schema version, and a client can read the version and the list of operations before it relies on either.

> **Where the record is** The divergence list is in `docs/divergences/`; the conformance suite is `sillsdev/fieldworks-parser-conformance`.

---

<!-- _class: axes roomy -->
<!-- header: Where it stands -->

# Where it stands

| | Now | Coming soon |
|---|---|---|
| **Engine** | HermitCrab and XAmple projects from FieldWorks, equivalent* to HermitCrab, PanGloss {{VERSION}} | Numbers from the overnight benchmark |
| **Pieces** | Find-a-morpheme, spelling, build-a-word, back translation | Sound-alike suggestions; find-a-morpheme by form or gloss |
| **Reach** | Native binaries, `pangloss serve`, C library, WebAssembly; Vern (VS Code extension) | Find-a-morpheme and build-a-word in Vern |

Vern is the testbed for putting it into editors and web pages. PanGloss reads the project file directly and does not launch FieldWorks.

---

<!-- _class: cols roomy -->
<!-- header: Next -->

# The ask, and thanks

1. **Try it in an afternoon.** Download a release binary, point `pangloss serve` at a FLEx project, and send it the requests on page 10.
2. **Tell us what is missing.** File an issue at [github.com/sillsdev/PanGloss/issues](https://github.com/sillsdev/PanGloss/issues). Say which piece, which grammar kind (HermitCrab or XAmple) and what your app needs.

### Building the grammar?

Use **Motif**, which helps you build a FieldWorks grammar with AI assistance and runs PanGloss underneath. Its companion deck is [Motif in Brief](https://github.com/sillsdev/motif/blob/main/docs/pitch/dist/Motif-in-Brief.pdf).

<div class="break"></div>

### With thanks

This work stands on that of David Weber, Andy Black, Stephen McConnel, Evan Antworth, Mike Maxwell, Gary Simons, Damien Daspit, John Maxwell and Ron Lockwood, and on every linguist who has built a grammar in FieldWorks.

> > **The invitation** Let every tool that handles a team's language use the grammar they already wrote.
