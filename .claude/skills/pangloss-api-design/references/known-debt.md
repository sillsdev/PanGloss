# Known API debt

Where the surface departs from `SKILL.md`. Recorded 2026-11-27 against v0.35.4 from the API review. Do not copy these into new
surface; fix them in one release window with Motif, with no aliases or legacy spellings kept (owner policy 2026-11-27). Each has a follow-up issue where one exists.

## Flag conventions
- `--out <path>` is the main output of every command that writes one, `--<thing>-out` an extra output, `--json` machine output; `--json` is a boolean everywhere.
- `--flag=value` (`--guess=false`) and `--flag value` are handled by the shared parser.
- Id lists: comma-separated (`--without`, `--retire`), repeated flag (why-not `--expect`), space-separated positionals (generate).
- Casing: kebab-case flags; serve and `--describe` keys camelCase.

## Errors and exit codes
- Exit codes and typed `--json` errors are fixed (`docs/formats/error.md`): 0 ran, 1 failed, 2 usage, 3 missing prerequisite; one `pangloss.error` document. Commands without a bare `--json` still print free text on stderr only.
- Error shapes still differ: serve `{type:error,code}` per request, diagnostic `PANGLOSS_DIAGNOSTIC_ERROR`, `pangloss.compile-error` (nested in `detail` of `grammar_load_failed`).
- Batch stderr lines (`TIMEOUT`, `WORK_STEPS`) are machine-parsed: stderr is not only for humans there.

## Discovery
- No `--help` or `-h`; `pangloss --help` prints usage to stderr and exits 1.
- `--describe` flags carry only name, takes-value and summary: no value type, default, output schema id, exit codes or examples.
- About 25 `HC_*`, `PANGLOSS_*`, `PG_*` env vars are read; none is in `--describe`; some are undocumented
  (`HC_DEBUG_CANDIDATES`, `HC_APPLY_PATH_BUDGET`, `PG_ROOT_CACHE_STATS`).
- Env vars and the `--trace-*` rejection flags are invisible to a host that gates on `--describe`.

## Doc and code mismatches
1. `docs/formats/README.md` indexed 9 documents and omitted the generation, retire, parse-analysis, grammar-diagnostics,
   text-analysis and snapshot formats (now indexed; the files stay in `docs/`).

## Versions and parity
- Every JSON document carries `schema` (`pangloss.<name>`) and an integer `schemaVersion`; streams, batch TSV and SQLite declare theirs in `--describe` `outputSchema`. Input documents (generate request, phonology-examples request, facts context) still carry their own `version`.
- Diagnostic output has three names: `rejection-trace-v1.md`, `pangloss.diagnostic`, `--trace-rejections`.
- serve-only ops (inventory, match, effects) cannot be scripted from the CLI; CLI-only features (why-not, stats, analyze-text,
  `--without`, `--gloss`) have no serve op; serve `parse` has no per-request caps, guess or `without`.
- `--without` object kinds widened in #531 after #509 said entries and allomorphs only, with no capability bit to probe.
- No Motif caller and no plan (caller map, 2026-11-27), with the owner's decisions of the same day: `--without` and `--retire` are
  supported API (stable, kept for future capability); `--rule-costs`, `--query-fields`, `--include-selectable` are frozen (no growth);
  serve `shutdown` stays. Planned: `--shadowed` (motif#438), `generate --requests` (motif#278).
