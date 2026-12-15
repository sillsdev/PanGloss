//! Alternative handling on a `Word`: cloning without them, and expanding a stashed tree into words.

use super::*;

impl Word {
    /// A clone that drops `Word::alternatives` (leaves it empty), mirroring C#'s `Word(Word)` copy
    /// constructor which never copies `_alternatives` ("Don't copy Alternatives", Word.cs:87). The
    /// plain `#[derive(Clone)]` copies every field, so this is used at the two boundary sites where
    /// C# starts a fresh candidate whose alternatives must NOT ride along — the per-stratum analysis
    /// seed (`AnalysisStratumRule.cs:106`) and the lexical-lookup clone
    /// (`Morpher.LexicalLookup`/`Word.SetRootAllomorph`) — so a canonical's stashed alternatives are
    /// never expanded twice. `source` **is** carried (C# repoints it, we set it explicitly at those
    /// sites right after).
    pub fn clone_without_alternatives(&self) -> Word {
        let mut c = self.clone();
        c.alternatives.clear();
        c
    }

    /// Folds `w` into this canonical word as an alternative.
    pub fn fold_alternative(&mut self, w: Word) {
        let alternative = Alternative::of(w, self);
        self.alternatives.push(alternative);
    }

    /// Reconstruct the full set of analysis candidates that `MergeEquivalentAnalyses` folded into
    /// this word — a faithful port of C# `Word.ExpandAlternatives` (Word.cs:491-533).
    ///
    /// The per-stratum merge (`AnalysisStratumRule.Apply`) keeps only one word per
    /// `AnalysisStateKey` (or `WordKey`-fallback match) flowing into deeper strata,
    /// stashing the folded repeats in `Word::alternatives` and every word's stratum-input in
    /// `Word::source`. This walks that `source` spine: it expands the
    /// source first, and — whenever the source itself expanded to two or more words (i.e. a merge
    /// happened upstream) — replays the delta this word accumulated since its source (the extra
    /// trail slots, the extra `non_heads`, and, at the synthesis boundary, the root allomorph) onto
    /// each of those expanded originals. The word's own `alternatives` are each expanded and appended.
    /// The net effect is that a candidate merged away at a shallow stratum is recovered with the
    /// deeper strata's rules grafted on, so synthesis sees exactly the candidate set the unmerged
    /// engine would have — this is what makes the merge a de-duplication rather than a loss.
    ///
    /// Deviations from C#, documented here rather than silently dropped:
    /// - the realizational-FS diff (Word.cs:515-524) is ported — see the `real_fs` block
    ///   below — but C#'s `Unify(diff, out newFS)` call **discards its own success flag**, so a
    ///   diff that fails to unify with `alt.real_fs` sets `alternative._realizationalFS` to a C#
    ///   `null` (`FeatureStruct.Unify`'s failure branch, FeatureStruct.cs:1043-1047) with no
    ///   downstream guard — a latent C# null-crash on whatever consumes it next. This port instead
    ///   leaves `alt.real_fs` unchanged on that failure (`Option::None` from `unify`), which is
    ///   strictly safer than reproducing a crash and is never exercised by any oracle-verified
    ///   fixture (a real family's shape-equivalent alternatives never carry genuinely conflicting
    ///   realizational feature diffs — flagged here rather than silently assumed);
    /// - `alternative.RootAllomorph = RootAllomorph` (Word.cs:525-526) is realized by copying the
    ///   root-derived fields straight off `self` (which already holds them, having had the identical
    ///   root applied to the identical shape) instead of re-running the lexicon, so this stays a pure
    ///   `Word` method with no grammar handle.
    pub fn expand_alternatives(&self) -> Vec<Word> {
        self.expand_alternatives_impl(None)
    }

    pub fn expand_alternatives_observed(
        &self,
        recorder: &dyn crate::observations::Recorder,
    ) -> Vec<Word> {
        self.expand_alternatives_impl(Some(recorder))
    }

    /// A ceiling stopped the expansion, so the word's alternatives were never built; the path says so.
    fn record_expansion_cut(&self, recorder: Option<&dyn crate::observations::Recorder>) {
        if let (Some(recorder), Some(cause)) = (recorder, crate::observations::CutCause::active()) {
            recorder.record_terminal(
                self,
                crate::observations::Decision::Cut {
                    cause,
                    stratum: self.stratum,
                },
            );
        }
    }

    fn expand_alternatives_impl(
        &self,
        recorder: Option<&dyn crate::observations::Recorder>,
    ) -> Vec<Word> {
        if !pg_fst::work::consume() {
            self.record_expansion_cut(recorder);
            return Vec::new();
        }
        let mut out: Vec<Word> = Vec::new();
        let originals: Option<Vec<Word>> = self
            .source
            .as_ref()
            .map(|s| s.expand_alternatives_impl(recorder));
        match &originals {
            // The general case: the source fanned out to >= 2 originals, so this word's delta must be replayed onto each of them.
            Some(o) if o.len() >= 2 => {
                let src = self
                    .source
                    .as_ref()
                    .expect("originals is Some => source is Some");
                let mut delta: Vec<_> = self
                    .trail
                    .slots_rev()
                    .take(self.trail.len().saturating_sub(src.trail.len()))
                    .collect();
                delta.reverse();
                for original in o {
                    if !pg_fst::work::consume() {
                        self.record_expansion_cut(recorder);
                        return Vec::new();
                    }
                    let mut alt = original.clone();
                    alt.shape = self.shape.clone();
                    // Rules unapplied since the source (cs:509-511 `MorphologicalRuleUnapplied`).
                    for &(rule, allomorph) in &delta {
                        alt.trail.push(rule, allomorph);
                    }
                    alt.mrule_app_index = alt.trail.len() as i32 - 1;
                    // Non-heads unapplied since the source (cs:512-514 `NonHeadUnapplied`).
                    for non_head in self.non_heads().iter().skip(src.non_heads().len()) {
                        alt.non_heads_mut().push(non_head.clone());
                    }
                    alt.non_head_app_index = alt.non_heads().len() as i32 - 1;
                    // Realizational-FS diff -- see the doc comment for the one documented divergence (C#'s discarded-success-flag null path).
                    if self.real_fs != src.real_fs {
                        let diff = pg_featstruct::subtract(&self.real_fs, &src.real_fs);
                        if let Some(new_fs) = pg_featstruct::unify(&alt.real_fs, &diff) {
                            alt.real_fs = new_fs;
                        }
                    }
                    // Root allomorph change (cs:525-526) — see the doc comment.
                    if self.root_allomorph != src.root_allomorph {
                        alt.shape = self.shape.clone();
                        alt.stratum = self.stratum;
                        alt.set_syn_fs(self.syn_fs().clone());
                        alt.set_mpr(self.mpr().clone());
                        alt.morphs = self.morphs.clone();
                        alt.flags.set_is_partial(self.flags.is_partial());
                        alt.root_allomorph = self.root_allomorph;
                        alt.set_root_runtime_id(self.root_runtime_id().map(str::to_owned));
                        // The guessed-root payload rides along with root_allomorph: both change together at the exact same site, never observable in isolation.
                    }
                    if let Some(recorder) = recorder {
                        alt.trace = recorder.advance(original.trace);
                    }
                    out.push(alt);
                }
            }
            // Special case (cs:499-503): no source, or a single-word source — this word stands alone.
            _ => out.push(self.clone()),
        }
        // Local alternatives (cs:530-531): every word folded into this one by the merge expands too.
        for alt in self.alternatives.iter() {
            out.extend(alt.word(self).expand_alternatives_impl(recorder));
            if pg_fst::work::stopped() {
                self.record_expansion_cut(recorder);
                return Vec::new();
            }
        }
        if pg_fst::work::stopped() {
            for abandoned in &out {
                abandoned.record_expansion_cut(recorder);
            }
            Vec::new()
        } else {
            out
        }
    }
}

#[cfg(test)]
mod tests;
