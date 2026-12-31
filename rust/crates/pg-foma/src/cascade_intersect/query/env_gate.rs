//! The per-word environment gate (#839, S1): when an environment query may answer `no` for a word without the marked screen.
//!
//! The gate is the grammar-level half of design-cascade-environments.md rev 3, section 2.3. For one run's
//! grammar and the set `Q` of queried environment ids it decides, owner by owner, whether every
//! condition holds that makes "no witness for any Q-derived surface environment" sufficient for "no HC
//! analysis of the word depends on Q":
//!
//! 1. each Q-derived pass has a compiled surface environment of a gated shape (`classify_pass`), and a
//!    root allomorph's every Q environment does;
//! 2. the FieldWorks allomorph keeps an environment outside Q (`U` non-empty);
//! 3. no free-fluctuation or overlap pair is created or broken by Q: for affix passes, removing Q from
//!    merged or separate passes must not equalize or overlap any pair separated only by constrained
//!    siblings of either end; for roots every allomorph carrying Q differs from every sibling, also
//!    with Q removed from both;
//! 4. (followed members only: the caller refuses a query whose member this run did not follow);
//! 5. (budget-exhausted words stay undecided: the screen has no per-word parse budget, see the doc).
//!
//! HC XML affix allomorphs have no pass model and stay wide. The per-word half is
//! `pg_foma::env_witness`: a word with no witness for every [`EnvGate::envs`] entry is `no`.

use std::collections::BTreeSet;

use pg_grammar::chardef::CharDefKind;
use pg_grammar::model::{
    AffixAllomorphDef, EnvironmentDef, Grammar, Pattern, PatternNode, RootAllomorphDef,
};
use pg_rules::morph::synthesis_affix::{
    affix_non_env_constraints_equal, env_set_equal, env_sets_overlap, has_env_or_near_side_context,
    same_affix_form,
};
use pg_rules::validity::root_constraints_equal;
use pg_shape::NodeKind;

/// What one affix pass is to the gate.
#[derive(Debug, PartialEq, Eq)]
pub enum PassShape<'a> {
    /// No compiled surface environment: a stem-side-only pass (Count 0), an infix, a reduplication form or a stem-allomorph affix process. Wide.
    NoSurface,
    /// A compiled environment of a shape the witness cannot refute (exclude, alpha variable, boundary literal, unbounded iteration). Wide.
    Ungated,
    /// The one compiled surface environment, of a gated shape.
    Gated(&'a EnvironmentDef),
}

fn gated_nodes(g: &Grammar, nodes: &[PatternNode]) -> bool {
    nodes.iter().all(|n| match n {
        PatternNode::Context(sc) => sc.vars.is_empty(),
        PatternNode::CharDef(id) => g.char_tables[0].get(*id).kind() != CharDefKind::Boundary,
        PatternNode::Segments { table, shape } => shape.shape.interior().all(|(_, kind, cd, _)| {
            kind != NodeKind::Boundary
                && g.char_tables[table.0 as usize]
                    .get(pg_grammar::chardef::CharDefId(cd))
                    .kind()
                    != CharDefKind::Boundary
        }),
        PatternNode::Quantifier { max, children, .. } => max.is_some() && gated_nodes(g, children),
        PatternNode::Anchor(_) => true,
    })
}

fn gated_side(g: &Grammar, p: &Option<Pattern>) -> bool {
    p.as_ref().is_none_or(|p| gated_nodes(g, &p.nodes))
}

/// Whether the environment is a require environment of a shape the witness may refute.
pub fn gated_env(g: &Grammar, e: &EnvironmentDef) -> bool {
    e.require && gated_side(g, &e.left) && gated_side(g, &e.right)
}

/// The one classifier S0's differential and S1's gate share: what the compiled `AllomorphEnvironment` list of an affix pass is.
pub fn classify_pass<'a>(g: &Grammar, a: &'a AffixAllomorphDef) -> PassShape<'a> {
    match a.environments.as_slice() {
        [] => PassShape::NoSurface,
        [e] if gated_env(g, e) => PassShape::Gated(e),
        _ => PassShape::Ungated,
    }
}

/// The distinct surface environments a followed environment query refutes per word.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EnvGate {
    pub envs: Vec<EnvironmentDef>,
}

impl EnvGate {
    fn add(&mut self, e: &EnvironmentDef) {
        if !self.envs.contains(e) {
            self.envs.push(e.clone());
        }
    }
}

fn env_is_q(e: &EnvironmentDef, q: &BTreeSet<String>) -> bool {
    e.source.as_ref().is_some_and(|s| match &s.guid {
        Some(guid) => q.contains(guid),
        None => s.id.as_ref().is_some_and(|id| q.contains(id)),
    })
}

fn env_is_fieldworks_q(e: &EnvironmentDef, q: &BTreeSet<String>) -> bool {
    e.source
        .as_ref()
        .and_then(|s| s.guid.as_ref())
        .is_some_and(|guid| q.contains(guid))
}

fn pass_is_q(a: &AffixAllomorphDef, q: &BTreeSet<String>) -> bool {
    a.env_guids.iter().any(|g| q.contains(g)) || a.environments.iter().any(|e| env_is_q(e, q))
}

/// Why an owner cannot be gated; the caller keeps the owner's marks for every word.
pub type Wide = &'static str;

fn env_matches_guid(e: &EnvironmentDef, guid: &str) -> bool {
    e.source.as_ref().is_some_and(|s| match &s.guid {
        Some(eg) => eg == guid,
        None => s.id.as_deref() == Some(guid),
    })
}

/// An affix rule's passes against `q`, adding the surface environments to refute to `gate`.
pub fn affix_rule(
    g: &Grammar,
    passes: &[AffixAllomorphDef],
    q: &BTreeSet<String>,
    gate: &mut EnvGate,
) -> Result<(), Wide> {
    if !passes.iter().any(|a| pass_is_q(a, q)) {
        return Ok(());
    }
    for a in passes.iter().filter(|a| pass_is_q(a, q)) {
        if a.environments.is_empty() {
            return Err("wide.pass-without-gated-surface-environment");
        }
        let halves = g
            .allomorph_sources
            .get(a.id.0 as usize)
            .map_or(0, |s| s.form_guids.len());
        if halves > 1 {
            return Err("wide.circumfix");
        }
        let mut saw_q_env = false;
        for e in a.environments.iter().filter(|e| env_is_q(e, q)) {
            saw_q_env = true;
            if !gated_env(g, e) {
                return Err("wide.pass-without-gated-surface-environment");
            }
            // HC XML (no FieldWorks environment identity): no pass model.
            if !env_is_fieldworks_q(e, q) {
                return Err("wide.hc-xml-allomorph");
            }
            gate.add(e);
        }
        if !saw_q_env {
            return Err("wide.pass-without-gated-surface-environment");
        }
        // Every queried GUID recorded on the pass must be accounted for by a surface environment.
        for guid in a.env_guids.iter().filter(|guid| q.contains(*guid)) {
            if !a.environments.iter().any(|e| env_matches_guid(e, guid)) {
                return Err("wide.pass-without-gated-surface-environment");
            }
        }
    }
    // U: every FieldWorks allomorph carrying a Q pass keeps an environment outside Q.
    let key = |a: &AffixAllomorphDef| -> Option<Vec<String>> {
        g.allomorph_sources
            .get(a.id.0 as usize)?
            .form_guids
            .iter()
            .cloned()
            .collect::<Option<Vec<_>>>()
            .filter(|v| !v.is_empty())
    };
    for a in passes.iter().filter(|a| pass_is_q(a, q)) {
        let Some(k) = key(a) else {
            return Err("wide.allomorph-without-form-identity");
        };
        let kept_in_pass = a.environments.iter().any(|e| !env_is_q(e, q));
        let kept_elsewhere = passes
            .iter()
            .any(|b| !pass_is_q(b, q) && key(b).as_ref() == Some(&k));
        if !kept_in_pass && !kept_elsewhere {
            return Err("wide.no-environment-outside-the-query");
        }
    }
    // Per-run free-fluctuation check: removing Q from merged or separate passes must not equalize neighbours.
    let after_q: Vec<(usize, bool, Vec<EnvironmentDef>)> = passes
        .iter()
        .enumerate()
        .filter_map(|(i, a)| {
            if !pass_is_q(a, q) {
                return Some((i, false, a.environments.clone()));
            }
            let remaining: Vec<EnvironmentDef> = a
                .environments
                .iter()
                .filter(|e| !env_is_q(e, q))
                .cloned()
                .collect();
            (!remaining.is_empty()).then_some((i, true, remaining))
        })
        .collect();
    for i in 0..after_q.len() {
        let (i_orig, i_shrunk, ref i_envs) = after_q[i];
        for j in i + 1..after_q.len() {
            let (j_orig, j_shrunk, ref j_envs) = after_q[j];
            if !(i_shrunk || j_shrunk || j_orig != i_orig + 1) {
                continue;
            }
            if !affix_non_env_constraints_equal(g, &passes[i_orig], &passes[j_orig]) {
                continue;
            }
            let between_ok = (i + 1..j).all(|k| {
                let mid = &passes[after_q[k].0];
                has_env_or_near_side_context(g, mid)
                    && (same_affix_form(g, mid, &passes[i_orig])
                        || same_affix_form(g, mid, &passes[j_orig]))
            });
            if !between_ok {
                continue;
            }
            if env_set_equal(i_envs, j_envs) || env_sets_overlap(i_envs, j_envs) {
                return Err("wide.free-fluctuation-across-the-query");
            }
        }
    }
    Ok(())
}

fn minus_q(a: &RootAllomorphDef, q: &BTreeSet<String>) -> RootAllomorphDef {
    RootAllomorphDef {
        id: a.id,
        xml_key: a.xml_key.clone(),
        shape: a.shape.clone(),
        is_bound: a.is_bound,
        environments: a
            .environments
            .iter()
            .filter(|e| !env_is_q(e, q))
            .cloned()
            .collect(),
        co_occurrence: Vec::new(),
        properties: Vec::new(),
        stem_name: a.stem_name,
        is_pattern: a.is_pattern,
    }
}

/// An entry's root allomorphs against `q`: every Q environment gated and witness-free, `U` non-empty, and no free-fluctuation pair created or broken.
pub fn root_entry(
    g: &Grammar,
    allomorphs: &[RootAllomorphDef],
    q: &BTreeSet<String>,
    gate: &mut EnvGate,
) -> Result<(), Wide> {
    for (i, a) in allomorphs.iter().enumerate() {
        if !a.environments.iter().any(|e| env_is_q(e, q)) {
            continue;
        }
        for e in a.environments.iter().filter(|e| env_is_q(e, q)) {
            if !gated_env(g, e) {
                return Err("wide.root-environment-shape");
            }
            if !env_is_fieldworks_q(e, q) {
                return Err("wide.hc-xml-allomorph");
            }
            gate.add(e);
        }
        if a.environments.iter().all(|e| env_is_q(e, q)) {
            return Err("wide.no-environment-outside-the-query");
        }
        let a_minus = minus_q(a, q);
        for (j, s) in allomorphs.iter().enumerate() {
            if i == j {
                continue;
            }
            if root_constraints_equal(a, s) || root_constraints_equal(&a_minus, &minus_q(s, q)) {
                return Err("wide.free-fluctuation-across-the-query");
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use pg_grammar::model::{AllomorphId, EnvironmentSource, NatClassId, SegmentedText};

    fn grammar() -> Grammar {
        pg_grammar::load(
            r#"<HermitCrabInput><Language><Name>X</Name>
          <PartsOfSpeech><PartOfSpeech id="posV"><Name>v</Name></PartOfSpeech></PartsOfSpeech>
          <CharacterDefinitionTable id="t1"><Name>Main</Name>
            <SegmentDefinitions><SegmentDefinition id="cA"><Representations><Representation>a</Representation></Representations></SegmentDefinition></SegmentDefinitions>
          </CharacterDefinitionTable>
          <NaturalClasses><SegmentNaturalClass id="ncAll"><Name>All</Name><Segment segment="cA" /></SegmentNaturalClass></NaturalClasses>
        </Language></HermitCrabInput>"#,
        )
        .expect("minimal grammar")
    }

    fn env(nat_class: u32, guid: &str) -> EnvironmentDef {
        let right = Pattern {
            nodes: vec![PatternNode::Context(pg_grammar::model::SimpleContext {
                nat_class: NatClassId(nat_class),
                vars: Vec::new(),
            })],
        };
        let mut e = EnvironmentDef::new(true, None, Some(right));
        e.source = Some(EnvironmentSource {
            id: None,
            guid: Some(guid.to_string()),
            text: None,
        });
        e
    }

    fn root(id: u32, environments: Vec<EnvironmentDef>) -> RootAllomorphDef {
        RootAllomorphDef {
            id: AllomorphId(id),
            xml_key: String::new(),
            shape: SegmentedText {
                text: "a".to_string(),
                shape: Default::default(),
            },
            is_bound: false,
            environments,
            co_occurrence: Vec::new(),
            properties: Vec::new(),
            stem_name: None,
            is_pattern: false,
        }
    }

    /// Machine's `Allomorph._environments` is a `HashSet` (`SetEquals`): with Q deleted, A = {U, U', Q} becomes {U, U'}, which equals S = {U}, so the pair free-fluctuates and the gate must stay wide (#848).
    #[test]
    fn a_root_whose_duplicate_environments_equal_a_sibling_once_q_is_removed_stays_wide() {
        let g = grammar();
        let (u, u_again, q) = (env(0, "u"), env(0, "u-prime"), env(0, "q"));
        let a = root(0, vec![u.clone(), u_again, q]);
        let s = root(1, vec![u]);
        let query: BTreeSet<String> = ["q".to_string()].into();
        let mut gate = EnvGate::default();
        assert_eq!(
            root_entry(&g, &[a, s], &query, &mut gate),
            Err("wide.free-fluctuation-across-the-query")
        );
    }

    #[test]
    fn merged_affix_pass_gates_q_env_and_detects_post_removal_free_fluctuation() {
        use pg_grammar::model::{
            AllomorphSource, MprSet, ReduplicationHint, SourceMorphPlacement, VarTable,
        };
        let mut g = grammar();
        let u = env(0, "u");
        let mut q = env(0, "q");
        q.right = Some(Pattern {
            nodes: vec![PatternNode::CharDef(pg_grammar::chardef::CharDefId(0))],
        });
        g.allomorph_sources.push(AllomorphSource {
            form_guids: vec![Some("f-a".into())],
            form_texts: vec![Some("-a".into())],
            omitted: false,
            placement: SourceMorphPlacement::Append,
        });
        g.allomorph_sources.push(AllomorphSource {
            form_guids: vec![Some("f-b".into())],
            form_texts: vec![Some("-a".into())],
            omitted: false,
            placement: SourceMorphPlacement::Append,
        });
        let make = |id: u32, envs: Vec<EnvironmentDef>, guids: Vec<&str>| AffixAllomorphDef {
            id: AllomorphId(id),
            xml_key: String::new(),
            environments: envs,
            env_guids: guids.into_iter().map(str::to_string).collect(),
            co_occurrence: Vec::new(),
            required_syn_fs: pg_featstruct::FsId(0),
            vars: VarTable::default(),
            required_mpr: MprSet::EMPTY,
            excluded_mpr: MprSet::EMPTY,
            out_mpr: MprSet::EMPTY,
            redup_hint: ReduplicationHint::Suffix,
            lhs: Vec::new(),
            rhs: Vec::new(),
            properties: Vec::new(),
        };
        let query: BTreeSet<String> = ["q".to_string()].into();

        // Single merged pass [u, q]: gates q and keeps u.
        let mut gate = EnvGate::default();
        assert_eq!(
            affix_rule(
                &g,
                &[make(0, vec![u.clone(), q.clone()], vec!["u", "q"])],
                &query,
                &mut gate,
            ),
            Ok(())
        );
        assert_eq!(gate.envs, vec![q.clone()]);

        // Merged pass [u, q] beside sibling [u]: removing q makes them free-fluctuate.
        let mut gate = EnvGate::default();
        assert_eq!(
            affix_rule(
                &g,
                &[
                    make(0, vec![u.clone(), q], vec!["u", "q"]),
                    make(1, vec![u], vec!["u"])
                ],
                &query,
                &mut gate,
            ),
            Err("wide.free-fluctuation-across-the-query")
        );
    }

    #[test]
    fn non_adjacent_per_env_siblings_across_query_stay_wide() {
        use pg_grammar::model::{
            AllomorphSource, MprSet, ReduplicationHint, SourceMorphPlacement, VarTable,
        };
        let mut g = grammar();
        let u = env(0, "u");
        let v = env(0, "v");
        let mut q = env(0, "q");
        q.right = Some(Pattern {
            nodes: vec![PatternNode::CharDef(pg_grammar::chardef::CharDefId(0))],
        });
        for form in ["f-a", "f-a", "f-b"] {
            g.allomorph_sources.push(AllomorphSource {
                form_guids: vec![Some(form.into())],
                form_texts: vec![Some("-a".into())],
                omitted: false,
                placement: SourceMorphPlacement::Append,
            });
        }
        let make = |id: u32, envs: Vec<EnvironmentDef>, guids: Vec<&str>| AffixAllomorphDef {
            id: AllomorphId(id),
            xml_key: String::new(),
            environments: envs,
            env_guids: guids.into_iter().map(str::to_string).collect(),
            co_occurrence: Vec::new(),
            required_syn_fs: pg_featstruct::FsId(0),
            vars: VarTable::default(),
            required_mpr: MprSet::EMPTY,
            excluded_mpr: MprSet::EMPTY,
            out_mpr: MprSet::EMPTY,
            redup_hint: ReduplicationHint::Suffix,
            lhs: Vec::new(),
            rhs: Vec::new(),
            properties: Vec::new(),
        };
        let query: BTreeSet<String> = ["q".to_string()].into();
        let mut gate = EnvGate::default();
        assert_eq!(
            affix_rule(
                &g,
                &[
                    make(0, vec![u.clone(), q], vec!["u", "q"]),
                    make(1, vec![v], vec!["v"]),
                    make(2, vec![u], vec!["u"]),
                ],
                &query,
                &mut gate,
            ),
            Err("wide.free-fluctuation-across-the-query")
        );
    }

    #[test]
    fn distinct_intervening_form_keeps_non_adjacent_passes_narrow() {
        use pg_grammar::model::{
            AllomorphSource, MprSet, ReduplicationHint, SourceMorphPlacement, VarTable,
        };
        let mut g = grammar();
        let u = env(0, "u");
        let v = env(0, "v");
        let mut q = env(0, "q");
        q.right = Some(Pattern {
            nodes: vec![PatternNode::CharDef(pg_grammar::chardef::CharDefId(0))],
        });
        for form in ["f-a", "f-mid", "f-b"] {
            g.allomorph_sources.push(AllomorphSource {
                form_guids: vec![Some(form.into())],
                form_texts: vec![Some("-a".into())],
                omitted: false,
                placement: SourceMorphPlacement::Append,
            });
        }
        let make =
            |id: u32, envs: Vec<EnvironmentDef>, guids: Vec<&str>, mpr: u64| AffixAllomorphDef {
                id: AllomorphId(id),
                xml_key: String::new(),
                environments: envs,
                env_guids: guids.into_iter().map(str::to_string).collect(),
                co_occurrence: Vec::new(),
                required_syn_fs: pg_featstruct::FsId(0),
                vars: VarTable::default(),
                required_mpr: MprSet::from_bits(mpr),
                excluded_mpr: MprSet::EMPTY,
                out_mpr: MprSet::EMPTY,
                redup_hint: ReduplicationHint::Suffix,
                lhs: Vec::new(),
                rhs: Vec::new(),
                properties: Vec::new(),
            };
        let query: BTreeSet<String> = ["q".to_string()].into();
        let mut gate = EnvGate::default();
        assert_eq!(
            affix_rule(
                &g,
                &[
                    make(0, vec![u.clone(), q], vec!["u", "q"], 0),
                    make(1, vec![v], vec!["v"], 1),
                    make(2, vec![u], vec!["u"], 0),
                ],
                &query,
                &mut gate,
            ),
            Ok(())
        );
    }
}
