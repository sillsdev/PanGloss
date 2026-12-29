# Parse cost

Parse cost is a deterministic estimate of a word's instructions:

```
cost = (work_steps + floor(3 × slab_operations / 4)) × 200 + bytes allocated × 1.25 + allocator calls × 150
```

`work_steps` counts budget reservations. The cost meter also counts trail slab allocation, reference-count and reclamation operations at three quarters of a work unit each without spending the search budget. Each allocated trail slot is charged its 20-byte footprint, including reused slots; this amortizes the slab capacity and makes the charge independent of thread scheduling. Other bytes are requested from the allocator. Allocator calls are
`alloc`, `realloc` and `alloc_zeroed` on the counting allocator; a trail slot's synthetic byte charge is not a call. The FST
registers copied in `pg_fst::traverse` are still counted, at weight 0: once allocator calls are in, they add nothing.
The weights are constants in `pg-cost`, held in quarters of an instruction (`WEIGHT_SCALE`).

## What each measure is for

| Measure | Use | Moved by load? |
|---|---|---|
| `work_steps` | Caps, and the daily speed measure: `batch --work-columns`, then `parse_compare.py` | No |
| Instructions | A parser speed claim: `rust/tools/instruction-count.ps1` (callgrind, Linux and WSL) | No |
| Cost | Hosts and quick checks: `batch --cost-column`, then `cost-compare` | No; totals moved at most 0.0001% across thread counts and word order |
| CPU time | The extra check for a small, surprising or filter-overhead claim (ADR 0029) | Yes |
| Wall time | Never a comparison on a shared machine | Yes: +5% to +121% measured |

Every algorithm improvement gets counted steps and an instruction count: the same word list on both builds, per grammar.
Steps and cost predict direction; they do not replace that run, because a code change can change what a unit costs, and work
outside the step counter is invisible to steps.

## Instruction count

```
pwsh -NoProfile -File rust/tools/instruction-count.ps1 -Before <pangloss> -After <pangloss> -Grammar <grammar> -Words <words.txt>
```

Both are release binaries. The script runs each under `valgrind --tool=callgrind`, twice, at `--threads 1`, collecting only
while `Morpher::parse_word_run` is on the stack (`--toggle-collect=*parse_word_run*`; the thin `parse_word_opts` wrapper is
inlined), so the grammar load is not counted. It prints each side's two counts and the change of their mean in percent. A side
whose rounds differ by more than 0.5% is called out. It refuses (exit 2) a run that fails, a word whose status or signature
differs between runs, and a SKIPPED word.

- std `HashMap` keys are pinned by a preloaded shim (`instruction-count-fixed-random.rs`), and mimalloc's time-based purge is
  off (`MIMALLOC_PURGE_DELAY=-1`), so one binary counts the same twice. A pinned seed is one draw of the hash layout: four seeds
  gave parse counts 1.5% apart on one synthetic grammar, so a change of that order may be layout.
- Run files are named `sideA` and `sideB`: with `before` and `after` in the paths a binary compared with itself read +1%.
- Only `batch` is counted. `screen`, `suggest` and `stems` have no instruction count; their claims rest on CPU time of release
  binaries, labelled as such.

**Limit.** Linux instruction counts and wall time can be off by an order of magnitude in either direction for a filter's own
cost, compared with the Windows hardware counters. A claim that is small, surprising or about a filter's own overhead also
gets CPU time of the release binaries on a few heavy words, and is labelled as such.

**The Windows check.** `rust/tools/instruction-count-windows.ps1` compares two `pangloss.exe` by retired instructions, the
parse being the whole run minus an empty-word-list run. It only checks that callgrind still holds on Windows: run it after a
change of compiler, allocator, processor or build profile, and for a doubtful filter change (ADR 0029, which holds the
result of the last check).

## Why the weights are fixed

The weights follow the code more than the grammar, so a stored per-project weight earns nothing. They are constants of the
code and are not refitted (ADR 0029): two refits, after #585 and #587 (#588) and after #797 and #791 (#548), both kept them.
How they were chosen: `docs/research/parse-cost-weights-history.md`.

Cost is an index. It is read only as a ratio of two totals, so it is judged on its shape and on how well it predicts a change,
never on its level against instructions. It only sees changes in how much counted work happens: a constant-factor change, such
as a cheaper hash per register copied, leaves the counts identical and reads as no change.

## Cost is a report

No cap, deadline or parse decision reads cost, so it cannot change a parse. Measurement stays off
until a host asks for it, and asking on a build without `pg_cost::CountingAllocator` is an error
rather than a cost that silently omits allocation. `batch` refuses `--cost-column` with `--stats`,
because the collector's own allocations would count as parse cost.

Cost is compared only within one PanGloss version, on one word list, with no deadline. It never
compares two languages.

A capped cost is a lower bound for that side, so a word that newly caps would shrink the total and
read as an improvement. `cost-compare` therefore totals only words that are `ok` on both sides, and
reports how many words it left out (`excludedWords` in `--json`), including words capped on both
sides. If any word's status differs between the runs (`statusChanges`), the verdict is
"inconclusive" whatever the percent. A different signature on an `ok` word is reported beside the
verdict as `parseChanges`. A row whose status field is not `ok`, `CAP`, `TIMEOUT` or `SKIPPED`, as
happens when a word contains a tab, is refused as an unexpected shape.

## Deployed grammars

WASM keeps its default cap. `PanGlossGrammar.withoutWorkLimits` removes the attempt and work limits
for a host that trusts its grammar. The counters remain, but no cap can stop a word: counting costs
under 1% of a parse, and the root search cache admits entries by the work counted. On wasm32 `usize::MAX` is 2^32-1, so the limit is still about 4.29e9 units and a word can report
capped there. A word with no limit can run for minutes, blocks its thread, and can exhaust linear
memory and trap, so it belongs off the UI thread. WASM installs no
counting allocator, so it cannot report cost.

The evidence and open questions are in `openspec/changes/accurate-work-steps/design.md`.
