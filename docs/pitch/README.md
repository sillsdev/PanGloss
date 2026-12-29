# PanGloss in Brief

A short pitch deck for developers who would add spell checking and word analysis from a FieldWorks grammar
to their app. It is the companion to Motif's [Motif in Brief](https://github.com/sillsdev/motif/tree/main/docs/pitch)
and uses the same theme, page layouts and build. Edit the words in `pitch-short.md`; the build makes the PDF.

## Build

```powershell
./build.ps1                # PDF and HTML into dist/
./build.ps1 -Format pdf    # one format: pdf, html or pptx
```

The committed PDF is `dist/PanGloss-in-Brief.pdf`; HTML and PPTX stay ignored. The build uses Marp CLI through
`npx` and needs Node.js plus Chrome, Edge or Chromium. On Linux set `CHROME_PATH`, or install a headless Chrome under
`~/.cache/pangloss-pitch` (Motif's `docs/pitch/README.md` shows how).

`-Source` takes the path of another deck, from this folder. It is built with the same theme, and its output goes beside
it. The slides of the [optimization paper](../research/optimization/optimization-paper.md) are built this way:

```powershell
./build.ps1 -Format pdf -Source ../research/optimization/optimization-talk.md
```

`build.ps1` reads two facts at build time and puts them in the deck: the newest `v*` release tag
(`{{VERSION}}`) and the number of entries in `docs/divergences` (`{{DIVERGENCES}}`).

## Files

| Path | What it is |
|---|---|
| `pitch-short.md` | The deck, one page per `---` |
| `theme/pitch.css` | Motif's theme, plus a `roomy` layout and a Tamil font fallback |
| `figures/` | Page figures, drawn as Claude Design artboards (`.dc.html`) at their slot's exact size |
| `bench-data.json` | Generated speed numbers for page 4 |
| `example/requests.jsonl` | The `pangloss serve` requests behind page 10 |

## Rechecking the worked examples

Pages 6, 7, 9 and 10 show output from `pangloss` 0.39.32 on the Tamil sample grammar, pinned by Vern in
`vern-sample.pin.json`:

- Repository and tag: `johnml1135/motif-sample-grammars`, `tam-v0.1.0` (CC BY-SA 4.0)
- Asset: `https://github.com/johnml1135/motif-sample-grammars/releases/download/tam-v0.1.0/tam-v0.1.0.zip`
- sha256: `90d18a711bbb6680b7144d356175d056a47ae3b0ecffceb6da197ffa37623fd2` (1,429,955 bytes)
- PanGloss: the `pangloss-linux-x64` asset of release v0.39.32 (any platform asset of that release works)

```bash
sha256sum tam-v0.1.0.zip            # must match the line above
unzip tam-v0.1.0.zip                # makes tam/project/tam.fwdata
pangloss serve --project tam/project/tam.fwdata < example/requests.jsonl > responses.jsonl
for w in வீடுகள் வீடு மரங்கள் பசுக்கள்; do pangloss parse tam/project/tam.fwdata $w --gloss; done
```

`example/responses.jsonl` is the raw output of that `serve` run (the first line is `ready`). Rerun both when the
pinned release changes.

## Facts that change

- Phonetic similarity is "coming soon" until the pull request for #1229 is in a release; then move it to "Now" on page 8 and 12.
- Vern is named "Vern (VS Code extension)" until a Marketplace release exists.
- Page 4 reads `bench-data.json`, which `tools/bench/update-numbers.ps1` writes from the committed run data (sillsdev/PanGloss#1279); rebuild the PDF after it changes. Never edit the file by hand.
