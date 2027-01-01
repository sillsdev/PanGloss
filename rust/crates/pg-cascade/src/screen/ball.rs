//! The edit ball: every spelling within `k` unit-level edits of a word, as a finite automaton on the surface tape.

use rustc_hash::FxHashMap;

use crate::layer::Token;

/// Why [`Ball::strings_stoppable`] did not return every string.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StringsStop {
    /// More than `limit` strings or a string longer than `max_len` tokens.
    Capped,
    /// The caller's stop callback returned `true`.
    Stopped,
}

/// Bitmask controlling how often recursive survivor walks poll the caller's stop callback.
const WALK_POLL_MASK: u32 = 255;

/// A finite language on the surface tape in plain token arcs: a candidate ball, or the survivors of one.
pub struct Ball {
    pub(super) finals: Vec<bool>,
    /// Per state, `(token, to)`.
    pub(super) arcs: Vec<Vec<(Token, u32)>>,
}

impl Ball {
    pub fn states(&self) -> usize {
        self.finals.len()
    }

    /// The largest token on any arc, if there is one.
    pub(super) fn max_token(&self) -> Option<Token> {
        self.arcs.iter().flatten().map(|&(t, _)| t).max()
    }

    /// Every string in token order, or `None` past `limit` strings or `max_len` tokens.
    pub fn strings(&self, limit: usize, max_len: usize) -> Option<Vec<Vec<Token>>> {
        self.strings_stoppable(limit, max_len, &mut || false).ok()
    }

    /// Like [`Self::strings`], polling `stop` periodically and returning `Err(StringsStop::Stopped)` when it fires.
    pub fn strings_stoppable(
        &self,
        limit: usize,
        max_len: usize,
        stop: &mut dyn FnMut() -> bool,
    ) -> Result<Vec<Vec<Token>>, StringsStop> {
        let mut out = Vec::new();
        if self.finals.is_empty() {
            return Ok(out);
        }
        let mut cur = Vec::new();
        let mut visits = 0u32;
        self.walk(&[0], &mut cur, &mut out, limit, max_len, &mut visits, stop)?;
        Ok(out)
    }

    #[allow(clippy::too_many_arguments)]
    fn walk(
        &self,
        set: &[u32],
        cur: &mut Vec<Token>,
        out: &mut Vec<Vec<Token>>,
        limit: usize,
        max_len: usize,
        visits: &mut u32,
        stop: &mut dyn FnMut() -> bool,
    ) -> Result<(), StringsStop> {
        if (*visits & WALK_POLL_MASK) == 0 && stop() {
            return Err(StringsStop::Stopped);
        }
        *visits = visits.wrapping_add(1);
        if set.iter().any(|&s| self.finals[s as usize]) {
            if out.len() >= limit {
                return Err(StringsStop::Capped);
            }
            out.push(cur.clone());
        }
        if cur.len() >= max_len {
            return if set.iter().all(|&s| self.arcs[s as usize].is_empty()) {
                Ok(())
            } else {
                Err(StringsStop::Capped)
            };
        }
        let mut syms: Vec<u32> = set
            .iter()
            .flat_map(|&s| self.arcs[s as usize].iter().map(|&(x, _)| x))
            .collect();
        syms.sort_unstable();
        syms.dedup();
        for x in syms {
            let mut next: Vec<u32> = set
                .iter()
                .flat_map(|&s| {
                    self.arcs[s as usize]
                        .iter()
                        .filter(move |&&(y, _)| y == x)
                        .map(|&(_, t)| t)
                })
                .collect();
            next.sort_unstable();
            next.dedup();
            cur.push(x);
            let res = self.walk(&next, cur, out, limit, max_len, visits, stop);
            cur.pop();
            res?;
        }
        Ok(())
    }
}

/// Edit ball construction over units (a unit is a base letter and its marks, as a token string).
pub mod build {
    use super::*;

    struct UnitNfa {
        /// `arcs[s]` = `(unit index, to)`
        arcs: Vec<Vec<(u32, u32)>>,
        finals: Vec<bool>,
    }

    /// A test breaks one kind of edit so the comparison with the edit closure can go red.
    #[cfg(test)]
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub(crate) enum BallMutation {
        DropsInsert,
        DropsDelete,
        DropsSubstitute,
        DropsSwap,
        OneEditTooFew,
        OneEditTooMany,
    }

    #[cfg(test)]
    thread_local! {
        pub(crate) static MUTATION: std::cell::Cell<Option<BallMutation>> = const { std::cell::Cell::new(None) };
    }

    #[cfg(test)]
    fn mutated(m: BallMutation) -> bool {
        MUTATION.with(|c| c.get()) == Some(m)
    }

    /// One unit of a query word: either tape tokens in the screen alphabet, or an off-alphabet unit identified by ID.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum QueryUnit<'a> {
        Tokens(&'a [Token]),
        OffAlphabet(u32),
    }

    #[derive(Clone, Debug, PartialEq, Eq, Hash)]
    enum UnitKey {
        Tokens(Vec<Token>),
        OffAlphabet(u32),
    }

    /// Bytes the next edit round may build: its raw arcs before they are sorted and merged.
    fn round_bytes(n: &UnitNfa, alpha: usize) -> u64 {
        let arcs: u64 = n.arcs.iter().map(|r| r.len() as u64).sum();
        let swaps: u64 = n
            .arcs
            .iter()
            .flatten()
            .map(|&(_, t)| n.arcs[t as usize].len() as u64)
            .sum();
        let raw = 2 * arcs + n.arcs.len() as u64 * alpha as u64 + arcs * alpha as u64 + swaps;
        raw.saturating_mul(8)
    }

    /// Why [`edit_ball_stoppable`] did not return a ball.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum BuildStop {
        /// A round exceeded `max_bytes`.
        ByteCap,
        /// The caller's stop callback returned `true`.
        Stopped,
    }

    /// Bitmasks controlling how often ball construction loops poll the caller's stop callback.
    const BUILD_POLL_FINE: usize = 63;
    const BUILD_POLL_COARSE: usize = 255;

    /// The words within `k` edits of `word`, or `None` when a round would build more than `max_bytes`. `letter` says, for one unit, its same-letter class and whether it may replace a unit of its own class: a substitution of `u` by `v` is an edit when `v` differs from `u` and either may do so or their classes differ.
    pub fn edit_ball(
        word: &[Vec<Token>],
        alphabet: &[Vec<Token>],
        k: u8,
        max_bytes: u64,
        letter: &dyn Fn(&[Token]) -> (u32, bool),
    ) -> Option<Ball> {
        edit_ball_stoppable(word, alphabet, k, max_bytes, letter, &mut || false).ok()
    }

    /// Like [`edit_ball`], polling `stop` periodically and returning `Err(BuildStop::Stopped)` when it fires.
    pub fn edit_ball_stoppable(
        word: &[Vec<Token>],
        alphabet: &[Vec<Token>],
        k: u8,
        max_bytes: u64,
        letter: &dyn Fn(&[Token]) -> (u32, bool),
        stop: &mut dyn FnMut() -> bool,
    ) -> Result<Ball, BuildStop> {
        let query: Vec<QueryUnit<'_>> = word
            .iter()
            .map(|u| QueryUnit::Tokens(u.as_slice()))
            .collect();
        let query_letter = |u: QueryUnit<'_>| match u {
            QueryUnit::Tokens(toks) => letter(toks),
            QueryUnit::OffAlphabet(_) => unreachable!("edit_ball_stoppable passes only tokens"),
        };
        edit_ball_query_stoppable(&query, alphabet, k, max_bytes, &query_letter, stop)
    }

    /// Like [`edit_ball_stoppable`], accepting off-alphabet query units that can only be deleted, substituted, or swapped away.
    pub fn edit_ball_query_stoppable(
        word: &[QueryUnit<'_>],
        alphabet: &[Vec<Token>],
        k: u8,
        max_bytes: u64,
        letter: &dyn Fn(QueryUnit<'_>) -> (u32, bool),
        stop: &mut dyn FnMut() -> bool,
    ) -> Result<Ball, BuildStop> {
        let mut table: Vec<UnitKey> = Vec::new();
        let mut index: FxHashMap<UnitKey, u32> = FxHashMap::default();
        let mut id_of = |u: UnitKey, table: &mut Vec<UnitKey>| -> u32 {
            *index.entry(u.clone()).or_insert_with(|| {
                table.push(u);
                table.len() as u32 - 1
            })
        };
        let alpha: Vec<u32> = alphabet
            .iter()
            .map(|u| id_of(UnitKey::Tokens(u.clone()), &mut table))
            .collect();
        let mut nfa = UnitNfa {
            arcs: Vec::new(),
            finals: Vec::new(),
        };
        for (i, &u) in word.iter().enumerate() {
            let key = match u {
                QueryUnit::Tokens(toks) => UnitKey::Tokens(toks.to_vec()),
                QueryUnit::OffAlphabet(id) => UnitKey::OffAlphabet(id),
            };
            let id = id_of(key, &mut table);
            nfa.arcs.push(vec![(id, i as u32 + 1)]);
            nfa.finals.push(false);
        }
        nfa.arcs.push(Vec::new());
        nfa.finals.push(true);
        #[cfg(test)]
        let k = if mutated(BallMutation::OneEditTooFew) {
            k.saturating_sub(1)
        } else if mutated(BallMutation::OneEditTooMany) {
            k + 1
        } else {
            k
        };
        let letters: Vec<(u32, bool)> = table
            .iter()
            .map(|u| match u {
                UnitKey::Tokens(toks) => letter(QueryUnit::Tokens(toks)),
                UnitKey::OffAlphabet(id) => letter(QueryUnit::OffAlphabet(*id)),
            })
            .collect();
        for _ in 0..k {
            if stop() {
                return Err(BuildStop::Stopped);
            }
            if round_bytes(&nfa, alpha.len()) > max_bytes {
                return Err(BuildStop::ByteCap);
            }
            nfa = edit1(&nfa, &alpha, &table, &letters, stop)?;
        }
        let ball = expand(&nfa, &table, stop)?;
        let arcs: u64 = ball.arcs.iter().map(|r| r.len() as u64).sum();
        if arcs * 8 + ball.finals.len() as u64 * 32 <= max_bytes {
            Ok(ball)
        } else {
            Err(BuildStop::ByteCap)
        }
    }

    fn edit1(
        n: &UnitNfa,
        alpha: &[u32],
        table: &[UnitKey],
        letters: &[(u32, bool)],
        stop: &mut dyn FnMut() -> bool,
    ) -> Result<UnitNfa, BuildStop> {
        let ns = n.arcs.len();
        let id = |s: usize, c: usize| (s * 2 + c) as u32;
        let mut arcs: Vec<Vec<(u32, u32)>> = vec![Vec::new(); ns * 2];
        let mut finals: Vec<bool> = (0..ns * 2).map(|i| n.finals[i / 2]).collect();
        let mut eps1: Vec<Vec<u32>> = vec![Vec::new(); ns * 2];
        let mut mid: FxHashMap<(u32, u32), u32> = FxHashMap::default();
        for s in 0..ns {
            if (s & BUILD_POLL_FINE) == 0 && stop() {
                return Err(BuildStop::Stopped);
            }
            for c in 0..2 {
                for &(u, t) in &n.arcs[s] {
                    arcs[id(s, c) as usize].push((u, id(t as usize, c)));
                }
            }
            #[cfg(test)]
            let inserts = !mutated(BallMutation::DropsInsert);
            #[cfg(not(test))]
            let inserts = true;
            for &v in alpha.iter().filter(|_| inserts) {
                arcs[id(s, 0) as usize].push((v, id(s, 1)));
            }
            for &(u, t) in &n.arcs[s] {
                #[cfg(test)]
                let (deletes, substitutes, swaps) = (
                    !mutated(BallMutation::DropsDelete),
                    !mutated(BallMutation::DropsSubstitute),
                    !mutated(BallMutation::DropsSwap),
                );
                #[cfg(not(test))]
                let (deletes, substitutes, swaps) = (true, true, true);
                if deletes {
                    eps1[id(s, 0) as usize].push(id(t as usize, 1));
                }
                for &v in alpha {
                    if substitutes
                        && pg_grammar::letter_edit::may_replace(
                            v == u,
                            letters[v as usize].1,
                            letters[v as usize].0 == letters[u as usize].0,
                        )
                    {
                        arcs[id(s, 0) as usize].push((v, id(t as usize, 1)));
                    }
                }
                for &(u2, t2) in &n.arcs[t as usize] {
                    if swaps && table[u as usize] != table[u2 as usize] {
                        let key = (u, t2);
                        let m = *mid.entry(key).or_insert_with(|| {
                            arcs.push(vec![(u, id(t2 as usize, 1))]);
                            finals.push(false);
                            eps1.push(Vec::new());
                            arcs.len() as u32 - 1
                        });
                        arcs[id(s, 0) as usize].push((u2, m));
                    }
                }
            }
        }
        for s in 0..ns * 2 {
            if (s & BUILD_POLL_FINE) == 0 && stop() {
                return Err(BuildStop::Stopped);
            }
            let es = eps1[s].clone();
            for e in es {
                let add = arcs[e as usize].clone();
                arcs[s].extend(add);
                if finals[e as usize] {
                    finals[s] = true;
                }
            }
        }
        for (i, row) in arcs.iter_mut().enumerate() {
            if (i & BUILD_POLL_COARSE) == 0 && stop() {
                return Err(BuildStop::Stopped);
            }
            row.sort_unstable();
            row.dedup();
        }
        Ok(UnitNfa { arcs, finals })
    }

    fn expand(
        n: &UnitNfa,
        table: &[UnitKey],
        stop: &mut dyn FnMut() -> bool,
    ) -> Result<Ball, BuildStop> {
        let mut arcs: Vec<Vec<(u32, u32)>> = vec![Vec::new(); n.arcs.len()];
        let mut finals = n.finals.clone();
        for s in 0..n.arcs.len() {
            if (s & BUILD_POLL_COARSE) == 0 && stop() {
                return Err(BuildStop::Stopped);
            }
            for &(u, t) in &n.arcs[s] {
                let UnitKey::Tokens(toks) = &table[u as usize] else {
                    continue;
                };
                let mut from = s as u32;
                for (i, &tok) in toks.iter().enumerate() {
                    let to = if i + 1 == toks.len() {
                        t
                    } else {
                        arcs.push(Vec::new());
                        finals.push(false);
                        arcs.len() as u32 - 1
                    };
                    arcs[from as usize].push((tok, to));
                    from = to;
                }
            }
        }
        Ok(Ball { finals, arcs })
    }
}
