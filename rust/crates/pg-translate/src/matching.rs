//! ADR 0034's matching: the longest entry from the stem outward, then again with its result.

use crate::lexicon::{Component, Lexicon};
use crate::sorted::{insert_by, insert_new};
use crate::{Kind, Piece, Position};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Side {
    Before,
    After,
}

/// The derivational affixes of one stem on one side that are one affix, nearest the stem first.
struct Run {
    stem: usize,
    side: Side,
    pieces: Vec<usize>,
}

/// One way the lexicon's entries cover a word.
#[derive(Debug, Clone)]
pub(crate) struct Cover<'a> {
    /// The complex form that is now the stem, when one matched.
    pub entry: Option<&'a str>,
    /// Piece indexes, ascending, as `dropped` is.
    pub covered: Vec<usize>,
    /// Covered repeats of an affix that no entry names, filled when the cover is complete.
    pub dropped: Vec<usize>,
    pub tie: bool,
    /// Names of complex-form entries tied with `entry` on the exact same covered pieces.
    pub tie_entries: Vec<String>,
    /// One entry covers derivational affixes on both sides of the stem.
    pub spans_both_sides: bool,
}

/// Whether two derivational pieces share the same entry and MSA (one circumfix pair).
pub(crate) fn is_circumfix_pair(a: &Piece, b: &Piece) -> bool {
    a.kind == Kind::Derivational
        && b.kind == Kind::Derivational
        && a.entry == b.entry
        && a.msa == b.msa
}

/// The word's pieces, with each derivational affix given to the stem it attaches to.
pub(crate) struct Word<'a> {
    pub pieces: &'a [Piece],
    entries: Vec<&'a str>,
    /// In order of stem, side and distance from the stem.
    runs: Vec<Run>,
    /// A derivational affix whose stem cannot be told.
    unplaced: bool,
}

impl<'a> Word<'a> {
    pub(crate) fn new(lexicon: &'a Lexicon, pieces: &'a [Piece]) -> Self {
        let entries = pieces
            .iter()
            .map(|p| lexicon.entry_of(&p.entry, &p.msa))
            .collect();
        let stems = || (0..pieces.len()).filter(|&i| pieces[i].kind == Kind::Stem);
        let mut placed = Vec::new();
        let mut unplaced = false;
        for (i, piece) in pieces.iter().enumerate() {
            if piece.kind != Kind::Derivational {
                continue;
            }
            let left = stems()
                .filter(|&s| pieces[s].place < piece.place)
                .max_by_key(|&s| pieces[s].place);
            let right = stems()
                .filter(|&s| pieces[s].place > piece.place)
                .min_by_key(|&s| pieces[s].place);
            let owner = match (left, right, piece.position) {
                (Some(stem), None, _) | (Some(stem), Some(_), Some(Position::Suffix)) => {
                    Some((stem, Side::After))
                }
                (None, Some(stem), _) | (Some(_), Some(stem), Some(Position::Prefix)) => {
                    Some((stem, Side::Before))
                }
                _ => None,
            };
            match owner {
                Some((stem, side)) => {
                    let outward = |&(stem, side, i): &(usize, Side, usize)| {
                        let distance = pieces[i].place.abs_diff(pieces[stem].place);
                        (pieces[stem].place, side, distance)
                    };
                    insert_by(&mut placed, (stem, side, i), |a, b| {
                        outward(a).cmp(&outward(b))
                    });
                }
                // On no side, it is inner only to a compound over both neighbours; other entries do not depend on it.
                None => unplaced = true,
            }
        }

        let mut runs: Vec<Run> = Vec::new();
        for (stem, side, i) in placed {
            let repeats = |run: &Run| {
                let inner = run.pieces.last().map(|&p| &pieces[p]);
                run.stem == stem
                    && run.side == side
                    && inner.is_some_and(|p| {
                        p.msa == pieces[i].msa && p.place.abs_diff(pieces[i].place) == 1
                    })
            };
            match runs.last_mut() {
                Some(run) if repeats(run) => run.pieces.push(i),
                _ => runs.push(Run {
                    stem,
                    side,
                    pieces: vec![i],
                }),
            }
        }
        Word {
            pieces,
            entries,
            runs,
            unplaced,
        }
    }

    /// The pieces that repeat the affix just inside them, which count for nothing more.
    pub(crate) fn repeats(&self) -> impl Iterator<Item = usize> + '_ {
        self.runs
            .iter()
            .flat_map(|run| run.pieces.iter().skip(1).copied())
    }

    /// Pairs of `(before_run_idx, after_run_idx)` that form circumfixes across a stem.
    fn circumfix_run_pairs(&self) -> Vec<(usize, usize)> {
        let stem_places = || {
            self.pieces
                .iter()
                .filter(|p| p.kind == Kind::Stem)
                .map(|p| p.place)
        };
        let min_stem = stem_places().min();
        let max_stem = stem_places().max();
        let mut pairs = Vec::new();
        let mut used_after = Vec::new();
        for (ia, ra) in self.runs.iter().enumerate() {
            if ra.side != Side::Before {
                continue;
            }
            let Some(&pa) = ra.pieces.first() else {
                continue;
            };
            let found = self.runs.iter().enumerate().find(|(ib, rb)| {
                if rb.side != Side::After || used_after.contains(ib) {
                    return false;
                }
                let same_or_outer = ra.stem == rb.stem
                    || (Some(self.pieces[ra.stem].place) == min_stem
                        && Some(self.pieces[rb.stem].place) == max_stem);
                same_or_outer
                    && rb
                        .pieces
                        .first()
                        .is_some_and(|&pb| is_circumfix_pair(&self.pieces[pa], &self.pieces[pb]))
            });
            if let Some((ib, _)) = found {
                used_after.push(ib);
                pairs.push((ia, ib));
            }
        }
        pairs
    }

    /// Piece indexes that are the secondary (after-stem) half of a paired circumfix.
    pub(crate) fn circumfix_secondaries(&self) -> Vec<usize> {
        let mut out = Vec::new();
        for (_, ib) in self.circumfix_run_pairs() {
            for &piece_idx in &self.runs[ib].pieces {
                insert_new(&mut out, piece_idx);
            }
        }
        out
    }

    /// Whether the order of the derivations is in doubt under `cover`.
    pub(crate) fn order_in_doubt(&self, cover: &Cover) -> bool {
        if self.unplaced {
            return true;
        }
        if cover.spans_both_sides {
            return false;
        }
        let pairs = self.circumfix_run_pairs();
        let paired_pieces: Vec<usize> = pairs
            .iter()
            .flat_map(|&(ia, ib)| {
                self.runs[ia]
                    .pieces
                    .iter()
                    .chain(&self.runs[ib].pieces)
                    .copied()
            })
            .collect();
        self.on_both_sides(|run| {
            run.pieces
                .first()
                .is_none_or(|p| !paired_pieces.contains(p))
        })
    }

    /// Affixes on both sides of one stem, or outside the first and the last stem of a compound.
    fn on_both_sides(&self, counts: impl Fn(&Run) -> bool) -> bool {
        let runs: Vec<&Run> = self.runs.iter().filter(|r| counts(r)).collect();
        let places = || {
            self.pieces
                .iter()
                .filter(|p| p.kind == Kind::Stem)
                .map(|p| p.place)
        };
        let outer = |side, end: Option<usize>| {
            runs.iter()
                .any(|r| r.side == side && Some(self.pieces[r.stem].place) == end)
        };
        (outer(Side::Before, places().min()) && outer(Side::After, places().max()))
            || runs
                .iter()
                .any(|a| runs.iter().any(|b| a.stem == b.stem && a.side != b.side))
    }

    fn is(&self, piece: usize, component: &Component) -> bool {
        self.entries[piece] == component.entry
            && component
                .msa
                .as_deref()
                .is_none_or(|msa| msa == self.pieces[piece].msa)
    }

    /// What `components` add to `cover`, or `None` when the entry does not match.
    fn added(&self, components: &[Component], cover: &Cover) -> Option<Vec<usize>> {
        let mut taken: Vec<usize> = Vec::new();
        // Stems first, so that an affix is taken only from a stem the entry names.
        let mut affixes = Vec::new();
        let mut core = cover.entry;
        let mut last_stem = None;
        for (at, component) in components.iter().enumerate() {
            if core == Some(component.entry.as_str()) {
                core = None;
                continue;
            }
            let stem = (0..self.pieces.len()).find(|&i| {
                self.pieces[i].kind == Kind::Stem
                    && !cover.covered.contains(&i)
                    && last_stem.is_none_or(|last| i > last)
                    && self.is(i, component)
            });
            match stem {
                Some(i) => {
                    insert_new(&mut taken, i);
                    last_stem = Some(i);
                }
                None => affixes.push(at),
            }
        }
        let mut used_runs: Vec<usize> = Vec::new();
        let mut inflected = false;
        let mut named_up_to = 0;
        for at in affixes {
            if at < named_up_to {
                continue;
            }
            let component = &components[at];
            let free = |i: usize| !cover.covered.contains(&i) && !taken.contains(&i);
            let held = |i: usize| !free(i);
            // The next piece of a run that no entry has named yet: a larger entry may name a repeat.
            let run = self.runs.iter().enumerate().find(|(r, run)| {
                !used_runs.contains(r)
                    && held(run.stem)
                    && run
                        .pieces
                        .iter()
                        .find(|&&i| free(i))
                        .is_some_and(|&i| self.is(i, component))
            });
            if let Some((r, run)) = run {
                // An entry lists its affixes in the order applied, which on one side is outward from the stem.
                let applied_later = |&u: &usize| {
                    u > r && self.runs[u].stem == run.stem && self.runs[u].side == run.side
                };
                if used_runs.iter().any(applied_later) {
                    return None;
                }
                let listed = components[at..]
                    .iter()
                    .take_while(|c| *c == component)
                    .count();
                let unnamed: Vec<usize> = run.pieces.iter().copied().filter(|&i| free(i)).collect();
                if listed > unnamed.len() {
                    return None;
                }
                named_up_to = at + listed;
                insert_new(&mut used_runs, r);
                for &i in &unnamed[..listed] {
                    insert_new(&mut taken, i);
                }
                continue;
            }
            let inflection = (0..self.pieces.len()).find(|&i| {
                self.pieces[i].kind == Kind::Inflectional && free(i) && self.is(i, component)
            });
            insert_new(&mut taken, inflection?);
            inflected = true;
        }
        let needs_core = cover.entry.is_some() && core.is_some();
        let has_stem = cover.entry.is_some() || last_stem.is_some();
        // A link to a lone stem adds nothing to it, and must not stand in its place.
        let adds = cover.entry.is_some() && !taken.is_empty() || taken.len() >= 2;
        let matches = !needs_core
            && has_stem
            && adds
            && !self.passes_over(&taken, &used_runs, inflected, cover);
        matches.then_some(taken)
    }

    /// Whether a match would leave out a derivation that applies before something it covers.
    fn passes_over(
        &self,
        taken: &[usize],
        used_runs: &[usize],
        inflected: bool,
        cover: &Cover,
    ) -> bool {
        let left = |i: usize| !cover.covered.contains(&i) && !taken.contains(&i);
        let inner_run = used_runs.iter().any(|&r| {
            let outer = &self.runs[r];
            self.runs[..r].iter().enumerate().any(|(inner, run)| {
                run.stem == outer.stem
                    && run.side == outer.side
                    && !used_runs.contains(&inner)
                    && !cover.covered.contains(&run.pieces[0])
            })
        });
        let stems = || {
            (0..self.pieces.len())
                .filter(|&i| self.pieces[i].kind == Kind::Stem && !left(i))
                .map(|i| self.pieces[i].place)
        };
        let (first, last) = (stems().min(), stems().max());
        // Inflection applies after every derivation, and a compound after those between its stems.
        let repeat = |i: usize| {
            self.runs
                .iter()
                .any(|run| run.pieces.contains(&i) && !left(run.pieces[0]))
        };
        let derivation = (0..self.pieces.len()).any(|i| {
            let place = Some(self.pieces[i].place);
            self.pieces[i].kind == Kind::Derivational
                && left(i)
                && !repeat(i)
                && (inflected || (first < place && place < last))
        });
        inner_run || derivation
    }

    /// Counts what is left of a covered run as repeats, once no further entry can name them.
    fn drop_repeats(&self, cover: &mut Cover) {
        for run in &self.runs {
            if run.pieces.iter().any(|i| cover.covered.contains(i)) {
                for &i in &run.pieces {
                    if insert_new(&mut cover.covered, i) {
                        insert_new(&mut cover.dropped, i);
                    }
                }
            }
        }
    }

    fn sides(&self, pieces: &[usize]) -> bool {
        self.on_both_sides(|run| run.pieces.iter().any(|i| pieces.contains(i)))
    }
}

/// Cap on state expansions in `covers` to prevent exponential blowup on dense/tied words.
pub(crate) const MAX_COVER_STEPS: usize = 256;

/// Every cover of the word; more than one only when entries tie.
pub(crate) fn covers<'a>(lexicon: &'a Lexicon, word: &Word<'a>) -> Vec<Cover<'a>> {
    let start = Cover {
        entry: None,
        covered: Vec::new(),
        dropped: Vec::new(),
        tie: false,
        tie_entries: Vec::new(),
        spans_both_sides: false,
    };
    let fallback = || {
        vec![Cover {
            entry: None,
            covered: Vec::new(),
            dropped: Vec::new(),
            tie: true,
            tie_entries: Vec::new(),
            spans_both_sides: false,
        }]
    };
    let mut done = Vec::new();
    let mut open = vec![start];
    // The same cover reached by two routes is followed once.
    let mut seen = Vec::new();
    let mut steps = 0usize;
    // Each step covers at least one more piece, so this ends.
    while let Some(mut cover) = open.pop() {
        steps += 1;
        if steps > MAX_COVER_STEPS {
            return fallback();
        }
        let stems: Vec<&str> = match cover.entry {
            Some(entry) => vec![entry],
            None => (0..word.pieces.len())
                .filter(|&i| word.pieces[i].kind == Kind::Stem)
                .map(|i| word.entries[i])
                .collect(),
        };
        let mut candidates: Vec<usize> = Vec::new();
        for stem in &stems {
            for &f in lexicon.forms_containing(stem) {
                insert_new(&mut candidates, f);
            }
        }
        let mut found: Vec<(&str, Vec<usize>)> = Vec::new();
        for f in candidates {
            let form = &lexicon.forms[f];
            if let Some(taken) = word.added(&form.components, &cover) {
                insert_new(&mut found, (form.entry.as_str(), taken));
            }
        }
        let Some(longest) = found.iter().map(|(_, taken)| taken.len()).max() else {
            word.drop_repeats(&mut cover);
            done.push(cover);
            continue;
        };
        let best: Vec<_> = found
            .iter()
            .filter(|(_, taken)| taken.len() == longest)
            .collect();
        if best.len() > MAX_COVER_STEPS {
            return fallback();
        }
        for (entry, taken) in best.iter().rev().map(|b| (b.0, &b.1)) {
            let spans = cover.spans_both_sides || word.sides(taken);
            let mut covered = cover.covered.clone();
            for &i in taken {
                insert_new(&mut covered, i);
            }
            let has_tie = best
                .iter()
                .any(|(other, its)| *other != entry && its == taken);
            let tie = cover.tie || has_tie;
            let key = (entry, covered.clone(), tie, spans);
            if seen.len() >= MAX_COVER_STEPS && !seen.contains(&key) {
                return fallback();
            }
            if !insert_new(&mut seen, key) {
                continue;
            }
            let mut tie_entries = cover.tie_entries.clone();
            if has_tie {
                for (other, its) in &best {
                    if *other != entry && its == taken {
                        insert_new(&mut tie_entries, (*other).to_string());
                    }
                }
                insert_new(&mut tie_entries, entry.to_string());
            }
            open.push(Cover {
                entry: Some(entry),
                covered,
                dropped: Vec::new(),
                tie,
                tie_entries,
                spans_both_sides: spans,
            });
        }
    }
    done
}
