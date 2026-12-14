//! The one allowance the cascade fuzz gate makes for an in-bound word the analyzer could not decide.
//!
//! The analyzer answers `Incomplete(ProductSteps)` or `Incomplete(ProductBytes)` on grammars whose unordered stratum holds
//! two stem-editing (`ModifyFromInput`) rules and a copying or repeating family (reduplication or compounding). That is
//! an undecided answer, never a wrong one, and it is open work: `ProductSteps` is #685 (the repeat bound is built per
//! layer, not per POS-connected rule group) and `ProductBytes` is #1171 and #1173 (a `ModifyFromInput` slot rule is not
//! in the repeat bound). The gate lets exactly that shape through, counts each word it lets through per issue, and
//! `the_known_budget_stops_are_still_budget_stops` in `cascade_w5_fuzz.rs` replays two known seeds and fails once
//! their words complete, so fixing the issues forces this module's removal.
//!
//! Every other reason, every other shape and every wrong or missing analysis still fails the gate.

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
