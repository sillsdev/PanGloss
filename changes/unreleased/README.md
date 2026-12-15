# Release-note fragments

One user-visible change adds one file here and does not touch `CHANGELOG.md`, so two pull requests
never edit the same lines.

- File name: `<issue-or-PR-number>-<short-slug>.md`, or the branch name when there is no number
  (`changelog-fragments-377.md`). It must be unique, end in `.md` and not be `README.md`.
- Content: one Markdown bullet in the style of `CHANGELOG.md`, starting `- `, with optional indented
  sub-bullets. Name the issue as `(#NNN)`. No heading, no blank-line-separated paragraphs.
- Docs-only and internal work needs no fragment.
- Optional front matter, before the bullet:

  ```
  ---
  semantics: true
  ---
  - Compound non-head stem names are no longer enforced (#NNN)
  ```

  Set `semantics: true` when the change can alter which readings a word gets: compounding, stem
  names, allomorph validity, or the analysis or synthesis paths. `release.ps1 -Prepare` lists those
  fragments first, under "### Parse results may change", so Motif reads them before bumping its pin.
  `semantics: false` is accepted.

  Set `breaking: true` when a client must change something: a renamed or removed wire field, flag,
  op or export, or an ABI or schema bump. Name what the client changes in the bullet. `release.ps1
  -Prepare` lists those fragments first, under "### Breaking and format changes". A fragment with
  both keys lists under breaking only. `breaking: false` is accepted.

  Any other key, or a value other than `true` or `false`, refuses the release (exit 33).

`rust/tools/release.ps1 -Prepare -Version X.Y.Z` appends every fragment to the new `## X.Y.Z` section
in file-name order (ordinal), commits the deletions and refuses a fragment that does not start with `- `.
A `## Unreleased` section in `CHANGELOG.md`, if one is still there, is folded in first.
