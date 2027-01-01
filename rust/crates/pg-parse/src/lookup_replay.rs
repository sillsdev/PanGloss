//! Rejects a lexical-lookup alternative before synthesis when a rule on its trail can never pass its stem-name or MPR gate.

use std::sync::atomic::{AtomicU64, Ordering};

use pg_grammar_model::model::{
    AffixProcessRuleDef, AllomorphId, AllomorphOwner, Grammar, MorphRuleDef, MprSet,
};
use pg_rules::exclude_anywhere::LookupExclusion;
use pg_rules::grammar_facts::GrammarFacts;
use pg_rules::observations::{Decision, Recorder};
use pg_rules::stats::{mpr_check, mpr_check_observed, GateFeature, ObjectKind, StatsCollector};
use pg_rules::word::Word;

/// Filters lexical-lookup alternatives using precomputed MPR and immutable syntactic facts; tracks diagnostic work per parser.
pub(crate) struct LookupReplay {
    /// One unit per feature-set match, union or copy; diagnostic only.
    work: AtomicU64,
}

impl LookupReplay {
    pub(crate) fn new() -> Self {
        LookupReplay {
            work: AtomicU64::new(0),
        }
    }

    pub(crate) fn work(&self) -> u64 {
        self.work.load(Ordering::Relaxed)
    }

    /// False only when no synthesis of `alt` can apply every trail rule. A root in a family is never rejected, because stem choice and blocking can replace it.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn is_feasible(
        &self,
        g: &Grammar,
        facts: &GrammarFacts,
        immutable_syn: &pg_rules::immutable_syn::ImmutableSyn,
        allo_req_syn_prune: bool,
        alt: &Word,
        stats: Option<&StatsCollector>,
        recorder: Option<&dyn Recorder>,
    ) -> bool {
        let mpr = facts.mpr();
        let checks_syn = allo_req_syn_prune && immutable_syn.has_any_allo_req();
        let checks_cooc = facts.has_exclude_anywhere_cooccurrence();
        if !mpr.checks_mpr() && !checks_syn && !checks_cooc {
            return true;
        }
        let Some(root_id) = alt.root_allomorph else {
            return true;
        };
        if root_id == AllomorphId::GUESSED || alt.root_runtime_id().is_some() {
            return true;
        }
        let Some(&AllomorphOwner::Root(le, idx)) = g.allomorph_owners.get(root_id.0 as usize)
        else {
            return true;
        };
        let entry = &g.entries[le.0 as usize];
        if entry.family.is_some() {
            return true;
        }
        let mut work = 0;
        if let Some(ex) = facts.exclude_anywhere() {
            work += 1;
            if let Some(failure) = ex.lookup_violated(g, &alt.trail, root_id, entry.morpheme) {
                self.work.fetch_add(work, Ordering::Relaxed);
                let owner_allo = match failure {
                    LookupExclusion::Allomorph(a) => Some(a),
                    LookupExclusion::Morpheme(_, a) => a,
                };
                if alt.collect_partials() {
                    let (kind, obj) = match owner_allo {
                        Some(a) => match g.allomorph_owners.get(a.0 as usize) {
                            Some(&AllomorphOwner::Affix(..)) => (
                                pg_rules::partials::FailureKind::AffixGate,
                                pg_rules::partials::RejectingObject::Allomorph(a),
                            ),
                            _ => (
                                pg_rules::partials::FailureKind::RootGate,
                                pg_rules::partials::RejectingObject::Allomorph(a),
                            ),
                        },
                        None => (
                            pg_rules::partials::FailureKind::AffixGate,
                            pg_rules::partials::RejectingObject::Stratum(alt.stratum),
                        ),
                    };
                    pg_rules::partials::record(kind, obj);
                }
                if let Some(recorder) = recorder {
                    pg_rules::observations::record_terminal_or_cut(
                        recorder,
                        alt,
                        Decision::ValidityRejected {
                            stratum: alt.stratum,
                            allomorph: owner_allo,
                        },
                    );
                }
                return false;
            }
        }
        if !mpr.checks_mpr() && !checks_syn {
            if work > 0 {
                self.work.fetch_add(work, Ordering::Relaxed);
            }
            return true;
        }
        let feasible = self.trail_is_feasible(
            g,
            mpr,
            immutable_syn,
            checks_syn,
            alt,
            le,
            g.fs_interner.get(entry.syn_fs),
            &entry.mpr,
            entry.allomorphs[idx as usize].stem_name,
            &mut work,
            stats,
            recorder.map(|recorder| (recorder, root_id, alt)),
        );
        if work > 0 {
            self.work.fetch_add(work, Ordering::Relaxed);
        }
        feasible
    }

    /// Required gates are checked against a superset of the real MPR set and excluded gates against a subset, so a failure is a failure of the real set.
    #[allow(clippy::too_many_arguments)]
    fn trail_is_feasible(
        &self,
        g: &Grammar,
        mpr: &pg_rules::grammar_facts::MprFacts,
        immutable_syn: &pg_rules::immutable_syn::ImmutableSyn,
        checks_syn: bool,
        alt: &Word,
        root_entry: pg_grammar_model::model::LexEntryId,
        root_syn_fs: &pg_featstruct::FeatureStruct,
        root_mpr: &MprSet,
        root_stem: Option<pg_grammar_model::model::StemNameId>,
        work: &mut u64,
        stats: Option<&StatsCollector>,
        observation: Option<(&dyn Recorder, AllomorphId, &Word)>,
    ) -> bool {
        let mut extra = mpr.realizational_out().clone();
        let mut excluded_ok = !mpr.overwrite_reachable();
        let mut syn_ok = checks_syn;
        for (entry, _) in alt.trail.slots_rev() {
            let rule = match entry.map(|id| &g.mrules[id.0 as usize]) {
                Some(MorphRuleDef::AffixProcess(rule)) => rule,
                Some(MorphRuleDef::Realizational(_)) => continue,
                Some(MorphRuleDef::Compounding(comp)) => {
                    if !comp.output_prod_restrictions_mpr.is_empty() {
                        *work += 1;
                        extra = extra.union(&comp.output_prod_restrictions_mpr);
                        excluded_ok = false;
                    }
                    for sub in &comp.subrules {
                        if !sub.out_mpr.is_empty() {
                            *work += 1;
                            extra = extra.union(&sub.out_mpr);
                            excluded_ok = false;
                        }
                    }
                    if !g.fs_interner.get(comp.head_required_syn_fs).is_empty()
                        || !g.fs_interner.get(comp.out_syn_fs).is_empty()
                    {
                        syn_ok = false;
                    }
                    continue;
                }
                None => {
                    if !mpr.compounding_out().is_empty() {
                        *work += 1;
                        extra = extra.union(mpr.compounding_out());
                        excluded_ok = false;
                    }
                    if mpr.compounding_writes_syn() {
                        syn_ok = false;
                    }
                    continue;
                }
            };
            let rule_id = entry.expect("affix rule has an id");
            if rule.required_stem_name.is_some_and(|stem| {
                let passed = Some(stem) == root_stem;
                if let Some(stats) = stats {
                    stats.record_gate(
                        ObjectKind::MorphRule,
                        rule_id.0,
                        GateFeature::StemName(stem.0, false),
                        passed,
                    );
                }
                if !passed {
                    if let Some((recorder, candidate, word)) = observation {
                        recorder.record_at(
                            word,
                            Decision::LookupStemName {
                                candidate,
                                rule: rule_id,
                                required: stem,
                                actual: root_stem,
                            },
                        );
                    }
                }
                !passed
            }) {
                if alt.collect_partials() {
                    pg_rules::partials::record(
                        pg_rules::partials::FailureKind::AffixGate,
                        pg_rules::partials::RejectingObject::Rule(
                            entry.expect("affix rule has an id"),
                        ),
                    );
                }
                return false;
            }
            if !any_allomorph_possible(
                g,
                rule,
                immutable_syn,
                syn_ok,
                root_entry,
                root_syn_fs,
                root_mpr,
                &extra,
                excluded_ok,
                work,
                stats.map(|stats| (stats, ObjectKind::MorphRule, rule_id.0)),
                observation,
            ) {
                if alt.collect_partials() {
                    pg_rules::partials::record(
                        pg_rules::partials::FailureKind::AffixGate,
                        pg_rules::partials::RejectingObject::Rule(
                            entry.expect("affix rule has an id"),
                        ),
                    );
                }
                return false;
            }
            for allo in &rule.allomorphs {
                if !allo.out_mpr.is_empty() {
                    *work += 1;
                    extra = extra.union(&allo.out_mpr);
                }
            }
        }
        true
    }
}

#[allow(clippy::too_many_arguments)]
fn any_allomorph_possible(
    g: &Grammar,
    rule: &AffixProcessRuleDef,
    immutable_syn: &pg_rules::immutable_syn::ImmutableSyn,
    syn_ok: bool,
    root_entry: pg_grammar_model::model::LexEntryId,
    root_syn_fs: &pg_featstruct::FeatureStruct,
    root_mpr: &MprSet,
    extra: &MprSet,
    excluded_ok: bool,
    work: &mut u64,
    owner: Option<(&StatsCollector, ObjectKind, u32)>,
    observation: Option<(&dyn Recorder, AllomorphId, &Word)>,
) -> bool {
    let upper = root_mpr.union(extra);
    let mut syn_rejected: Option<&pg_featstruct::FeatureStruct> = None;
    let possible = rule.allomorphs.iter().any(|allo| {
        if syn_ok {
            let req = immutable_syn.allomorph(allo.id);
            if !req.is_empty() {
                *work += 1;
                let passed = pg_featstruct::subsumes(req, root_syn_fs);
                if let Some((stats, kind, id)) = owner {
                    stats.record_gate(
                        kind,
                        id,
                        GateFeature::Syntactic(allo.required_syn_fs.0),
                        passed,
                    );
                }
                if !passed {
                    syn_rejected.get_or_insert(req);
                    return false;
                }
            }
        }
        let check = |test: &MprSet, actual: &MprSet, excluded| {
            if let Some((recorder, candidate, word)) = observation {
                mpr_check_observed(g, test, actual, excluded, owner, |group, bucket| {
                    recorder.record_at(
                        word,
                        Decision::LookupMpr {
                            candidate,
                            allomorph: allo.id,
                            tested: bucket,
                            actual,
                            excluded,
                            group,
                        },
                    );
                })
            } else {
                mpr_check(g, test, actual, excluded, owner)
            }
        };
        if !allo.required_mpr.is_empty() {
            *work += 1;
            if !check(&allo.required_mpr, &upper, false) {
                return false;
            }
        }
        if !excluded_ok || allo.excluded_mpr.is_empty() {
            return true;
        }
        *work += 1;
        check(&allo.excluded_mpr, root_mpr, true)
    });
    if !possible {
        if let (Some(required), Some((recorder, candidate, word))) = (syn_rejected, observation) {
            recorder.record_at(
                word,
                Decision::LookupFeatures {
                    entry: root_entry,
                    candidate,
                    required,
                    actual: root_syn_fs,
                },
            );
        }
    }
    possible
}
