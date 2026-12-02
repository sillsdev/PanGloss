# cascade-simultaneous-deletion-environments

Entry in the ledger format (`.claude/skills/optimization-research/references/ledger-format.md`). Tags: VERIFIED (code read or run),
MEASURED (real runs), PROPOSED (not built). Grammars are named by shape only: grammar S has 14 cascade layers (lexicon, a zone layer,
nine simultaneous rewrite layers, two zone layers, a spelling layer); grammar T has 28 (23 iterative rewrite layers). Measurements are
cold, one process, a 20-core box at load 40 to 65, 4,200-word lists (60-word samples where the slow configuration needs seconds per
word). The screen is not the parser, so no work-step count exists: wall time and screen outcomes are reported.

## simultaneous-deletion-environments

- **Status:** ready (implemented in this change; measured).
- **Blowup it targets:** the cascade dropped both environments of every deletion subrule, because an iterative deletion can create its
  own next environment. A deletion layer with no environment relates every string to every string with any subset of the deletable
  tokens removed, so upstream layers may advance silently through runs of deletable tokens and the screen frontier becomes most of
  the lexicon trie. MEASURED on grammar S: its deletion rules are all simultaneous, and with environments dropped the screen runs out of
  its step budget on 51 of 60 words (3.1 s/word) even on determinised layers.
- **Mechanism (VERIFIED):** `widened` in `cascade_intersect/phon.rs` drops the environments of a deletion subrule only when the rule is
  iterative. A simultaneous deletion subrule is rendered like every other simultaneous subrule, a parallel branch with its contexts on
  the input side.
- **Why it is sound (VERIFIED):** HC's simultaneous application collects every site once on the unchanged input and picks, per site, the
  first subrule whose environments match that input (`pg_rules::rewrite::synthesize_sites`). The parallel replacement checks every
  branch's contexts on the upper string, and offers each matching branch and the identity, so HC's choice is among the offered
  outputs at every position. The rescan gap of iterative deletion needs an environment that appears after an earlier application of the
  same rule; a simultaneous rule never rescans.
- **Where in PanGloss:** `rust/crates/pg-foma/src/cascade_intersect/phon.rs`, `widened`. No C# counterpart: not a parser change.
- **Measured (MEASURED):** grammar S, layers of the phonology run grow from 26 to 55 states in total (environments kept). On the
  determinised screen layers of `pangloss screen` (release-profile `pangloss` with `foma-tools`, this branch rebased onto #683 with main
  including #676 merged in, 2026-12-02; box load average 40-60, so absolute times are inflated):

  | list | environments | undecided (budget) | cold us/word | yes | no | HC parses | losses |
  |---|---|---|---|---|---|---|---|
  | S, 60 words | dropped | 51 | 3,920,481 | 7 | 2 | 17 | 0 |
  | S, 60 words | kept | 0 | 379,138 | 25 | 35 | 17 | 0 |
  | S, 4,200 words | kept | 1 | 389,265 | 1,721 | 2,478 | 1,015 | 0 |

  The one undecided word with S is `Duođaštusdoaimmaheapmi` (`budget.screen-steps`). The 4,200-word run without the change was not run: at
  3.9 s/word it takes hours. The list without that word gives 0 undecided and 467,018 us/word (1,961 s, 1,721 yes, 2,478 no), so the time is not one budget word; the design's 366 us/word on
  the same list came from its own harness, not from this CLI path. An earlier harness run on the W6b base without #676 showed no gain
  (58 of 60 undecided either way). Grammar T has iterative rules only, so its layers are identical with and without the change.
- **Parity risk:** none for HC parses; the screen must never say `no` where HC parses. Guarded by the whole-rule differential over
  every deletion rule of the conformance suite (109 grammars, 55,432 strings, 9,606 on which the rule applied, 0 misses), named
  tests `simul_del_*` in `cascade_w6_fuzz`, and the fuzz generator, which makes deletions simultaneous on odd seeds.
- **Memo/cache?** no.
- **Prior art:** Kaplan and Kay 1994 (simultaneous application as a regular relation); Kempe and Karttunen 1996 (parallel replacement,
  contexts on the upper string).
- **Issues:** none yet.
- **Next step:** land with PR #676; then re-measure grammar S after the lift of simultaneous rules classified as block rules.
- **History:** 2026-12-02 implemented and measured.
