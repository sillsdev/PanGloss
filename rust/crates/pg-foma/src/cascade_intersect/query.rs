//! A named query over authored ids, resolved to what the marked screen counts.
//!
//! The ids are the ones the grammar was authored with: a lexical entry's id, a morphological
//! rule's morpheme key (a compounding rule's own id), a phonological rule's id. One function
//! decides what an id means, so the command and the tests cannot drift.

use pg_foma_runtime::cascade::analyzer::PhonologyLayer;
use pg_foma_runtime::cascade::{MarkSpec, Tag};
use pg_grammar::model::{Grammar, MorphRuleDef, PhonRuleDef};

/// Why a rule that exists has no marked layer; the code every word of the query then carries.
pub const PHONOLOGY_NOT_MODELLED: &str = "construct.phonology-rule-not-modelled";

/// A compounding rule named by id: no gate checks it against HermitCrab (use `compound`).
pub const COMPOUNDING_RULE_BY_ID: &str = "construct.compounding-rule-by-id";
/// A deleting rule beside partial rules: HermitCrab keeps the deleted material for the partial rule to re-spell, so "the rule changed the word" is not a fact about the surface pairs.
pub const PHONOLOGY_DELETED_MATERIAL: &str = "construct.phonology-deletion-with-partial-rules";

fn deletes(rule: &PhonRuleDef) -> bool {
    match rule {
        PhonRuleDef::Rewrite(r) => r
            .subrules
            .iter()
            .any(|s| s.rhs.nodes.len() < r.lhs.nodes.len()),
        PhonRuleDef::Metathesis(_) => false,
    }
}

/// A deleting rule beside partial rules breaks the per-layer tape premise (#728) for every later layer too.
pub fn deletes_with_partial_rules(g: &Grammar) -> bool {
    g.prules.iter().any(deletes) && has_partial_rules(g)
}

fn has_partial_rules(g: &Grammar) -> bool {
    g.mrules
        .iter()
        .any(|r| matches!(r, MorphRuleDef::AffixProcess(a) if a.is_partial()))
        || g.entries.iter().any(|e| e.is_partial())
}

/// One query as authored: the members are ORed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct QuerySpec {
    pub name: String,
    pub roots: Vec<String>,
    pub rules: Vec<String>,
    pub phon_rules: Vec<String>,
    pub compound: bool,
}

/// An id the grammar does not have, or a query that names nothing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum QueryError {
    Empty { query: String },
    UnknownRoot { query: String, id: String },
    UnknownRule { query: String, id: String },
    UnknownPhonRule { query: String, id: String },
}

impl QueryError {
    pub fn text(&self) -> String {
        match self {
            QueryError::Empty { query } => {
                format!("query `{query}` names no root, rule, phonRule or compound member")
            }
            QueryError::UnknownRoot { query, id } => {
                format!("query `{query}`: the grammar has no lexical entry with id `{id}`")
            }
            QueryError::UnknownRule { query, id } => {
                format!("query `{query}`: the grammar has no morphological rule with id `{id}`")
            }
            QueryError::UnknownPhonRule { query, id } => {
                format!("query `{query}`: the grammar has no phonological rule with id `{id}`")
            }
        }
    }
}

/// A query ready for the marked screen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedQuery {
    pub mark: MarkSpec,
    /// Set when a member cannot be marked: every word is then undecided with this code.
    pub undecided: Option<&'static str>,
}

fn rule_key(g: &Grammar, rule: &MorphRuleDef) -> Option<String> {
    match rule {
        MorphRuleDef::Compounding(c) => Some(c.xml_id.clone()),
        other => other
            .morpheme()
            .and_then(|m| g.morphemes.get(m.0 as usize))
            .map(|m| m.xml_key.clone()),
    }
}

fn phon_key(rule: &PhonRuleDef) -> &str {
    match rule {
        PhonRuleDef::Rewrite(r) => &r.xml_id,
        PhonRuleDef::Metathesis(m) => &m.xml_id,
    }
}

/// Resolves `spec` against the grammar and the phonology layers its cascade placed (none when it built no cascade).
pub fn resolve(
    g: &Grammar,
    phonology: &[PhonologyLayer],
    spec: &QuerySpec,
) -> Result<ResolvedQuery, QueryError> {
    let q = &spec.name;
    let mut mark = MarkSpec::default();
    let mut undecided = None;
    if spec.roots.is_empty()
        && spec.rules.is_empty()
        && spec.phon_rules.is_empty()
        && !spec.compound
    {
        return Err(QueryError::Empty { query: q.clone() });
    }
    for id in &spec.roots {
        let mut found = false;
        for (i, e) in g.entries.iter().enumerate() {
            if e.authored_id == *id {
                found = true;
                mark.tags.insert(Tag::root(i as u32));
                mark.tags.insert(Tag::nonhead(i as u32));
            }
        }
        if !found {
            return Err(QueryError::UnknownRoot {
                query: q.clone(),
                id: id.clone(),
            });
        }
    }
    for id in &spec.rules {
        let mut found = false;
        for (i, r) in g.mrules.iter().enumerate() {
            if rule_key(g, r).as_deref() == Some(id.as_str()) {
                found = true;
                mark.tags.insert(Tag::rule(i as u32));
                if matches!(r, MorphRuleDef::Compounding(_)) {
                    undecided = Some(COMPOUNDING_RULE_BY_ID);
                }
            }
        }
        if !found {
            return Err(QueryError::UnknownRule {
                query: q.clone(),
                id: id.clone(),
            });
        }
    }
    for id in &spec.phon_rules {
        let mut found = false;
        for (i, r) in g.prules.iter().enumerate() {
            if phon_key(r) != id {
                continue;
            }
            found = true;
            let layers_of: Vec<usize> = phonology
                .iter()
                .filter(|p| p.rule.0 as usize == i)
                .map(|p| p.layer)
                .collect();
            if layers_of.is_empty() {
                undecided = Some(PHONOLOGY_NOT_MODELLED);
            } else if deletes_with_partial_rules(g) {
                undecided = Some(PHONOLOGY_DELETED_MATERIAL);
            }
            mark.changed_layers.extend(layers_of);
        }
        if !found {
            return Err(QueryError::UnknownPhonRule {
                query: q.clone(),
                id: id.clone(),
            });
        }
    }
    if spec.compound {
        mark.any_nonhead = true;
        for (i, r) in g.mrules.iter().enumerate() {
            if matches!(r, MorphRuleDef::Compounding(_)) {
                mark.tags.insert(Tag::rule(i as u32));
            }
        }
    }
    mark.changed_layers.sort_unstable();
    mark.changed_layers.dedup();
    Ok(ResolvedQuery { mark, undecided })
}
