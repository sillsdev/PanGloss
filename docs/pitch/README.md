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

`build.ps1` reads two facts at build time and puts them in the deck: the newest `v*` release tag
(`{{VERSION}}`) and the number of entries in `docs/divergences` (`{{DIVERGENCES}}`).

## Files

| Path | What it is |
|---|---|
| `pitch-short.md` | The deck, one page per `---` |
| `theme/pitch.css` | Motif's theme, plus a `roomy` layout and a Tamil font fallback |
| `figures/` | Page figures, drawn as Claude Design artboards (`.dc.html`) at their slot's exact size |
| `example/requests.jsonl` | The `pangloss serve` requests behind page 10 |

## Rechecking the worked examples

Pages 6, 7, 9 and 10 show output from the Tamil sample grammar (`tam-v0.1.0.zip`, CC BY-SA 4.0, from the Vern
sample release). Unzip it, then run
`pangloss serve --project tam/project/tam.fwdata < example/requests.jsonl`, and `pangloss parse <project> <word> --gloss`
for page 9. Rerun them when the pinned release changes.

## Facts that change

- Phonetic similarity is "coming soon" until the pull request for #1229 is in a release; then move it to "Now" on page 8 and 12.
- Vern is named "Vern (VS Code extension)" until a Marketplace release exists.
- Page 4 stays a placeholder until the overnight benchmark (#1254) has run.
