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
//! 3. no free-fluctuation pair is created or broken by Q: for affix passes the non-Q neighbours of each
//!    block of Q passes are not constraints-equal; for roots every allomorph carrying Q differs from every
//!    sibling, also with Q removed from both;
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
use pg_rules::morph::synthesis_affix::constraints_equal;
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
        let PassShape::Gated(e) = classify_pass(g, a) else {
            return Err("wide.pass-without-gated-surface-environment");
        };
        // HC XML (no FieldWorks environment identity): no pass model.
        if !env_is_fieldworks_q(e, q) {
            let halves = g
                .allomorph_sources
                .get(a.id.0 as usize)
                .map_or(0, |s| s.form_guids.len());
            return Err(if halves > 1 {
                "wide.circumfix"
            } else {
                "wide.hc-xml-allomorph"
            });
        }
        gate.add(e);
    }
    // U: every FieldWorks allomorph carrying a Q pass keeps a pass outside Q.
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
        let kept = passes
            .iter()
            .any(|b| !pass_is_q(b, q) && key(b).as_ref() == Some(&k));
        if !kept {
            return Err("wide.no-environment-outside-the-query");
        }
    }
    // Per-run free-fluctuation check: the non-Q neighbours of each maximal block of Q passes differ.
    let mut i = 0;
    while i < passes.len() {
        if !pass_is_q(&passes[i], q) {
            i += 1;
            continue;
        }
        let start = i;
        while i < passes.len() && pass_is_q(&passes[i], q) {
            i += 1;
        }
        if start > 0 && i < passes.len() && constraints_equal(g, &passes[start - 1], &passes[i]) {
            return Err("wide.free-fluctuation-across-the-query");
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
}
