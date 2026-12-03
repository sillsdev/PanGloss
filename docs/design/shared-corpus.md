# Shared corpus

The real-language grammars and word lists are private and untracked, so a fresh worktree has none of
them. Every tool reads one shared location instead of a per-worktree copy.

**Root.** `PANGLOSS_CORPUS_ROOT` when set, else `$XDG_CACHE_HOME/pangloss/corpus` (`~/.cache/pangloss/corpus`;
`%LOCALAPPDATA%\pangloss\corpus` on Windows). It is outside every checkout. Resolved by `Get-CorpusRoot`
(`rust/tools/_common.ps1`) and `pg_conformance_fixtures::corpus::corpus_root()` (Rust); the two agree.

**Layout.**
- `<root>/<file>`: the files named in `rust/tools/corpus-manifest.json` (read by `pg.ps1 -Mode corpus-test` and the corpus gates).
- `<root>/sweep/<name>/`: one grammar, its `words.txt` and, for a `.fwdata`, its `WritingSystemStore/`, per entry of `rust/tools/sweep-manifest.json` (read by `sweep.ps1`).

**Populate once** (not per worktree), from wherever the private data lives on the machine:

```
pwsh -File rust/tools/corpus-populate.ps1 -Name tam -Grammar <path>/tam.fwdata -Words <path>/words.txt
pwsh -File rust/tools/corpus-populate.ps1 -List        # present or MISSING, per entry
```

On this machine the sources are `/home/johnm/work/fst-production-20261103/inputs/{main5,tam,swh}`
(`main5` holds the indonesian, sena, amharic, aweti and mbugwe XML grammars with `*.words.txt`).
Cebuano (160 MB, two candidate copies, see `docs/research/optimization/`) is not a manifest entry; run it by hand.

**Work sweep** (every grammar PARSE-EXACT, no word more work): build Before (main) and After, then

```
pwsh -File rust/tools/sweep.ps1 -Before <bin-main> -After <bin-change> -OutDir <scratch>/sweep [-Entries tam,swh]
```

It runs each grammar one at a time with `--threads=1 --work-columns`, compares with
`parse_compare.py --multiset --work` and exits 1 on any NOT-parse-exact word, word on one side, or word
with more work steps.
CAPPED words are counted, not failed: compare their partial signatures by hand (`sweep.md`). An entry may
list `exclude_words` whose status depends on the wall clock even for one binary (mbugwe `maanja`, settled
by hand); the sweep refuses unless exactly `excluded_count` lines were removed.

**Verified, not trusted.** Each manifest entry pins `grammar_sha256`, `words_sha256` and `word_count`.
`sweep.ps1` checks them before running and `corpus-populate.ps1` checks its source before writing; a
stale, truncated or foreign file is refused with exit 11 and the mismatch named, never swept. Populate
stages into a temp directory and swaps in by rename under an exclusive lock (`<root>/.populate.lock`);
a sweep holds the lock shared for its whole run, so it never sees a partial entry. Changing a grammar or
word list means updating the pins in the same PR.

**When the corpus is missing**, `sweep.ps1` and `pg.ps1 -Mode corpus-test` refuse before running with
exit 11, name the missing files and the root they looked in, and print the populate command. A corpus
gate called directly through cargo (`corpus::path`) panics with the same pointer; there is no silent skip.
`PANGLOSS_CORPUS_OPTIONAL=1` opts a run into skipping missing inputs (ignored under `PANGLOSS_CORPUS_REQUIRED`).
