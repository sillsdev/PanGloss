//! Subrules that write the same thing share one replace rule, with the same relation.

use super::parallel_rules;
use crate::meter::regex_units;
use foma::constructions::fsm_equivalent;
use foma::minimize::fsm_minimize;
use foma::options::FomaOptions;
use foma::regex::fsm_parse_regex;
use foma::types::Fsm;

fn net(opts: &FomaOptions, text: &str) -> Fsm {
    let parsed = fsm_parse_regex(opts, text, None, None).expect("the rule text parses");
    fsm_minimize(opts, parsed)
}

fn branch(change: &str, environment: &str) -> (String, Option<String>) {
    (change.to_owned(), Some(environment.to_owned()))
}

/// Overlapping, repeated and self-feeding environments, in both context modes, for a substitution, a deletion and an optional insertion.
#[test]
fn a_rule_of_many_environments_relates_what_its_parallel_rules_relate() {
    let opts = FomaOptions::default();
    let environments = ["a _", "_ b", "a _ b", "[a | c] _", "a a _", "x _ x"];
    for mark in ["||", "//"] {
        for changes in [
            ["x -> y", "c -> [b | c]"],
            ["x -> 0", "c -> x"],
            ["[..] -> [x | \"@SKIP@\"]", "[..] -> [b | \"@SKIP@\"]"],
        ] {
            let branches: Vec<(String, Option<String>)> = environments
                .iter()
                .enumerate()
                .map(|(k, e)| branch(&format!("{} {mark}", changes[k % 2]), e))
                .collect();
            let apart: Vec<String> = branches
                .iter()
                .map(|(c, e)| format!("{c} {}", e.as_deref().unwrap_or_default()))
                .collect();
            let apart = apart.join(" ,, ");
            let shared = parallel_rules(branches);
            assert_eq!(shared.matches("->").count(), 2, "{shared}");
            assert!(regex_units(&shared) < regex_units(&apart));
            assert!(
                fsm_equivalent(&opts, net(&opts, &apart), net(&opts, &shared)),
                "{apart}\n{shared}"
            );
        }
    }
}

#[test]
fn a_rule_without_an_environment_keeps_its_own_place() {
    let shared = parallel_rules(vec![
        ("x -> y".to_owned(), None),
        branch("x -> y ||", "a _"),
        branch("x -> y ||", "_ b"),
    ]);
    assert_eq!(shared, "x -> y ,, x -> y || a _ , _ b");
}
