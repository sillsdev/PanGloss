//! The one disjunctive allomorph walk shared by all six synthesis callers: the control flow that must stay identical across them.

use super::synthesis_affix::free_fluctuates_with;
use crate::word::Word;
use pg_grammar_model::model::{AffixAllomorphDef, AllomorphId, Grammar};

/// What a caller asks of the walk.
#[derive(Clone, Copy)]
pub(super) enum Mode {
    /// Emit only the trail's recorded allomorph, when there is one.
    Affix(Option<Recorded>),
    /// Never reads the trail: emits every matching allomorph up to the break, so the recorded-allomorph exit cannot fire.
    Realizational,
    /// The first matching subrule, then stop; no applied list.
    Compound,
}

/// The allomorph the trail recorded for this rule, resolved against the rule's own list.
#[derive(Clone, Copy)]
pub(super) struct Recorded {
    pub id: AllomorphId,
    /// Its index in the rule, or `None` when the rule has no such allomorph.
    pub last: Option<usize>,
    /// Its MPR gate is closed on this word.
    pub gated_out: bool,
}

impl Recorded {
    /// `None` when the word's trail records no allomorph for the current rule.
    pub(super) fn of(g: &Grammar, word: &Word, allomorphs: &[AffixAllomorphDef]) -> Option<Self> {
        let id = word.current_recorded_allomorph()?;
        let last = allomorphs.iter().position(|a| a.id == id);
        let gated_out = last.is_some_and(|k| {
            let allo = &allomorphs[k];
            super::mpr_gate_reason(g, &allo.required_mpr, &allo.excluded_mpr, &word.mpr, None)
                .is_some()
        });
        Some(Self {
            id,
            last,
            gated_out,
        })
    }

    /// Output is only the recorded allomorph, so when it is absent or gated out the earlier ones only block.
    fn skippable(self) -> bool {
        self.last.is_none() || self.gated_out
    }
}

/// One candidate's result.
pub(super) enum Step {
    /// Gate closed or no compiled FST: nothing ran.
    Skip,
    /// The FST ran and did not match.
    Miss,
    /// The FST matched and the output word is built.
    Hit(Word),
}

pub(super) enum Outcome {
    /// The work budget stopped the walk.
    Stopped,
    /// The recorded-allomorph exit fired before any work: no candidate was visited.
    Skipped,
    Ran(Vec<Word>),
}

pub(super) trait Walk {
    fn len(&self) -> usize;
    /// An observer (trace, stats, partials) still sees every event of the candidates the exit skips.
    fn observed(&self) -> bool;
    /// Called once, after the exit decision, before the first candidate: build the word's segments.
    fn prepare(&mut self);
    /// Candidate `i`, with the indices already applied in this walk.
    fn step(&mut self, i: usize, applied: &[u16]) -> Step;
    /// A built word is about to be emitted (`keep`) or dropped because the trail recorded another allomorph.
    fn hit(&mut self, i: usize, word: &mut Word, keep: bool);
    /// Whether a match at `i` ends the walk.
    fn breaks_after(&self, i: usize) -> bool;
    /// The break at `i` skipped the recorded allomorph `blocked`.
    fn blocked(&self, _blocked: AllomorphId, _blocker: usize) {}
}

/// The disjunctive-allomorph break: stop after the first match unless that allomorph is environment or syn-constrained, or free-fluctuates with the next one.
pub(super) fn breaks_after_allomorph(
    g: &Grammar,
    allomorphs: &[AffixAllomorphDef],
    i: usize,
) -> bool {
    let allo = &allomorphs[i];
    let next_free_fluctuates = allomorphs
        .get(i + 1)
        .is_some_and(|next| free_fluctuates_with(g, allo, next));
    !next_free_fluctuates
        && allo.environments.is_empty()
        && g.fs_interner.get(allo.required_syn_fs).is_empty()
}

pub(super) fn walk<W: Walk>(w: &mut W, mode: Mode) -> Outcome {
    let recorded = match mode {
        Mode::Affix(recorded) => recorded,
        Mode::Realizational | Mode::Compound => None,
    };
    let skippable = recorded.is_some_and(|r| skip_enabled() && r.skippable());
    if skippable && !w.observed() {
        #[cfg(test)]
        super::synthesis_affix::recorded_skip_probe::note_skip();
        return Outcome::Skipped;
    }
    // An observer still sees every event of the skipped runs, while the work total stays what the unobserved parse spends.
    let _suspended = skippable
        .then(pg_fst::work::active_budget)
        .flatten()
        .map(|budget| budget.suspend());
    w.prepare();
    let last = recorded.and_then(|r| r.last);
    let mut output = Vec::new();
    // Indices already applied, recorded on each output morph before the producing index is added.
    let mut applied: Vec<u16> = Vec::new();
    for i in 0..w.len() {
        if last.is_some_and(|last| i > last) {
            break;
        }
        if !pg_fst::work::consume() {
            return Outcome::Stopped;
        }
        let mut word = match w.step(i, &applied) {
            Step::Skip => continue,
            Step::Miss => {
                #[cfg(test)]
                super::synthesis_affix::recorded_skip_probe::note_fst_run();
                continue;
            }
            Step::Hit(word) => word,
        };
        #[cfg(test)]
        super::synthesis_affix::recorded_skip_probe::note_fst_run();
        let keep = recorded.is_none_or(|r| r.last == Some(i));
        w.hit(i, &mut word, keep);
        if keep {
            output.push(word);
        }
        applied.push(i as u16);
        if w.breaks_after(i) {
            if let Some(r) = recorded.filter(|r| r.last.is_some_and(|k| k > i)) {
                w.blocked(r.id, i);
            }
            break;
        }
    }
    Outcome::Ran(output)
}

#[inline]
fn skip_enabled() -> bool {
    #[cfg(test)]
    {
        super::synthesis_affix::recorded_skip_probe::enabled()
    }
    #[cfg(not(test))]
    {
        true
    }
}
