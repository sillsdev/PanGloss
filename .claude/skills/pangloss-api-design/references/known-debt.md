# Known API debt

Where the surface still departs from `SKILL.md`, as of the v0.36.0 contract release. Do not copy these into new surface; fix
them in one release window with Motif, with no aliases or legacy spellings kept (owner policy 2026-11-27).

## Flags
- Id lists are spelled three ways: comma-separated (`--without`, `--retire`), repeated flag (why-not `--expect`), space-separated positionals (generate).

## Errors
- Commands without a bare `--json` (`batch`, `generate`, `import`, `grammar-health`, `analyze-text`, `phonology-examples`, `stats-cache`) print free text on stderr only.
- Error shapes still differ: serve `{type:error,code}` per request, the `pangloss.diagnostic` refusal line, and `pangloss.compile-error` (a stderr line from the loading commands; nested in `detail` of `grammar_load_failed` under `--json`).
- Batch stderr lines (`TIMEOUT`, `WORK_STEPS`) are machine-parsed: stderr is not only for humans there.
- A plain-text `parse` stopped at a cap or timeout exits 0 and shows its verdict only as `parse incomplete: ...` on stderr; read it from `--trace --json` or the serve response.

## Discovery
- Fixed (#539): per-flag `outputSchema` is now exposed in `--describe` for `--trace-*` and other format-switching flags.

## Versions and parity
- Diagnostic output has three names: `rejection-trace-v1.md`, `pangloss.diagnostic`, `--trace-rejections`.
- serve-only ops (inventory, match, effects) cannot be scripted from the CLI; CLI-only features (why-not, stats, analyze-text,
  `--without`, `--gloss`) have no serve op; serve `parse` has no per-request `guess` or `without` (per-request `maxWork`, `wordTimeoutMs` and `maxMemMib` are supported, tightening server ceilings).
- Fixed (#539): `--without` object kinds widened in #531 after #509 said entries and allomorphs only; `interfaces.withoutKinds` in `--describe` now exposes the accepted kinds directly from the `--without` parser.
- No Motif caller and no plan (caller map, 2026-11-27), with the owner's decisions of the same day: `--without` and `--retire` are
  supported API (stable, kept for future capability); `--rule-costs`, `--query-fields`, `--include-selectable` are frozen (no growth);
  serve `shutdown` stays. Planned: `--shadowed` (motif#438), `generate --requests` (motif#278).
- `--rule-costs` stays frozen with its Motif callers recorded (D9 of #552).
