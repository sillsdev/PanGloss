---
semantics: false
breaking: false
---
- Tightened the edit-2 ball screen time slice to one quarter of remaining request time (`remaining() / 4`), leaving more budget for edit-2 fallback when a ball overruns its slice.
- Ran the bounded root n-gram fallback ahead of `Tier2`/`CostedTier2` on `ball_limited` edit-2 fallbacks (deduplicating verified candidates in `seen_d2` and suppressing `root_ngram_capped` when the following tier finishes exhaustively), and dropped the dead `max_edits == 1` guard on `run_costed`.
- Reported additive per-phase `ball_capped_<phase>_<reason>` / `ball_stopped_<phase>` codes alongside `ball_capped` / `ball_stopped` in `SuggestGroup.limits` (covering `build`, `load`, `backward`, `backward_det`, `forward`, `forward_det`, and `strings`).
- Added orthography-gated hyphen and apostrophe compound splits (plus internal separator replacement at `Substitute { from, to: " " }` cost) in `suggest` and added a standalone deterministic `SuggestWorkBudget` module.
