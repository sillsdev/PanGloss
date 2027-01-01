//! The template stage's pass zone for an Unordered stratum with suffix-only slots; the design is `docs/design/screen-template-stage.md`.

use std::collections::BTreeSet;

use pg_cascade::{BuildMeter, BuildRefused, Input, NfaBuilder, Output, Tag, TokenSet};

use super::{emit, is_null, nh_block, Alt, Position, Skel, TrieCache, ZoneBuilt};

/// One template as a pass: its slots in order.
#[derive(Clone, Debug)]
pub struct PassTemplate {
    pub slots: Vec<PassSlot>,
}

/// One slot of a pass: the suffix alternatives of every rule of the slot.
#[derive(Clone, Debug)]
pub struct PassSlot {
    pub optional: bool,
    pub alts: Vec<Alt>,
}

/// The states tracked between passes: one per stem feature structure, or one when nothing is tracked.
#[derive(Clone, Debug)]
pub struct PassModel {
    pub states: usize,
    /// States a word may start in (any root).
    pub starts: Vec<usize>,
    /// Per pool position: the `(from, to)` state moves its alternatives make.
    pub pool_edges: Vec<Vec<(usize, usize)>>,
    /// Per template: the states it can open in, and the states a pass of it can end in.
    pub open: Vec<Vec<usize>>,
    pub exit: Vec<Vec<usize>>,
    /// Required slots are enforced: a non-empty pass may not skip a non-optional slot.
    pub required: bool,
}

impl PassModel {
    /// One state, every pool rule and every template always possible.
    pub fn flat(pool: usize, templates: usize, required: bool) -> Self {
        PassModel {
            states: 1,
            starts: vec![0],
            pool_edges: vec![vec![(0, 0)]; pool],
            open: vec![vec![0]; templates],
            exit: vec![vec![0]; templates],
            required,
        }
    }
}

/// A fault the mutation tests plant in the zone: each must turn a test red.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) enum PassFault {
    /// Two passes may follow each other with no pool token between them.
    NoSeparator,
    /// A slot may apply more than once in a pass.
    RepeatSlot,
    /// A pass takes its slots in any order (and any number of times).
    AnySlotOrder,
    /// A required slot may be skipped in a non-empty pass.
    SkipRequired,
    /// A pool prefix does not switch the suffix side to the plain pool.
    KeepPassesAfterPrefix,
    /// The model opens every template in every feature state.
    ModelOpensEverywhere,
    /// The model never lets a pass end in a state.
    ModelNoExit,
}

#[cfg(test)]
thread_local! {
    pub(crate) static FAULT: std::cell::Cell<Option<PassFault>> = const { std::cell::Cell::new(None) };
}

#[cfg(test)]
fn fault(f: PassFault) -> bool {
    FAULT.with(|c| c.get()) == Some(f)
}

#[cfg(not(test))]
fn fault(_: PassFault) -> bool {
    false
}

/// Suffix side `pool* (pass pool+)* pass?`; the prefix side and the identity are those of the pooled zone.
pub fn build_pass_zone(
    name: &str,
    universe: u32,
    boundaries: &[u32],
    pool: &[Position],
    templates: &[PassTemplate],
    model: &PassModel,
    meter: &mut BuildMeter,
) -> Result<ZoneBuilt, BuildRefused> {
    let mut b = NfaBuilder::new(name, universe, meter);
    let all = b.add_set(TokenSet::full(universe))?;
    let bset = if boundaries.is_empty() {
        None
    } else {
        Some(b.add_set(TokenSet::from_tokens(universe, boundaries))?)
    };
    let mut sk = Skel::default();
    let mut placed = BTreeSet::new();
    let mut cache = TrieCache::new();
    for a in pool.iter().flat_map(|p| &p.alts) {
        placed.insert((a.rule, a.allomorph));
    }
    for a in templates
        .iter()
        .flat_map(|t| &t.slots)
        .flat_map(|s| &s.alts)
    {
        placed.insert((a.rule, a.allomorph));
    }
    let start0 = sk.state(false);
    let has_pre = pool.iter().flat_map(|p| &p.alts).any(|a| {
        !a.pre.is_empty()
            || a.redup.as_ref().is_some_and(|(r, _)| !r.pre.is_empty())
            || a.nonhead.as_ref().is_some_and(|n| n.prefix)
    });
    let mk_ident = |sk: &mut Skel| {
        let ident = sk.state(true);
        sk.arc(ident, Input::Class(all), Output::Same, ident, &[]);
        if let Some(bs) = bset {
            sk.arc(ident, Input::Class(bs), Output::Eps, ident, &[]);
        }
        ident
    };
    let ident0 = mk_ident(&mut sk);
    sk.eps.push((start0, ident0));
    // Prefix side: as the pool, but a pool prefix leaves for the plain pooled suffix side.
    let after_prefix = if has_pre && !fault(PassFault::KeepPassesAfterPrefix) {
        let s1 = sk.state(false);
        let ident1 = mk_ident(&mut sk);
        sk.eps.push((s1, ident1));
        for a in pool.iter().flat_map(|p| &p.alts) {
            let tag = Tag::rule(a.rule.0);
            for (from, to) in [(start0, s1), (s1, s1)] {
                if !a.pre.is_empty() {
                    sk.path(from, to, &a.pre, tag);
                }
                if let Some((r, units)) = &a.redup {
                    if !r.pre.is_empty() {
                        sk.block(from, to, &r.pre, tag, units, boundaries);
                    }
                }
                if let Some(nh) = a.nonhead.as_ref().filter(|n| n.prefix) {
                    nh_block(
                        &mut sk,
                        from,
                        to,
                        nh,
                        tag,
                        boundaries,
                        &mut cache,
                        b.meter_mut(),
                    )?;
                }
            }
        }
        Some(ident1)
    } else {
        None
    };
    // Suffix side: S and R per tracked state.
    let s_st: Vec<usize> = (0..model.states).map(|_| sk.state(true)).collect();
    let r_st: Vec<usize> = (0..model.states).map(|_| sk.state(true)).collect();
    for &f in &model.starts {
        sk.eps.push((ident0, s_st[f]));
    }
    for (pi, p) in pool.iter().enumerate() {
        for &(f, g) in &model.pool_edges[pi] {
            for a in &p.alts {
                suffix_arcs(
                    &mut sk,
                    &mut cache,
                    s_st[f],
                    s_st[g],
                    a,
                    boundaries,
                    b.meter_mut(),
                )?;
                suffix_arcs(
                    &mut sk,
                    &mut cache,
                    r_st[f],
                    s_st[g],
                    a,
                    boundaries,
                    b.meter_mut(),
                )?;
            }
        }
    }
    for (ti, t) in templates.iter().enumerate() {
        let c0 = sk.state(false);
        for &f in &model.open[ti] {
            sk.eps.push((s_st[f], c0));
        }
        let slots: Vec<&PassSlot> = t.slots.iter().collect();
        let mut cur = c0;
        for slot in &slots {
            let next = sk.state(false);
            let skippable = !model.required || slot.optional || fault(PassFault::SkipRequired);
            if skippable {
                sk.eps.push((cur, next));
            }
            for a in &slot.alts {
                let tag = Tag::rule(a.rule.0);
                if is_null(a) {
                    sk.arc(cur, Input::Eps, Output::Eps, next, &[tag]);
                } else if !a.suf.is_empty() {
                    sk.path(cur, next, &a.suf, tag);
                }
                if fault(PassFault::RepeatSlot) && !a.suf.is_empty() {
                    sk.path(next, next, &a.suf, tag);
                }
                if fault(PassFault::AnySlotOrder) && !a.suf.is_empty() {
                    sk.path(c0, c0, &a.suf, tag);
                }
            }
            cur = next;
        }
        let after = if fault(PassFault::NoSeparator) {
            &s_st
        } else {
            &r_st
        };
        for &f in &model.exit[ti] {
            sk.eps.push((cur, after[f]));
        }
    }
    // After a pool prefix: any pool token and any slot allomorph, in any order and number.
    if let Some(ident1) = after_prefix {
        let suffix = sk.state(true);
        sk.eps.push((ident1, suffix));
        for a in pool.iter().flat_map(|p| &p.alts).chain(
            templates
                .iter()
                .flat_map(|t| &t.slots)
                .flat_map(|s| &s.alts),
        ) {
            suffix_arcs(
                &mut sk,
                &mut cache,
                suffix,
                suffix,
                a,
                boundaries,
                b.meter_mut(),
            )?;
        }
    }
    emit(sk, start0, &mut b)?;
    Ok(ZoneBuilt {
        layer: b.finish(),
        placed,
    })
}

/// The arcs of `a` on the suffix side, from `from` to `to`.
fn suffix_arcs(
    sk: &mut Skel,
    cache: &mut TrieCache,
    from: usize,
    to: usize,
    a: &Alt,
    boundaries: &[u32],
    meter: &mut BuildMeter,
) -> Result<(), BuildRefused> {
    let tag = Tag::rule(a.rule.0);
    if is_null(a) {
        sk.arc(from, Input::Eps, Output::Eps, to, &[tag]);
    }
    if !a.suf.is_empty() {
        sk.path(from, to, &a.suf, tag);
    }
    if let Some((r, units)) = &a.redup {
        if !r.suf.is_empty() {
            sk.block(from, to, &r.suf, tag, units, boundaries);
        }
    }
    if let Some(nh) = a.nonhead.as_ref().filter(|n| !n.prefix) {
        nh_block(sk, from, to, nh, tag, boundaries, cache, meter)?;
    }
    Ok(())
}

/// Most subsets the vacuity check explores before it gives up and calls the stage binding.
const VACUITY_SUBSET_CAP: usize = 20_000;

/// Whether the pass zone accepts every rule sequence the pooled zone does (universality of the rule-symbol automaton).
pub fn stage_is_vacuous(
    pool: &[Position],
    templates: &[PassTemplate],
    model: &PassModel,
    meter: &mut BuildMeter,
) -> Result<bool, BuildRefused> {
    let symbol_of = |a: &Alt| (is_null(a) || !a.suf.is_empty()).then_some(a.rule.0);
    let n = model.states;
    // States: S[f] = f, R[f] = n + f, then one chain node per template and slot boundary.
    let mut total = 2 * n;
    let mut moves: Vec<(usize, u32, usize)> = Vec::new();
    let mut eps: Vec<(usize, usize)> = Vec::new();
    let mut symbols = BTreeSet::new();
    for (pi, p) in pool.iter().enumerate() {
        for a in &p.alts {
            let Some(r) = symbol_of(a) else { continue };
            symbols.insert(r);
            for &(f, g) in &model.pool_edges[pi] {
                moves.push((f, r, g));
                moves.push((n + f, r, g));
            }
        }
    }
    for (ti, t) in templates.iter().enumerate() {
        let c0 = total;
        total += 1;
        for &f in &model.open[ti] {
            eps.push((f, c0));
        }
        let mut cur = c0;
        for slot in &t.slots {
            let next = total;
            total += 1;
            if !model.required || slot.optional {
                eps.push((cur, next));
            }
            for a in &slot.alts {
                if let Some(r) = symbol_of(a) {
                    symbols.insert(r);
                    moves.push((cur, r, next));
                }
            }
            cur = next;
        }
        for &f in &model.exit[ti] {
            eps.push((cur, n + f));
        }
    }
    let close = |mut set: BTreeSet<usize>| {
        let mut work: Vec<usize> = set.iter().copied().collect();
        while let Some(s) = work.pop() {
            for &(a, b) in &eps {
                if a == s && set.insert(b) {
                    work.push(b);
                }
            }
        }
        set
    };
    let accepting = |set: &BTreeSet<usize>| set.iter().any(|&s| s < 2 * n);
    let start = close(model.starts.iter().copied().collect());
    let mut seen = BTreeSet::from([start.clone()]);
    let mut work = vec![start];
    while let Some(set) = work.pop() {
        meter.charge_steps(1, "template-stage vacuity")?;
        if !accepting(&set) {
            return Ok(false);
        }
        for &r in &symbols {
            let next: BTreeSet<usize> = moves
                .iter()
                .filter(|(from, sym, _)| *sym == r && set.contains(from))
                .map(|&(_, _, to)| to)
                .collect();
            let next = close(next);
            if next.is_empty() {
                return Ok(false);
            }
            if seen.insert(next.clone()) {
                if seen.len() > VACUITY_SUBSET_CAP {
                    return Ok(false);
                }
                work.push(next);
            }
        }
    }
    Ok(true)
}
