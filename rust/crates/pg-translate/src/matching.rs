//! ADR 0034 step 2: the longest entry from the stem outward, then again with the result as the new stem.

use std::collections::BTreeSet;

use crate::lexicon::{Component, Lexicon};
use crate::{Kind, Piece};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Side {
    Before,
    Inside,
    After,
}

/// One way the lexicon's entries cover a word.
#[derive(Debug, Clone)]
pub(crate) struct Cover<'a> {
    /// The complex form that is now the stem, when one matched.
    pub entry: Option<&'a str>,
    pub covered: BTreeSet<usize>,
    pub tie: bool,
    /// One entry covers derivational affixes on both sides of the stem.
    pub spans_both_sides: bool,
}

/// The word's pieces, with the derivational affixes of each side as runs of one affix, nearest the stem first.
pub(crate) struct Word<'a> {
    pub pieces: &'a [Piece],
    entries: Vec<&'a str>,
    runs: Vec<(Side, Vec<usize>)>,
}

impl<'a> Word<'a> {
    pub(crate) fn new(lexicon: &'a Lexicon, pieces: &'a [Piece]) -> Self {
        let entries = pieces
            .iter()
            .map(|p| lexicon.entry_of(&p.entry, &p.msa))
            .collect();
        let stems = || {
            pieces
                .iter()
                .filter(|p| p.kind == Kind::Stem)
                .map(|p| p.place)
        };
        let (first, last) = (stems().min(), stems().max());
        let mut derivations: Vec<(Side, usize)> = (0..pieces.len())
            .filter(|&i| pieces[i].kind == Kind::Derivational)
            .map(|i| {
                let place = pieces[i].place;
                let side = if first.is_some_and(|f| place < f) {
                    Side::Before
                } else if last.is_some_and(|l| place > l) {
                    Side::After
                } else {
                    Side::Inside
                };
                (side, i)
            })
            .collect();
        derivations.sort_by_key(|&(side, i)| {
            let place = pieces[i].place;
            let outward = match side {
                Side::Before => usize::MAX - place,
                _ => place,
            };
            (side as u8, outward)
        });
        let mut runs: Vec<(Side, Vec<usize>)> = Vec::new();
        for (side, i) in derivations {
            match runs.last_mut() {
                Some((s, run)) if *s == side && pieces[run[0]].msa == pieces[i].msa => run.push(i),
                _ => runs.push((side, vec![i])),
            }
        }
        Word {
            pieces,
            entries,
            runs,
        }
    }

    /// The pieces that repeat the affix just inside them, which count for nothing more.
    pub(crate) fn repeats(&self) -> impl Iterator<Item = usize> + '_ {
        self.runs
            .iter()
            .flat_map(|(_, run)| run.iter().skip(1).copied())
    }

    pub(crate) fn has_derivations_on_both_sides(&self) -> bool {
        let on = |side| self.runs.iter().any(|(s, _)| *s == side);
        on(Side::Before) && on(Side::After)
    }

    fn is(&self, piece: usize, component: &Component) -> bool {
        self.entries[piece] == component.entry
            && component
                .msa
                .as_deref()
                .is_none_or(|msa| msa == self.pieces[piece].msa)
    }

    /// The pieces `components` add to `cover`, or `None` when the entry does not match.
    fn added(&self, components: &[Component], cover: &Cover) -> Option<BTreeSet<usize>> {
        let mut taken = BTreeSet::new();
        let mut used_runs: BTreeSet<usize> = BTreeSet::new();
        let mut core = cover.entry;
        let mut needs_core = core.is_some();
        let mut last_stem = None;
        let mut at = 0;
        while at < components.len() {
            let component = &components[at];
            if core == Some(component.entry.as_str()) {
                (core, needs_core, at) = (None, false, at + 1);
                continue;
            }
            let free = |i: &usize| !cover.covered.contains(i) && !taken.contains(i);
            let stem = (0..self.pieces.len()).find(|i| {
                self.pieces[*i].kind == Kind::Stem
                    && free(i)
                    && last_stem.is_none_or(|last| *i > last)
                    && self.is(*i, component)
            });
            if let Some(i) = stem {
                taken.insert(i);
                (last_stem, at) = (Some(i), at + 1);
                continue;
            }
            let run = self.runs.iter().enumerate().find(|(r, (_, run))| {
                !used_runs.contains(r) && free(&run[0]) && self.is(run[0], component)
            });
            if let Some((r, (side, run))) = run {
                // An entry lists its affixes in the order applied, which on one side is outward from the stem.
                if used_runs.iter().any(|&u| u > r && self.runs[u].0 == *side) {
                    return None;
                }
                let listed = components[at..]
                    .iter()
                    .take_while(|c| *c == component)
                    .count();
                if listed > run.len() {
                    return None;
                }
                used_runs.insert(r);
                taken.extend(run.iter().copied());
                at += listed;
                continue;
            }
            let inflection = (0..self.pieces.len()).find(|i| {
                self.pieces[*i].kind == Kind::Inflectional && free(i) && self.is(*i, component)
            });
            taken.insert(inflection?);
            at += 1;
        }
        let skips = used_runs.iter().any(|&r| {
            self.runs[..r]
                .iter()
                .enumerate()
                .any(|(inner, (side, run))| {
                    *side == self.runs[r].0
                        && !used_runs.contains(&inner)
                        && !cover.covered.contains(&run[0])
                })
        });
        let has_stem = cover.entry.is_some() || last_stem.is_some();
        (!needs_core && !skips && has_stem && !taken.is_empty()).then_some(taken)
    }

    fn sides(&self, pieces: &BTreeSet<usize>) -> bool {
        let on = |side| {
            self.runs
                .iter()
                .any(|(s, run)| *s == side && pieces.contains(&run[0]))
        };
        on(Side::Before) && on(Side::After)
    }
}

/// Every cover of the word; more than one only when entries tie.
pub(crate) fn covers<'a>(lexicon: &'a Lexicon, word: &Word<'a>) -> Vec<Cover<'a>> {
    let start = Cover {
        entry: None,
        covered: BTreeSet::new(),
        tie: false,
        spans_both_sides: false,
    };
    let mut done = Vec::new();
    let mut open = vec![start];
    // Each step covers at least one more piece, so this ends.
    while let Some(cover) = open.pop() {
        let stems: Vec<&str> = match cover.entry {
            Some(entry) => vec![entry],
            None => (0..word.pieces.len())
                .filter(|&i| word.pieces[i].kind == Kind::Stem)
                .map(|i| word.entries[i])
                .collect(),
        };
        let candidates: BTreeSet<usize> = stems
            .iter()
            .flat_map(|s| lexicon.forms_containing(s).iter().copied())
            .collect();
        let found: Vec<(usize, BTreeSet<usize>)> = candidates
            .into_iter()
            .filter_map(|f| Some((f, word.added(&lexicon.forms[f].components, &cover)?)))
            .collect();
        let Some(longest) = found.iter().map(|(_, taken)| taken.len()).max() else {
            done.push(cover);
            continue;
        };
        let best: Vec<_> = found
            .iter()
            .filter(|(_, taken)| taken.len() == longest)
            .collect();
        for (f, taken) in best.iter().rev().map(|b| (b.0, &b.1)) {
            let entry = lexicon.forms[f].entry.as_str();
            let tie = best
                .iter()
                .any(|(g, other)| lexicon.forms[*g].entry != entry && other == taken);
            open.push(Cover {
                entry: Some(entry),
                covered: cover.covered.union(taken).copied().collect(),
                tie: cover.tie || tie,
                spans_both_sides: cover.spans_both_sides || word.sides(taken),
            });
        }
    }
    done
}
