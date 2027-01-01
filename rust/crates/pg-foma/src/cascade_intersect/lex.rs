//! `Lex`: a trie over the token strings of every root allomorph (plan 2.2).
//!
//! Each entry ends in its own final epsilon arc tagged `root(entry)`; the trie arcs before it are
//! shared by every entry with that prefix, so the tag is never on a shared arc. An entry whose
//! allomorph has no segment token is just that arc from the start state. All allomorphs of all
//! entries of every stratum are in this one layer: a root of a later stratum reaches its stratum's
//! zone through the earlier zones by identity (every zone contains the identity from its start).
//! The token string is the shape synthesis seeds: the greedy segmentation of the text. A text that
//! does not segment (a root with a class node) is refused before this layer is built. A lexical-pattern
//! allomorph has no arc: HC never indexes it, so only guessing (an overlay of the screen) reads it.

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use pg_cascade::{BuildMeter, Input, NfaBuilder, NfaLayer, Output, Tag};
use pg_grammar::chardef::CharDefTable;
use pg_grammar::model::{CompoundingRuleDef, Grammar, MRuleId, MorphRuleDef, StratumId};

use super::refusal::BuildError;

/// The token string of a root allomorph's text, exactly as synthesis seeds it; `None` when the text
/// does not segment (a root with a class node, which the refusal function names).
pub fn root_tokens(table: &CharDefTable, text: &str) -> Option<Vec<u32>> {
    let shape = pg_grammar::segment::segment(table, text).ok()?;
    Some(shape.interior().map(|(_, _, cd, _)| cd).collect())
}

pub struct LexBuilt {
    pub layer: NfaLayer,
    /// `(entry, allomorph index)` of every root allomorph in the trie.
    pub allomorphs: BTreeSet<(u32, usize)>,
}

pub fn build_lex(
    g: &Grammar,
    universe: u32,
    meter: &mut BuildMeter,
) -> Result<LexBuilt, BuildError> {
    build_lex_of(g, universe, None, meter)
}

/// `Lex` holding only the entries `keep` marks (a compound-rule query's head roots, #832); the
/// accounting set then lists only what was built.
pub fn build_lex_of(
    g: &Grammar,
    universe: u32,
    keep: Option<&[bool]>,
    meter: &mut BuildMeter,
) -> Result<LexBuilt, BuildError> {
    let mut b = NfaBuilder::new("Lex", universe, meter);
    let start = b.add_state(false)?;
    b.set_start(start);
    let end = b.add_state(true)?;
    let mut children: HashMap<(u32, u32), u32> = HashMap::new();
    let mut allomorphs = BTreeSet::new();
    for (ei, entry) in g.entries.iter().enumerate() {
        if keep.is_some_and(|k| !k[ei]) {
            continue;
        }
        let stratum = g.morphemes[entry.morpheme.0 as usize].stratum;
        let table = &g.char_tables[g.strata[stratum.0 as usize].table.0 as usize];
        for (ai, allo) in entry.allomorphs.iter().enumerate() {
            if allo.is_pattern {
                allomorphs.insert((ei as u32, ai));
                continue;
            }
            let mut at = start;
            let Some(tokens) = root_tokens(table, &allo.shape.text) else {
                return Err(BuildError::Accounting(format!(
                    "root allomorph {ai} of entry {ei} does not segment"
                )));
            };
            for t in tokens {
                at = match children.get(&(at, t)) {
                    Some(&next) => next,
                    None => {
                        let next = b.add_state(false)?;
                        b.add_arc(at, Input::Eps, Output::Tok(t), next, &[], 0, 0)?;
                        children.insert((at, t), next);
                        next
                    }
                };
            }
            b.add_arc(
                at,
                Input::Eps,
                Output::Eps,
                end,
                &[Tag::root(ei as u32)],
                0,
                0,
            )?;
            allomorphs.insert((ei as u32, ai));
        }
    }
    Ok(LexBuilt {
        layer: b.finish(),
        allomorphs,
    })
}

/// Every `(entry, token string)` of every root allomorph, each pair once: what a compounding
/// non-head can be (plan 2.4.6). An allomorph that does not segment is left out here; the
/// refusal function names it and `build_lex` fails on it.
pub fn non_head_lexicon(g: &Grammar) -> Vec<(u32, Vec<u32>)> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for (ei, entry) in g.entries.iter().enumerate() {
        let stratum = g.morphemes[entry.morpheme.0 as usize].stratum;
        let table = &g.char_tables[g.strata[stratum.0 as usize].table.0 as usize];
        for allo in entry.allomorphs.iter().filter(|a| !a.is_pattern) {
            if let Some(tokens) = root_tokens(table, &allo.shape.text) {
                if seen.insert((ei as u32, tokens.clone())) {
                    out.push((ei as u32, tokens));
                }
            }
        }
    }
    out
}

/// A compounding rule's non-head candidate key: `(stratum index, compounding rule id)`.
pub type NonHeadKey = (usize, MRuleId);

/// A compounding rule's non-head candidates per stratum, shared when the candidate sets match.
pub type NonHeadSets = HashMap<NonHeadKey, Arc<Vec<(u32, Vec<u32>)>>>;

type Interned = HashMap<Vec<usize>, Arc<Vec<(u32, Vec<u32>)>>>;

/// Admits a non-head entry by stratum (`<=` for div 149) and required features (backward closure when flagged); MPR stays wide.
fn non_head_admits(
    g: &Grammar,
    rule: &CompoundingRuleDef,
    stratum: usize,
    owners: &[Vec<usize>],
    ei: usize,
    closure: Option<&[pg_featstruct::FeatureStruct]>,
) -> bool {
    let entry = &g.entries[ei];
    let own = g.morphemes[entry.morpheme.0 as usize].stratum.0 as usize;
    #[cfg(test)]
    let own_eq = affixed_fault(AffixedFault::OwnStratumEq);
    #[cfg(not(test))]
    let own_eq = false;
    let stratum_ok = if own_eq {
        own == stratum || owners[ei].contains(&stratum)
    } else {
        own <= stratum || owners[ei].iter().any(|&o| o <= stratum)
    };
    if !stratum_ok {
        return false;
    }
    let entry_fs = g.fs_interner.get(entry.syn_fs);
    if rule.inflect_before_compounding || rule.derive_before_compounding {
        #[cfg(test)]
        let bare_fs = affixed_fault(AffixedFault::BareSynFsFilter);
        #[cfg(not(test))]
        let bare_fs = false;
        if bare_fs {
            return pg_featstruct::is_unifiable(
                g.fs_interner.get(rule.non_head_required_syn_fs),
                entry_fs,
            );
        }
        return closure.is_none_or(|states| {
            states
                .iter()
                .any(|syn| pg_featstruct::is_unifiable(syn, entry_fs))
        });
    }
    pg_featstruct::is_unifiable(g.fs_interner.get(rule.non_head_required_syn_fs), entry_fs)
}

#[cfg(test)]
use super::zone::{affixed_fault, AffixedFault};

/// Every stratum holding `id` in its rules or template slots, since HC keeps one of them as `CompoundingRule.Stratum`.
pub(super) fn strata_listing(g: &Grammar, id: MRuleId) -> Vec<usize> {
    g.strata
        .iter()
        .enumerate()
        .filter(|(_, s)| {
            s.mrules.contains(&id)
                || s.templates.iter().any(|&t| {
                    g.templates[t.0 as usize]
                        .slots
                        .iter()
                        .any(|slot| slot.rules.contains(&id))
                })
        })
        .map(|(i, _)| i)
        .collect()
}

/// Each compounding rule's non-head candidates per listing stratum: the entries of `lexicon` HC
/// would accept as its non-head.
pub fn non_head_sets(g: &Grammar, lexicon: &[(u32, Vec<u32>)]) -> NonHeadSets {
    let mut interned = Interned::new();
    let mut out = NonHeadSets::new();
    // A stratum's `entries` list builds `pg-parse`'s trie and the morpheme's stratum builds Lex; either admits.
    let mut owners: Vec<Vec<usize>> = vec![Vec::new(); g.entries.len()];
    for (si, s) in g.strata.iter().enumerate() {
        for e in &s.entries {
            owners[e.0 as usize].push(si);
        }
    }
    for (ri, r) in g.mrules.iter().enumerate() {
        let MorphRuleDef::Compounding(rule) = r else {
            continue;
        };
        let id = MRuleId(ri as u32);
        let flagged = rule.inflect_before_compounding || rule.derive_before_compounding;
        for si in strata_listing(g, id) {
            let closure = flagged
                .then(|| {
                    pg_rules::morph::affixed_non_head::non_head_syn_closure(
                        g,
                        rule,
                        StratumId(si as u8),
                    )
                })
                .flatten();
            let kept: Vec<usize> = (0..lexicon.len())
                .filter(|&k| {
                    non_head_admits(
                        g,
                        rule,
                        si,
                        &owners,
                        lexicon[k].0 as usize,
                        closure.as_deref(),
                    )
                })
                .collect();
            let set = interned.entry(kept).or_insert_with_key(|kept| {
                Arc::new(kept.iter().map(|&k| lexicon[k].clone()).collect())
            });
            out.insert((si, id), Arc::clone(set));
        }
    }
    out
}
