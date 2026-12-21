# FST complexity budget: measurements and prior art

Moved out of [ADR 0013](../adr/0013-fst-complexity-budget.md) when that ADR was trimmed. Numbers are as recorded in November 2026.

## 2026-11-09 refusal measurements

The 2026-11-09 lane measurements behind main commit `6223110b` (#212) show:

| Stage 1 input | First refusing rule | Next complete vector | Conservative charge | First refused row |
|---|---|---:|---:|---:|
| Cebuano export | `prule16` | 262,144 rows | 243,269,632 bytes | 65,537 |
| Amharic XML | `prule6` | 262,144 rows | 226,492,416 bytes | 65,537 |

Both refused under the then-new 100 MiB / 65,536-row bounds, before allocating the next
complete vector; these alpha expansions grew eightfold per step in the measured case.
The separate BMP PUA domain still allows only 6,400 table IDs and private tokens
combined. These are component measurements, not completed morphology construction,
corpus savings, or semantic parity evidence. The experiment record
(`pg-fst-report.md` and `pg-fst-measure-65536.log`) is kept in the production
workspace's `lanes/`, outside this repository.

## 2026-11-11 rule-admission measurements

**Measured (2026-11-11, nine grammars, main with #232, retired instructions, filter cost counted).**

| Grammar | Net % less, rule admission | Net % less, with the tiled stage | % less work (steps), admission / with tiled | Oracle ceiling, % less work |
|---|---:|---:|---:|---:|
| Cebuano fwdata (reference) | 18.5 | 19.7 | 21.4 / 24.3 | 64.3 |
| Cebuano export | 32.0 | stage off | 35.0 | 94.1 |
| Amharic | 3.9 | stage off | 6.2 | 72.1 |
| Aweti | 5.0 | stage off | 6.0 | 99.4 |
| Indonesian | 3.5 | 6.0 | 5.2 / 8.0 | 36.7 |
| Mbugwe | 13.6 | stage off | 12.8 | 93.0 |
| Sena | 3.8 | 8.3 | 4.2 / 11.6 | 69.2 |
| Swahili | 15.3 | 16.1 | 18.1 / 20.8 | 69.4 |
| Tamil | 25.4 | 74.2 | 35.3 / 90.0 | 42.5 (rule oracle; the tiled stage is not a rule filter and passes it) |

No analysis was lost on any word of any grammar or conformance fixture. The filter's own cost is at most 1.2%
of the plain parse, the tiled stage's at most 0.45%. The structures are small: the per-rule tables total 75 to
2,811 states per grammar (largest 294 KB), the tiled table at most 1,967 states (at most 330 KB); the
largest intermediate while building the tiled table was 433,849 states plus arcs, inside B.


## Ceiling and prior art

**What the ceiling says.** A perfect rule filter would save 37% to 99%. Rule admission reaches 5% to 79% of
that. The gap is in rules with no surface piece (null affixes, reduplication, affixes of one segment that
another rule deletes or modifies) and in words with no analysis; four further mechanisms aimed at it were built
or measured and did not clear the rule (root reachability inside the search, exact treatment of always-applied
iterative rules, conditions for free rules, edge anchoring). They are recorded in the lane report with their
numbers and are not part of this decision.

**Prior art.** Compiling lexicon and rules into one transducer (Karttunen, Kaplan and Zaenen 1992; Karttunen
1994; the Divvun, GiellaLT and HFST family) removes the need for a filter by removing the parser. A cheap
necessary condition in front of an exact matcher is standard for regular expressions (Cox 2012; RE2; Hyperscan,
NSDI 2019), a regular superset of a stronger grammar goes back to Pereira and Wright 1991, and rule filters and
quick checks in front of unification parsing to Kiefer et al. 1999 and Matsuzaki et al. 2007. No source was
found for a sound per-rule superset of a rewrite cascade's output used to restrict an un-application parser, nor
for a morphological prefilter judged by net cost with its own cost counted; confidence moderate (several
searches were not run).

