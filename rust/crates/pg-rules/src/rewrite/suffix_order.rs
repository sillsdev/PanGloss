//! Which suffix can stand directly outside which, from what synthesis enforces: parts of speech, the order of a template's slots, no ordinary rule after a final template, and the order of the strata. It only ever allows too much.
use pg_featstruct::{FeatureValue, FsId};
use pg_grammar_model::model::{Grammar, MRuleId, MorphRuleDef, TemplateId};
use rustc_hash::FxHashSet as HashSet;

/// A set of small numbers.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub(super) struct Bits(Vec<u64>);

impl Bits {
    pub(super) fn of(n: usize) -> Bits {
        Bits(vec![0; n.div_ceil(64)])
    }

    pub(super) fn insert(&mut self, i: usize) {
        self.0[i / 64] |= 1 << (i % 64);
    }

    /// Adds the numbers of `other`, a set of the same size; whether any was new.
    pub(super) fn add(&mut self, other: &Bits) -> bool {
        let mut new = false;
        for (a, b) in self.0.iter_mut().zip(&other.0) {
            new |= *b & !*a != 0;
            *a |= b;
        }
        new
    }

    pub(super) fn meet(&self, other: &Bits) -> Bits {
        Bits(self.0.iter().zip(&other.0).map(|(a, b)| a & b).collect())
    }

    pub(super) fn is_empty(&self) -> bool {
        self.0.iter().all(|w| *w == 0)
    }

    pub(super) fn iter(&self) -> impl Iterator<Item = usize> + '_ {
        self.0.iter().enumerate().flat_map(|(i, word)| {
            let mut left = *word;
            std::iter::from_fn(move || {
                (left != 0).then(|| {
                    let bit = left.trailing_zeros() as usize;
                    left &= left - 1;
                    i * 64 + bit
                })
            })
        })
    }
}

/// Where a rule applies: on its own in a stratum, or in a slot of a template.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
enum Site {
    Rule {
        stratum: usize,
    },
    Slot {
        stratum: usize,
        template: TemplateId,
        slot: usize,
    },
}

/// One rule at one site; `suffix` and `bare` say whether an allomorph of it adds something behind the base, or nothing.
#[derive(Clone, Debug)]
pub(super) struct Use {
    pub(super) rule: MRuleId,
    site: Site,
    suffix: bool,
    bare: bool,
}

/// How far synthesis has got with a word that has the parts of speech `pos`.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
struct Reached {
    stratum: usize,
    at: At,
    pos: u64,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
enum At {
    Open,
    /// A final template is done, so no ordinary affix or compound can follow in this stratum.
    Closed,
    /// Inside a template, slots before this one done.
    Slot(TemplateId, usize),
}

const ANY: u64 = u64::MAX;
/// More uses than this and every suffix may follow every other.
const MAX_USES: usize = 4096;

fn pos(g: &Grammar, fs: FsId) -> Option<u64> {
    match g.fs_interner.get(fs).get(g.syn_features.pos) {
        Some(FeatureValue::Symbolic(bits)) => Some(bits.raw()),
        _ => None,
    }
}

/// The parts of speech left when rule `r` applies to a word with `word`; `None` when it cannot.
fn after(g: &Grammar, r: MRuleId, word: u64) -> Option<u64> {
    let (required, out) = match &g.mrules[r.0 as usize] {
        MorphRuleDef::AffixProcess(d) => (pos(g, d.required_syn_fs), pos(g, d.out_syn_fs)),
        MorphRuleDef::Realizational(d) => (pos(g, d.required_syn_fs), None),
        MorphRuleDef::Compounding(d) => (pos(g, d.head_required_syn_fs), pos(g, d.out_syn_fs)),
    };
    let left = word & required.unwrap_or(ANY);
    (left != 0).then(|| out.unwrap_or(left))
}

/// Every use of a rule that adds a suffix, and for each the uses that can stand directly inside it.
pub(super) struct SuffixOrder {
    pub(super) uses: Vec<Use>,
    pub(super) inside: Vec<Bits>,
}

impl SuffixOrder {
    /// `adds` says of a rule whether an allomorph adds a suffix and whether one adds none; `free` allows every order.
    pub(super) fn of(
        g: &Grammar,
        adds: impl Fn(MRuleId) -> (bool, bool),
        free: bool,
    ) -> Option<SuffixOrder> {
        let mut uses = Vec::new();
        for (stratum, s) in g.strata.iter().enumerate() {
            let mut add = |rule: MRuleId, site: Site| {
                let (suffix, bare) = adds(rule);
                uses.push(Use {
                    rule,
                    site,
                    suffix,
                    bare,
                });
            };
            for r in &s.mrules {
                add(*r, Site::Rule { stratum });
            }
            for t in &s.templates {
                for (slot, d) in g.templates[t.0 as usize].slots.iter().enumerate() {
                    for r in &d.rules {
                        add(
                            *r,
                            Site::Slot {
                                stratum,
                                template: *t,
                                slot,
                            },
                        );
                    }
                }
            }
        }
        if uses.len() > MAX_USES {
            return None;
        }
        let mut inside = vec![Bits::of(uses.len()); uses.len()];
        for (a, inner) in uses.iter().enumerate().filter(|(_, u)| u.suffix) {
            if free {
                inside.iter_mut().for_each(|i| i.insert(a));
                continue;
            }
            let Some(pos) = after(g, inner.rule, ANY) else {
                continue;
            };
            for b in next_suffixes(g, &uses, inner.site, pos) {
                inside[b].insert(a);
            }
        }
        Some(SuffixOrder { uses, inside })
    }
}

/// The uses that can add the next suffix to a word whose last one was added at `site`.
fn next_suffixes(g: &Grammar, uses: &[Use], site: Site, pos: u64) -> HashSet<usize> {
    // Nothing after a final template refuses a partial word: one a partial rule made, or one a partial relative took the place of. A partial root itself takes no template.
    let partial = g
        .mrules
        .iter()
        .any(|r| matches!(r, MorphRuleDef::AffixProcess(d) if d.is_partial()))
        || g.entries
            .iter()
            .any(|e| e.is_partial() && e.family.is_some());
    let landed = |site: Site, pos: u64| match site {
        Site::Rule { stratum } => Reached {
            stratum,
            at: At::Open,
            pos,
        },
        Site::Slot {
            stratum,
            template,
            slot,
        } => Reached {
            stratum,
            at: At::Slot(template, slot + 1),
            pos,
        },
    };
    let mut found = HashSet::default();
    let mut seen = HashSet::default();
    let mut todo = vec![landed(site, pos)];
    while let Some(r) = todo.pop() {
        if !seen.insert(r) {
            continue;
        }
        for (i, u) in uses.iter().enumerate() {
            let open = match (u.site, r.at) {
                (Site::Rule { stratum }, At::Open) => stratum == r.stratum,
                (Site::Rule { stratum }, At::Closed) => {
                    stratum == r.stratum
                        && match &g.mrules[u.rule.0 as usize] {
                            MorphRuleDef::AffixProcess(d) => g.affix_rule_is_clitic(d),
                            // Not refused there.
                            MorphRuleDef::Realizational(_) => true,
                            MorphRuleDef::Compounding(_) => false,
                        }
                }
                (Site::Slot { template, slot, .. }, At::Slot(t, from)) => {
                    template == t && slot >= from
                }
                _ => false,
            };
            let Some(pos) = open.then(|| after(g, u.rule, r.pos)).flatten() else {
                continue;
            };
            if u.suffix {
                found.insert(i);
            }
            if u.bare {
                todo.push(landed(u.site, pos));
            }
        }
        match r.at {
            At::Slot(t, _) => {
                let closed = g.templates[t.0 as usize].is_final && !partial;
                todo.push(Reached {
                    at: if closed { At::Closed } else { At::Open },
                    ..r
                });
            }
            At::Open => {
                for t in &g.strata[r.stratum].templates {
                    let required = self::pos(g, g.templates[t.0 as usize].required_syn_fs);
                    // Synthesis only asks whether the two can agree and passes the word's parts of speech on unchanged.
                    if r.pos & required.unwrap_or(ANY) != 0 {
                        todo.push(Reached {
                            at: At::Slot(*t, 0),
                            ..r
                        });
                    }
                }
            }
            At::Closed => {}
        }
        if !matches!(r.at, At::Slot(..)) && r.stratum + 1 < g.strata.len() {
            todo.push(Reached {
                stratum: r.stratum + 1,
                at: At::Open,
                ..r
            });
        }
    }
    found
}
