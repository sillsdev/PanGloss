//! Template chains for an Unordered stratum (#1083, design-1083 r2).
//!
//! The pooled zone accepts any affix of any template in any order and any number of times. HC
//! applies a template as one atomic pass: its slots in ascending order, one rule per slot, then
//! non-template rules, then at most another pass (`SynthesisStratumRule.cs:104-139`). A stratum's
//! derivation is `rules* pass? (rules+ pass?)*`, and passes number at most `K`:
//!
//! - no partial affix rule in the grammar: `K = 1 + min(A, N_nf)`;
//! - otherwise `K = 1 + A`;
//!
//! where `A` is the sum of the applications of every rule of `stratum.mrules` (clitic, realizational
//! and compounding rules included) and `N_nf` the same sum over the rules of the non-final templates.
//!
//! Layers: `Pool0 (H Z)*`, one pure pool zone for the rules before the first pass, then `K + a_s`
//! pass zones with an interior (`H`) layer between neighbours when `a_s > 0`. A pass zone holds the
//! pool as outer loops and, per template, an ordered slot chain on each side of the identity that
//! shares one identity state per template, so a pass keeps one template. The first `K - 1` pass zones
//! hold only the non-final templates when no partial affix rule exists; every zone from index `K` on
//! holds every template. A stratum whose chained templates have an interior slot rule, or whose
//! bound or build passes a cap, falls back to the pooled shape and is counted.

use std::collections::BTreeSet;
use std::sync::Arc;

use pg_cascade::{BuildMeter, BuildRefused, Input, NfaBuilder, NfaLayer, Output, Tag, TokenSet};
use pg_grammar::model::{Grammar, MRuleId, MorphRuleDef, StratumDef};

use super::build::{over_layer_limit, rule_alts, rule_bound, rule_h, rule_interior};
use super::lex::NonHeadSets;
use super::recipe::RecipeCtx;
use super::refusal::BuildError;
use super::schedule::build_h;
use super::zone::{emit, is_null, nh_block, Alt, Skel, TrieCache, ZoneBuilt};

/// The most pass zones one stratum may hold before it falls back to the pooled shape.
pub const PASS_CAP: usize = 6;

/// The most skeleton arcs one pass zone is estimated to need before the stratum falls back.
const ARC_ESTIMATE_CAP: usize = 6_000_000;

pub const FALLBACK_K_CAP: &str = "k-cap";
pub const FALLBACK_LAYER_CAP: &str = "layer-cap";
pub const FALLBACK_INTERIOR_SLOT: &str = "interior-slot";
pub const FALLBACK_BUILD_CAP: &str = "build-cap";

/// What one stratum with templates came to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChainStatus {
    /// Chained: `passes` is `K`, `zones` and `interior` count the layers pushed.
    Chained {
        passes: usize,
        zones: usize,
        interior: usize,
    },
    /// The pooled shape, for the named reason; `passes` is `K` when it was computed.
    Fallback {
        reason: &'static str,
        passes: Option<usize>,
    },
    /// Every template of the stratum is unreachable: only the stratum's own rules are pooled.
    NoTemplate,
}

#[derive(Clone, Debug)]
pub struct ChainStratum {
    pub stratum: usize,
    pub status: ChainStatus,
}

/// Everything the build needs to keep from a chained stratum.
pub(super) struct Built {
    /// Layers in order, with their names.
    pub layers: Vec<(String, NfaLayer)>,
    pub emitted: BTreeSet<MRuleId>,
    pub zone_allomorphs: BTreeSet<(MRuleId, usize)>,
    pub h_allomorphs: BTreeSet<(MRuleId, usize)>,
    pub h_layers: usize,
    /// `(stratum, A_s from the grammar, A_s from the layer)` when the stratum has interior rules.
    pub a_s: Option<(usize, u32, u32)>,
    pub status: ChainStatus,
}

pub(super) enum Outcome {
    Built(Box<Built>),
    Fallback(ChainStatus),
}

pub(super) struct Env<'a> {
    pub g: &'a Grammar,
    pub si: usize,
    pub stratum: &'a StratumDef,
    pub units: &'a Arc<[u32]>,
    pub nh_sets: &'a NonHeadSets,
    pub ctx: &'a RecipeCtx<'a>,
    pub universe: u32,
    pub boundaries: &'a [u32],
    /// Layers already pushed.
    pub layers_now: usize,
    /// Layers every later part of the build may still need (later strata, phonology, `Repr`).
    pub reserve: usize,
    /// Per template: false when no root can ever open it.
    pub open: &'a [bool],
    pub pass_cap: usize,
}

/// One template as slots of alternatives.
struct Chain {
    slots: Vec<Vec<Alt>>,
    non_final: bool,
}

fn put_pre(
    sk: &mut Skel,
    from: usize,
    to: usize,
    a: &Alt,
    boundaries: &[u32],
    cache: &mut TrieCache,
) -> Result<(), BuildRefused> {
    let tag = Tag::rule(a.rule.0);
    if is_null(a) {
        sk.arc(from, Input::Eps, Output::Eps, to, &[tag]);
    }
    if !a.pre.is_empty() {
        sk.path(from, to, &a.pre, tag);
    }
    if let Some((r, units)) = &a.redup {
        if !r.pre.is_empty() {
            sk.block(from, to, &r.pre, tag, units, boundaries);
        }
    }
    if let Some(nh) = a.nonhead.as_ref().filter(|n| n.prefix) {
        nh_block(sk, from, to, nh, tag, cache)?;
    }
    Ok(())
}

fn put_suf(
    sk: &mut Skel,
    from: usize,
    to: usize,
    a: &Alt,
    boundaries: &[u32],
    cache: &mut TrieCache,
) -> Result<(), BuildRefused> {
    let tag = Tag::rule(a.rule.0);
    if !a.suf.is_empty() {
        sk.path(from, to, &a.suf, tag);
    }
    if let Some((r, units)) = &a.redup {
        if !r.suf.is_empty() {
            sk.block(from, to, &r.suf, tag, units, boundaries);
        }
    }
    if let Some(nh) = a.nonhead.as_ref().filter(|n| !n.prefix) {
        nh_block(sk, from, to, nh, tag, cache)?;
    }
    Ok(())
}

fn identity(sk: &mut Skel, all: u32, bset: Option<u32>, is_final: bool) -> usize {
    let s = sk.state(is_final);
    sk.arc(s, Input::Class(all), Output::Same, s, &[]);
    if let Some(bs) = bset {
        sk.arc(s, Input::Class(bs), Output::Eps, s, &[]);
    }
    s
}

/// One pass zone: the pool as outer loops, the empty pass, and one chain pair per template of `chains`.
fn build_pass_zone(
    name: &str,
    universe: u32,
    boundaries: &[u32],
    pool: &[Alt],
    chains: &[&Chain],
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
    let mut cache = TrieCache::new();
    let mut placed = BTreeSet::new();
    let start = sk.state(false);
    let end = sk.state(true);
    for a in pool {
        placed.insert((a.rule, a.allomorph));
        put_pre(&mut sk, start, start, a, boundaries, &mut cache)?;
        put_suf(&mut sk, end, end, a, boundaries, &mut cache)?;
    }
    // The empty pass: the pool's identity.
    let empty = identity(&mut sk, all, bset, false);
    sk.eps.push((start, empty));
    sk.eps.push((empty, end));
    for chain in chains {
        let n = chain.slots.len();
        for a in chain.slots.iter().flatten() {
            placed.insert((a.rule, a.allomorph));
        }
        let ident = identity(&mut sk, all, bset, false);
        // Prefix half: slots in descending order, outermost first, every slot optional.
        let mut cur = sk.state(false);
        sk.eps.push((start, cur));
        for k in (0..n).rev() {
            let next = sk.state(false);
            sk.eps.push((cur, next));
            for a in &chain.slots[k] {
                put_pre(&mut sk, cur, next, a, boundaries, &mut cache)?;
            }
            cur = next;
        }
        sk.eps.push((cur, ident));
        // Suffix half: slots in ascending order, innermost first.
        let mut cur = sk.state(false);
        sk.eps.push((ident, cur));
        for k in 0..n {
            let next = sk.state(false);
            sk.eps.push((cur, next));
            for a in &chain.slots[k] {
                put_suf(&mut sk, cur, next, a, boundaries, &mut cache)?;
            }
            cur = next;
        }
        sk.eps.push((cur, end));
    }
    emit(sk, start, &mut b)?;
    Ok(ZoneBuilt {
        layer: b.finish(),
        placed,
    })
}

fn is_partial_affix(g: &Grammar) -> bool {
    g.mrules
        .iter()
        .any(|r| matches!(r, MorphRuleDef::AffixProcess(a) if a.is_partial()))
}

fn arcs_of(chain: &Chain) -> usize {
    chain.slots.iter().map(Vec::len).sum()
}

/// Builds the chained layers of a stratum, or names why the pooled shape is used instead. Nothing is pushed: the caller takes the layers on `Built`, so a fallback leaves the build as it was. The meter is restored on a fallback.
pub(super) fn build_chain_stratum(
    env: &Env,
    meter: &mut BuildMeter,
) -> Result<Outcome, BuildError> {
    let g = env.g;
    let stratum = env.stratum;
    let fallback = |reason: &'static str, passes: Option<usize>| {
        Ok(Outcome::Fallback(ChainStatus::Fallback { reason, passes }))
    };
    let open: Vec<usize> = stratum
        .templates
        .iter()
        .map(|t| t.0 as usize)
        .filter(|&t| env.open[t])
        .collect();
    if open.is_empty() {
        return Ok(Outcome::Fallback(ChainStatus::NoTemplate));
    }
    for &t in &open {
        for slot in &g.templates[t].slots {
            for &id in &slot.rules {
                if rule_interior(g, id)? {
                    return fallback(FALLBACK_INTERIOR_SLOT, None);
                }
            }
        }
    }
    // The bound on passes.
    let mut a_rules = 0u32;
    for &id in &stratum.mrules {
        a_rules = a_rules.saturating_add(rule_bound(g, id)?);
    }
    let mut nf_rules: BTreeSet<MRuleId> = BTreeSet::new();
    for &t in &open {
        if !g.templates[t].is_final {
            for slot in &g.templates[t].slots {
                nf_rules.extend(slot.rules.iter().copied());
            }
        }
    }
    let mut n_nf = 0u32;
    for &id in &nf_rules {
        n_nf = n_nf.saturating_add(rule_bound(g, id)?);
    }
    let partial = is_partial_affix(g);
    let extra = if partial { a_rules } else { a_rules.min(n_nf) };
    let k = 1 + extra as usize;
    if k > env.pass_cap {
        return fallback(FALLBACK_K_CAP, Some(k));
    }
    let mut interior: Vec<MRuleId> = Vec::new();
    for &id in &stratum.mrules {
        if rule_interior(g, id)? && !interior.contains(&id) {
            interior.push(id);
        }
    }
    let mut a_s = 0u32;
    for &id in &interior {
        a_s += rule_bound(g, id)?;
    }
    let passes = k + a_s as usize;
    let interior_layers = if a_s > 0 { passes } else { 0 };
    let total = passes + 1 + interior_layers;
    if over_layer_limit(env.layers_now + total + env.reserve) {
        return fallback(FALLBACK_LAYER_CAP, Some(k));
    }
    // Alternatives.
    let mut pool: Vec<Alt> = Vec::new();
    for &id in &stratum.mrules {
        pool.extend(rule_alts(g, id, env.units, env.nh_sets)?.0);
    }
    let mut chains: Vec<Chain> = Vec::new();
    for &t in &open {
        let mut slots = Vec::new();
        for slot in &g.templates[t].slots {
            let mut alts = Vec::new();
            for &id in &slot.rules {
                alts.extend(rule_alts(g, id, env.units, env.nh_sets)?.0);
            }
            slots.push(alts);
        }
        chains.push(Chain {
            slots,
            non_final: !g.templates[t].is_final,
        });
    }
    let estimate: usize = chains
        .iter()
        .map(|c| (c.slots.len() + 1).saturating_mul(arcs_of(c).saturating_add(pool.len())))
        .sum();
    if estimate > ARC_ESTIMATE_CAP {
        return fallback(FALLBACK_BUILD_CAP, Some(k));
    }
    let saved = meter.clone();
    let zone_of = |j: usize| -> Vec<&Chain> {
        // `j` is the 1-based index of the pass zone.
        if partial || j >= k {
            chains.iter().collect()
        } else {
            chains.iter().filter(|c| c.non_final).collect()
        }
    };
    let name = |n: usize| format!("Zone {}.{n}", env.si);
    let mut zones: Vec<NfaLayer> = Vec::new();
    let mut zone_allomorphs = BTreeSet::new();
    let mut emitted = BTreeSet::new();
    let build_all = |meter: &mut BuildMeter,
                     zones: &mut Vec<NfaLayer>,
                     zone_allomorphs: &mut BTreeSet<(MRuleId, usize)>,
                     emitted: &mut BTreeSet<MRuleId>|
     -> Result<bool, BuildRefused> {
        let mut built: Vec<(Vec<usize>, NfaLayer)> = Vec::new();
        for n in 0..=passes {
            // Zone 0 is the pool alone; the others are pass zones.
            let members: Vec<usize> = if n == 0 {
                Vec::new()
            } else {
                zone_of(n)
                    .iter()
                    .map(|c| *c as *const Chain as usize)
                    .collect()
            };
            if let Some((_, layer)) = built.iter().find(|(m, _)| *m == members) {
                zones.push(layer.clone());
                continue;
            }
            let selected: Vec<&Chain> = if n == 0 { Vec::new() } else { zone_of(n) };
            let z = build_pass_zone(
                &name(n),
                env.universe,
                env.boundaries,
                &pool,
                &selected,
                meter,
            )?;
            if !z.layer.identity_test(meter)? {
                return Ok(false);
            }
            emitted.extend(super::build::rule_tags(&z.layer));
            zone_allomorphs.extend(z.placed.iter().copied());
            zones.push(z.layer.clone());
            built.push((members, z.layer));
        }
        Ok(true)
    };
    match build_all(meter, &mut zones, &mut zone_allomorphs, &mut emitted) {
        Ok(true) => {}
        Ok(false) => {
            *meter = saved;
            return Err(BuildError::Accounting(format!(
                "pass zone of stratum {} does not contain the identity from its start state",
                env.si
            )));
        }
        Err(_) => {
            *meter = saved;
            return fallback(FALLBACK_BUILD_CAP, Some(k));
        }
    }
    let mut layers: Vec<(String, NfaLayer)> = Vec::new();
    let mut h_allomorphs = BTreeSet::new();
    let mut a_s_record = None;
    let mut h_layers = 0;
    let mut h_layer: Option<NfaLayer> = None;
    if a_s > 0 {
        let mut hrules = Vec::new();
        for &id in &interior {
            hrules.push(rule_h(env.ctx, g, id, true)?);
        }
        let h = match build_h(
            &format!("H {}", env.si),
            env.universe,
            env.boundaries,
            &hrules,
            meter,
        ) {
            Ok(h) => h,
            Err(_) => {
                *meter = saved;
                return fallback(FALLBACK_BUILD_CAP, Some(k));
            }
        };
        let mut from_layer = 0u32;
        for &id in &h.members {
            from_layer += rule_bound(g, id)?;
        }
        a_s_record = Some((env.si, a_s, from_layer));
        if from_layer != a_s {
            return Err(BuildError::Accounting(format!(
                "stratum {}: A_s is {a_s} from the grammar but {from_layer} from the interior layer",
                env.si
            )));
        }
        emitted.extend(super::build::rule_tags(&h.layer));
        h_allomorphs.extend(h.placed.iter().copied());
        h_layer = Some(h.layer);
    }
    for (n, z) in zones.into_iter().enumerate() {
        if n > 0 {
            if let Some(h) = &h_layer {
                h_layers += 1;
                layers.push((format!("H {} copy {}", env.si, n - 1), h.clone()));
            }
        }
        layers.push((name(n), z));
    }
    Ok(Outcome::Built(Box::new(Built {
        layers,
        emitted,
        zone_allomorphs,
        h_allomorphs,
        h_layers,
        a_s: a_s_record,
        status: ChainStatus::Chained {
            passes: k,
            zones: passes + 1,
            interior: interior_layers,
        },
    })))
}
