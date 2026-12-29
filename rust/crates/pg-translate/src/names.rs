//! Proper-noun detection, gloss cleaning, realization, and fallback reading (`#1879`).

use pg_grammar_model::catalog::CatalogPos;
use pg_grammar_model::sem_op::{SemCase, SemGender, SemNumber, SemPerson};

use crate::lexicon::is_english;
use crate::meaning_node::{
    AnnotationNote, ArgSlot, ConcordNote, NominalNode, PersonSpec, RealizationTier, RealizeResult,
    UnconsumedOp,
};
use crate::readings::{Reading, Source};
use crate::word_forms::Exceptions;

/// Returns true when `pos` identifies a proper noun via `CatalogSourceId` or English name/abbr.
pub(crate) fn is_proper_noun_pos(pos: &CatalogPos) -> bool {
    if pos.catalog_source_id.as_deref() == Some("ProperNoun") {
        return true;
    }
    if pos.name.iter().any(|(ws, value)| {
        is_english(ws) && {
            let lowered = value.trim().to_ascii_lowercase();
            lowered.ends_with("proper noun") || lowered == "prop" || lowered == "proper"
        }
    }) {
        return true;
    }
    pos.abbr.iter().any(|(ws, value)| {
        is_english(ws) && {
            let lowered = value.trim().to_ascii_lowercase();
            matches!(lowered.as_str(), "nprop" | "prop" | "pn")
        }
    })
}

/// Strips parenthetical/bracketed remarks and alternate glosses while keeping capitalization.
pub(crate) fn clean_proper_gloss(gloss: &str) -> String {
    let mut out = String::new();
    let mut depth = 0u32;
    let mut space = false;
    for c in gloss.chars() {
        match c {
            '(' | '[' => depth += 1,
            ')' | ']' => depth = depth.saturating_sub(1),
            _ if depth > 0 => {}
            ',' | ';' | '/' if !out.is_empty() => break,
            ',' | ';' | '/' => {}
            _ if c.is_whitespace() => space = true,
            _ => {
                if space && !out.is_empty() {
                    out.push(' ');
                }
                space = false;
                out.push(c);
            }
        }
    }
    if out.is_empty() {
        gloss.trim().to_string()
    } else {
        out
    }
}

/// Realizes a parsed proper name without plural spelling rules or articles.
pub(crate) fn realize_proper_name(
    node: &NominalNode,
    gloss: &str,
    _exceptions: &Exceptions,
) -> RealizeResult {
    let base = clean_proper_gloss(gloss);
    if base.is_empty() {
        return RealizeResult {
            text: String::new(),
            tier: RealizationTier::Tier3Fallback,
            concord_absorbed: Vec::new(),
            annotations: Vec::new(),
            unconsumed: vec![UnconsumedOp {
                piece: None,
                reason: "missing proper-name gloss".to_string(),
                deriv_depth_exceeded: None,
            }],
        };
    }

    let mut tier = RealizationTier::Tier1Direct;
    let mut concord_absorbed = Vec::new();
    let mut annotations = Vec::new();
    let mut unconsumed = Vec::new();
    let mut text = base;

    if let Some(def) = node.definiteness {
        bump_tier(&mut tier, RealizationTier::Tier2Transparent);
        concord_absorbed.push(ConcordNote {
            piece: None,
            reason: format!("definiteness ({def:?}) absorbed on proper name"),
        });
    }

    match node.number {
        None | Some(SemNumber::Singular) => {}
        Some(SemNumber::Plural) => {
            text = format!("{text} (pl.)");
            bump_tier(&mut tier, RealizationTier::Tier2Annotated);
            annotations.push(AnnotationNote {
                piece: None,
                label: "group plural".to_string(),
            });
        }
        Some(SemNumber::Dual) => {
            text = format!("{text} (du.)");
            bump_tier(&mut tier, RealizationTier::Tier2Annotated);
            annotations.push(AnnotationNote {
                piece: None,
                label: "group dual".to_string(),
            });
        }
        Some(other @ (SemNumber::Trial | SemNumber::Paucal)) => {
            bump_tier(&mut tier, RealizationTier::Tier3Fallback);
            unconsumed.push(UnconsumedOp {
                piece: None,
                reason: format!("unsupported proper-name number ({other:?})"),
                deriv_depth_exceeded: None,
            });
        }
    }

    if let Some(owner) = &node.owner {
        match owner {
            ArgSlot::Pron(spec) => {
                if let Some(det) = possessive_determiner(spec) {
                    text = format!("{det} {text}");
                } else {
                    bump_tier(&mut tier, RealizationTier::Tier3Fallback);
                    unconsumed.push(UnconsumedOp {
                        piece: None,
                        reason: "unsupported possessor person on proper name".to_string(),
                        deriv_depth_exceeded: None,
                    });
                }
            }
            ArgSlot::Node(_) => {
                bump_tier(&mut tier, RealizationTier::Tier3Fallback);
                unconsumed.push(UnconsumedOp {
                    piece: None,
                    reason: "non-pronominal possessor node not yet supported".to_string(),
                    deriv_depth_exceeded: None,
                });
            }
        }
    }

    let has_possessive_case = node
        .cases
        .iter()
        .any(|c| matches!(c, SemCase::Possessive | SemCase::Genitive));
    if node.possessive_mark && !has_possessive_case {
        text = append_possessive(&text);
    }

    for &case in &node.cases {
        match case {
            SemCase::Nominative
            | SemCase::Accusative
            | SemCase::Ergative
            | SemCase::Absolutive
            | SemCase::Vocative => {
                bump_tier(&mut tier, RealizationTier::Tier2Transparent);
                concord_absorbed.push(ConcordNote {
                    piece: None,
                    reason: format!("case ({case:?}) absorbed on proper name"),
                });
            }
            SemCase::Locative | SemCase::Inessive => {
                text = format!("in {text}");
            }
            SemCase::Allative | SemCase::Illative | SemCase::Dative => {
                text = format!("to {text}");
            }
            SemCase::Ablative | SemCase::Elative => {
                text = format!("from {text}");
            }
            SemCase::Comitative | SemCase::Instrumental => {
                text = format!("with {text}");
            }
            SemCase::Genitive | SemCase::Partitive | SemCase::Attributive => {
                text = format!("of {text}");
            }
            SemCase::Possessive => {
                text = append_possessive(&text);
            }
            SemCase::Benefactive => {
                text = format!("for {text}");
            }
            SemCase::Abessive => {
                text = format!("without {text}");
            }
            SemCase::Essive => {
                text = format!("as {text}");
            }
            SemCase::Equative => {
                text = format!("like {text}");
            }
            SemCase::Translative => {
                text = format!("into {text}");
            }
            SemCase::Oblique => {
                text = format!("to {text}");
                bump_tier(&mut tier, RealizationTier::Tier2Annotated);
                annotations.push(AnnotationNote {
                    piece: None,
                    label: "oblique".to_string(),
                });
            }
        }
    }

    if let Some(clusivity) = node.loose_clusivity {
        bump_tier(&mut tier, RealizationTier::Tier2Annotated);
        annotations.push(AnnotationNote {
            piece: None,
            label: format!("{clusivity:?}").to_ascii_lowercase(),
        });
    }

    RealizeResult {
        text,
        tier,
        concord_absorbed,
        annotations,
        unconsumed,
    }
}

/// Realizes a `ProperNoun -> Adjective` derivation as `"of <Name>"`, keeping capitalization.
pub(crate) fn realize_proper_to_adj(gloss: &str) -> RealizeResult {
    let base = clean_proper_gloss(gloss);
    if base.is_empty() {
        return RealizeResult {
            text: String::new(),
            tier: RealizationTier::Tier3Fallback,
            concord_absorbed: Vec::new(),
            annotations: Vec::new(),
            unconsumed: vec![UnconsumedOp {
                piece: None,
                reason: "missing proper-name gloss for adjective derivation".to_string(),
                deriv_depth_exceeded: None,
            }],
        };
    }
    RealizeResult {
        text: format!("of {base}"),
        tier: RealizationTier::Tier2Annotated,
        concord_absorbed: Vec::new(),
        annotations: vec![AnnotationNote {
            piece: None,
            label: "proper->adj".to_string(),
        }],
        unconsumed: Vec::new(),
    }
}

/// Builds the fallback reading for an unparsed word when `name: true` is requested (`#1879`).
pub fn name_fallback_reading(surface: &str) -> Reading {
    Reading {
        text: surface.to_string(),
        source: Source::Name,
        analyses: Vec::new(),
        senses: Vec::new(),
        uncertain: Vec::new(),
        not_said: Vec::new(),
        dropped: Vec::new(),
        per_analysis: Vec::new(),
        explain: None,
    }
}

fn append_possessive(name: &str) -> String {
    if name.ends_with('s') || name.ends_with('S') {
        format!("{name}'")
    } else {
        format!("{name}'s")
    }
}

fn bump_tier(current: &mut RealizationTier, next: RealizationTier) {
    if next > *current {
        *current = next;
    }
}

fn possessive_determiner(spec: &PersonSpec) -> Option<&'static str> {
    let plural = matches!(spec.number, Some(SemNumber::Plural | SemNumber::Dual));
    Some(match spec.person? {
        SemPerson::First if plural => "our",
        SemPerson::First => "my",
        SemPerson::Second => "your",
        SemPerson::Third if plural => "their",
        SemPerson::Third => match spec.gender {
            Some(SemGender::Masculine) => "his",
            Some(SemGender::Feminine) => "her",
            Some(SemGender::Neuter | SemGender::Inanimate) => "its",
            _ => "his/her",
        },
        SemPerson::Impersonal => "one's",
        SemPerson::ThirdProx | SemPerson::ThirdObv => return None,
    })
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use pg_grammar_model::sem_op::SemDefiniteness;

    use super::*;
    use crate::meaning_node::{LexHead, NomHead};

    fn pos_with(
        catalog_source_id: Option<&str>,
        name: &[(&str, &str)],
        abbr: &[(&str, &str)],
    ) -> CatalogPos {
        CatalogPos {
            catalog_source_id: catalog_source_id.map(str::to_string),
            name: name
                .iter()
                .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
                .collect::<BTreeMap<_, _>>(),
            abbr: abbr
                .iter()
                .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
                .collect::<BTreeMap<_, _>>(),
        }
    }

    fn proper_node() -> NominalNode {
        NominalNode {
            head: Box::new(NomHead::Lex {
                head: LexHead {
                    entry: "e1".to_string(),
                    msa: Some("m1".to_string()),
                    sense_id: None,
                    complex_form_id: None,
                    is_proper_name: true,
                    root_key: None,
                },
            }),
            definiteness: None,
            number: None,
            owner: None,
            cases: Vec::new(),
            possessive_mark: false,
            loose_clusivity: None,
        }
    }

    #[test]
    fn detects_proper_noun_pos_across_catalog_name_and_abbr() {
        assert!(is_proper_noun_pos(&pos_with(Some("ProperNoun"), &[], &[])));
        assert!(is_proper_noun_pos(&pos_with(
            None,
            &[("en", "Proper Noun")],
            &[]
        )));
        assert!(is_proper_noun_pos(&pos_with(
            None,
            &[("en-US", "prop")],
            &[]
        )));
        assert!(is_proper_noun_pos(&pos_with(
            None,
            &[("en", "proper")],
            &[]
        )));
        assert!(is_proper_noun_pos(&pos_with(None, &[], &[("en", "nprop")])));
        assert!(is_proper_noun_pos(&pos_with(None, &[], &[("en", "PROP")])));
        assert!(is_proper_noun_pos(&pos_with(None, &[], &[("en", "pn")])));
        assert!(!is_proper_noun_pos(&pos_with(
            Some("Noun"),
            &[("en", "Common Noun")],
            &[("en", "n")]
        )));
        assert!(!is_proper_noun_pos(&pos_with(
            None,
            &[("fr", "prop")],
            &[("fr", "pn")]
        )));
    }

    #[test]
    fn clean_proper_gloss_preserves_leading_to_and_capitalization() {
        assert_eq!(clean_proper_gloss("To River"), "To River");
        assert_eq!(clean_proper_gloss("To-City (capital), alt"), "To-City");
        assert_eq!(clean_proper_gloss("Zorba [region]; old name"), "Zorba");
        assert_eq!(clean_proper_gloss("  Kelnor / Keln  "), "Kelnor");
        assert_eq!(clean_proper_gloss("To (be) Vale"), "To Vale");
        assert_eq!(clean_proper_gloss("(place)"), "(place)");
        assert_eq!(clean_proper_gloss("   "), "");
    }

    #[test]
    fn realize_proper_name_absorbs_definiteness_and_preserves_spelling() {
        let ex = Exceptions::default();
        let mut node = proper_node();
        node.definiteness = Some(SemDefiniteness::Definite);
        let res = realize_proper_name(&node, "Zorba", &ex);
        assert_eq!(res.text, "Zorba");
        assert_eq!(res.tier, RealizationTier::Tier2Transparent);
        assert_eq!(res.concord_absorbed.len(), 1);

        let mut indef = proper_node();
        indef.definiteness = Some(SemDefiniteness::Indefinite);
        let res_indef = realize_proper_name(&indef, "Keln", &ex);
        assert_eq!(res_indef.text, "Keln");
        assert_eq!(res_indef.tier, RealizationTier::Tier2Transparent);

        let mut plur = proper_node();
        plur.number = Some(SemNumber::Plural);
        let res_plur = realize_proper_name(&plur, "Baxos", &ex);
        assert_eq!(res_plur.text, "Baxos (pl.)");
        assert_eq!(res_plur.tier, RealizationTier::Tier2Annotated);
    }

    #[test]
    fn realize_proper_name_handles_cases_possessor_and_possessive_mark() {
        let ex = Exceptions::default();
        let mut loc = proper_node();
        loc.definiteness = Some(SemDefiniteness::Definite);
        loc.cases = vec![SemCase::Locative];
        let r_loc = realize_proper_name(&loc, "Zorba", &ex);
        assert_eq!(r_loc.text, "in Zorba");
        assert_eq!(r_loc.tier, RealizationTier::Tier2Transparent);

        let mut poss_loc = proper_node();
        poss_loc.owner = Some(ArgSlot::Pron(PersonSpec {
            person: Some(SemPerson::First),
            number: Some(SemNumber::Plural),
            ..Default::default()
        }));
        poss_loc.cases = vec![SemCase::Locative];
        assert_eq!(
            realize_proper_name(&poss_loc, "Talo", &ex).text,
            "in our Talo"
        );

        let mut my = proper_node();
        my.owner = Some(ArgSlot::Pron(PersonSpec {
            person: Some(SemPerson::First),
            number: Some(SemNumber::Singular),
            ..Default::default()
        }));
        assert_eq!(realize_proper_name(&my, "Mirel", &ex).text, "my Mirel");

        let mut all = proper_node();
        all.cases = vec![SemCase::Allative];
        assert_eq!(realize_proper_name(&all, "To-City", &ex).text, "to To-City");

        let mut abl = proper_node();
        abl.cases = vec![SemCase::Ablative];
        assert_eq!(realize_proper_name(&abl, "Keln", &ex).text, "from Keln");

        let mut com = proper_node();
        com.cases = vec![SemCase::Comitative];
        assert_eq!(realize_proper_name(&com, "Dara", &ex).text, "with Dara");

        let mut gen = proper_node();
        gen.cases = vec![SemCase::Genitive];
        assert_eq!(realize_proper_name(&gen, "Vael", &ex).text, "of Vael");

        let mut mark = proper_node();
        mark.possessive_mark = true;
        assert_eq!(realize_proper_name(&mark, "Dara", &ex).text, "Dara's");
        assert_eq!(realize_proper_name(&mark, "Baxos", &ex).text, "Baxos'");
    }

    #[test]
    fn realize_proper_name_absorbs_core_cases_and_stacks_outer_cases() {
        let ex = Exceptions::default();
        let mut node = proper_node();
        node.cases = vec![SemCase::Nominative];
        let res = realize_proper_name(&node, "Vael", &ex);
        assert_eq!(res.text, "Vael");
        assert_eq!(res.tier, RealizationTier::Tier2Transparent);

        let mut stacked = proper_node();
        stacked.cases = vec![SemCase::Locative, SemCase::Ablative];
        assert_eq!(
            realize_proper_name(&stacked, "Vael", &ex).text,
            "from in Vael"
        );
    }

    #[test]
    fn realize_proper_to_adj_and_fallback_reading() {
        let res = realize_proper_to_adj("To River (old)");
        assert_eq!(res.text, "of To River");
        assert_eq!(res.tier, RealizationTier::Tier2Annotated);

        let empty = realize_proper_to_adj("  ");
        assert_eq!(empty.tier, RealizationTier::Tier3Fallback);

        let reading = name_fallback_reading("Kelnor");
        assert_eq!(reading.text, "Kelnor");
        assert_eq!(reading.source, Source::Name);
        assert!(reading.analyses.is_empty());
        assert!(reading.uncertain.is_empty());
    }
}
