//! The gate lets through undecided `ProductSteps` (#685) and `ProductBytes` (#1171, #1173) on one grammar shape; pinned by `the_known_budget_stops_are_still_budget_stops`.

use super::features::Feature;
use super::gen::{Generated, RuleKind};

/// A word the gate let through, and what it rests on.
#[derive(Clone, Debug)]
pub struct Allowed {
    pub seed: u64,
    pub word: String,
    pub why: String,
    pub issue: &'static str,
}

/// The issue an `Incomplete(why)` rests on, if the allowance covers that reason at all.
pub fn issue_of(why: &str) -> Option<&'static str> {
    match why {
        "ProductSteps" => Some("#685"),
        "ProductBytes" => Some("#1171/#1173"),
        _ => None,
    }
}

/// The most undecided answers one covered grammar may cost an issue: the known seeds cost 15, 15 and 11, so a regression that widens the budget stops fails.
pub const CEILING_PER_GRAMMAR: usize = 20;

/// The most answers a run may let through for one issue, given how many covered grammars it drew.
pub fn ceiling(shape_grammars: usize) -> usize {
    CEILING_PER_GRAMMAR * shape_grammars
}

/// The most T2 words of one grammar that may have a root-less analysis (#1242): the one known seed (403090) measures 3 of them, with a margin of 2, so a regression that spreads the defect fails.
pub const ROOTLESS_CEILING_PER_GRAMMAR: usize = 5;

/// The issues the allowance names, in the order the summary prints them.
pub const ISSUES: [&str; 2] = ["#685", "#1171/#1173"];

const RULE_OPENINGS: [&str; 3] = [
    "<MorphologicalRule id=\"",
    "<RealizationalRule id=\"",
    "<CompoundingRule id=\"",
];

/// Whether `generated` has, in one unordered stratum, at least two `ModifyFromInput` rules and at least one reduplication or compounding rule.
pub fn shape_matches(generated: &Generated) -> bool {
    generated
        .xml
        .split("<Stratum ")
        .skip(1)
        .any(|stratum| unordered_stratum_has_the_shape(generated, stratum))
}

fn unordered_stratum_has_the_shape(generated: &Generated, stratum: &str) -> bool {
    let Some((head, rest)) = stratum.split_once('>') else {
        return false;
    };
    if !head.contains("morphologicalRuleOrder=\"unordered\"") {
        return false;
    }
    let Some((_, body)) = rest.split_once("<MorphologicalRuleDefinitions>") else {
        return false;
    };
    let body = body
        .split_once("</MorphologicalRuleDefinitions>")
        .map_or(body, |(defs, _)| defs);
    let mut starts: Vec<usize> = RULE_OPENINGS
        .iter()
        .flat_map(|open| body.match_indices(open).map(|(at, _)| at))
        .collect();
    starts.sort_unstable();
    let mut modify_rules = 0;
    let mut copying = false;
    for (n, &from) in starts.iter().enumerate() {
        let to = starts.get(n + 1).copied().unwrap_or(body.len());
        let rule = &body[from..to];
        if rule.starts_with("<CompoundingRule") {
            copying = true;
            continue;
        }
        if rule.contains("<ModifyFromInput") {
            modify_rules += 1;
        }
        let id = rule
            .split_once("id=\"")
            .and_then(|(_, after)| after.split_once('"'))
            .map(|(id, _)| id);
        copying |= generated.rules.iter().any(|info| {
            Some(info.id.as_str()) == id
                && info.kind != RuleKind::Compounding
                && info.features.iter().any(|f| {
                    matches!(
                        f,
                        Feature::PartialReduplication | Feature::FullReduplication
                    )
                })
        });
    }
    modify_rules >= 2 && copying
}
