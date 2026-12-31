//! The "ti"/"taai" probe grammars: with the default (deletion star, divergence 141) `ti` reads as `taai` whatever else is in the grammar; off, an unrelated rule's optional node gives `a -> 0 / t _ V` a second position (hc.dll).

use pg_parse::Morpher;

const ONE_RULE: &str = include_str!("data/deletion-unapplication/ti-one-rule.xml");
const WITH_UNRELATED: &str = include_str!("data/deletion-unapplication/ti-with-unrelated-rule.xml");

/// The root morpheme ids "ti" analyses to, sorted.
fn roots_of(xml: &str, word: &str, delreapps: u32, prune: bool) -> Vec<String> {
    let mut grammar = pg_grammar::load(xml).expect("probe grammar loads");
    grammar.deletion_reapplications = delreapps;
    let grammar = std::sync::Arc::new(grammar);
    let morpher = pg_parse::EngineConfig::cli()
        .with_work_cap(usize::MAX)
        .with_redundant_deletions(Some(prune))
        .build(grammar.clone());
    let mut roots: Vec<String> = morpher
        .parse_word(word)
        .analyses
        .iter()
        .map(|analysis| format!("{analysis:?}"))
        .collect();
    roots.sort();
    roots
}

fn ids(xml: &str, word: &str, delreapps: u32, prune: bool) -> Vec<&'static str> {
    let rendered = roots_of(xml, word, delreapps, prune);
    ["RTAAI", "RTI", "RTPI"]
        .into_iter()
        .filter(|id| rendered.iter().any(|a| a.contains(id)))
        .collect()
}

#[test]
fn the_default_prunes() {
    let grammar = std::sync::Arc::new(pg_grammar::load(WITH_UNRELATED).unwrap());
    assert!(Morpher::new(grammar.clone(), usize::MAX).remove_redundant_deletion_unapplications());
}

/// With the default on, `a -> 0 / t _ V` is undone as "any number of `a`", so `ti` reads as `taai` at every DelReapps with or without another rule. With it off (hc.dll's behaviour) one copy is put back per place and pass.
#[test]
fn one_rule_grammar_gives_taai_at_every_delreapps_by_default() {
    for delreapps in 0..=2 {
        assert_eq!(
            ids(ONE_RULE, "ti", delreapps, true),
            ["RTAAI", "RTI"],
            "DelReapps {delreapps}, default"
        );
    }
    for (delreapps, expected) in [
        (0, &["RTI"][..]),
        (1, &["RTAAI", "RTI"]),
        (2, &["RTAAI", "RTI"]),
    ] {
        assert_eq!(
            ids(ONE_RULE, "ti", delreapps, false),
            expected,
            "DelReapps {delreapps}, off"
        );
    }
}

/// The unrelated rule `p -> 0 / _ i` no longer changes `ti`'s readings: `taai` is there with or without it.
#[test]
fn an_unrelated_rule_changes_nothing_by_default() {
    for delreapps in 0..=2 {
        assert_eq!(
            ids(WITH_UNRELATED, "ti", delreapps, true),
            ["RTAAI", "RTI", "RTPI"],
            "DelReapps {delreapps}"
        );
    }
}

/// Off, hc.dll's accident: the unrelated rule's optional node gives `a` a second place, so `taai` shows up for `ti` at DelReapps 0.
#[test]
fn off_an_unrelated_rule_adds_the_taai_reading() {
    for delreapps in 0..=2 {
        assert_eq!(
            ids(WITH_UNRELATED, "ti", delreapps, false),
            ["RTAAI", "RTI", "RTPI"],
            "DelReapps {delreapps}"
        );
    }
}

#[test]
fn the_surface_form_taai_parses_the_same_with_the_flag_on_and_off() {
    for delreapps in 0..=2 {
        assert_eq!(
            ids(WITH_UNRELATED, "taai", delreapps, true),
            ids(WITH_UNRELATED, "taai", delreapps, false)
        );
    }
}

const ELSEWHERE_NO_DELP: &str = include_str!("data/deletion-star/elsewhere-no-delp.xml");
const ELSEWHERE_WITH_DELP: &str = include_str!("data/deletion-star/elsewhere-with-delp.xml");
const RESTORED_COPY_NEW_SITE: &str = include_str!("data/deletion-star/restored-copy-new-site.xml");
const AFFIX_TWO_COPIES: &str = include_str!("data/deletion-star/affix-two-copies.xml");
const SUFFIX_SLOTS: &str = include_str!("data/deletion-star/suffix-slots.xml");
const TRUNCATION_TWO_STAR_PARTS: &str =
    include_str!("data/deletion-star/truncation-two-star-parts.xml");
const MODIFY_TWO_COPIES: &str = include_str!("data/deletion-star/modify-two-copies.xml");
const COMPOUND_THREE_ROOTS: &str = include_str!("data/deletion-star/compound-three-roots.xml");

/// The root morpheme ids of `word`'s analyses, sorted and without repeats.
fn root_ids(
    grammar: &std::sync::Arc<pg_grammar_model::model::Grammar>,
    word: &str,
    default: bool,
) -> Vec<String> {
    let morpher = pg_parse::EngineConfig::cli()
        .with_work_cap(usize::MAX)
        .with_redundant_deletions(Some(default))
        // hc.dll has no deletion filter, whose star holds several copies.
        .with_switches(pg_parse::engine_config::EngineSwitches {
            search: pg_parse::engine_config::SearchSwitches {
                deletion_tails: default,
                ..pg_parse::engine_config::SearchSwitches::default()
            },
            ..Default::default()
        })
        .build(std::sync::Arc::clone(grammar));
    let mut ids: Vec<String> = morpher
        .parse_word(word)
        .analyses
        .iter()
        .map(|(ids, _)| ids.clone())
        .collect();
    ids.sort();
    ids.dedup();
    ids
}

/// `delT` deletes `t` after `i`, and `t` anywhere else, all at once; `iptt` surfaces as `ip` when no `delP` follows. hc.dll puts back one `t` per place per pass, so it finds nothing for `ip` although the `t` deletion is exactly the one it finds in the `delP` grammar; the deletion star gives `RIPTT` for both.
#[test]
fn a_pair_of_deleted_segments_is_found_with_or_without_the_rule_that_follows() {
    let no_delp = std::sync::Arc::new(pg_grammar::load(ELSEWHERE_NO_DELP).unwrap());
    assert_eq!(root_ids(&no_delp, "ip", true), ["RIPTT"]);
    assert!(
        root_ids(&no_delp, "ip", false).is_empty(),
        "hc.dll: no parse"
    );
    let with_delp = std::sync::Arc::new(pg_grammar::load(ELSEWHERE_WITH_DELP).unwrap());
    for default in [true, false] {
        assert_eq!(root_ids(&with_delp, "i", default), ["RIPTT"]);
    }
}

/// `prHiatusI` deletes `i` after a high vowel, so `TUKI`, `TUIIKI`, `TUIIIKI` and `TUIIIIKI` all surface as `tuki`: the star finds all four at every DelReapps, where hc.dll finds one, three or four (suite fixture `deletion-cells-affix`, cell `rea14`: `tuki` spelled `λμκe`).
#[test]
fn a_run_of_deleted_vowels_is_found_whole_at_every_delreapps() {
    let cell = pg_conformance_fixtures::SuiteCell {
        case: "deletion-cells-affix",
        suffix: "rea14",
        letters: &[],
    };
    let mut grammar = std::sync::Arc::new(cell.load_grammar());
    for (delreapps, hc_dll) in [(0, 1), (1, 3), (2, 4)] {
        std::sync::Arc::get_mut(&mut grammar)
            .expect("sole owner")
            .deletion_reapplications = delreapps;
        assert_eq!(
            root_ids(&grammar, "λμκe", true),
            [
                "TUIIIIKI_rea14",
                "TUIIIKI_rea14",
                "TUIIKI_rea14",
                "TUKI_rea14"
            ],
            "DelReapps {delreapps}"
        );
        assert_eq!(
            root_ids(&grammar, "λμκe", false).len(),
            hc_dll,
            "hc.dll at DelReapps {delreapps}"
        );
    }
}

/// `BU`'s allomorph `buii` generates `bu` when the vowel after `u` deletes; the star finds it, hc.dll finds no parse (suite fixture `lexical-lookup-sibling-allomorphs`).
#[test]
fn an_allomorph_that_generates_the_word_is_found() {
    let fixture =
        pg_conformance_fixtures::require_fixture("edge-cases", "lexical-lookup-sibling-allomorphs");
    let grammar = std::sync::Arc::new(fixture.load_grammar());
    assert_eq!(root_ids(&grammar, "bu", true), ["BU"]);
    assert!(root_ids(&grammar, "bu", false).is_empty());
}

/// C# review finding F1 (sillsdev/machine#670): `delI` deletes `i` before `t i` or `k i`, all at once, so `aitiki` and `atiki` both surface as `atki`. The `i` restored before `t` needs a right context `t i` made of a restored copy, so undoing the rule repeats until it adds nothing: `AITIKI` is found with `ATIKI` and `ATKI`, with the deletion-star switch on or off (with it off, subrule rounds still re-run subrule 0 after subrule 1 restores `i`; hc.dll finds only `ATIKI` and `ATKI`).
#[test]
fn restored_copies_create_new_deletion_sites() {
    let grammar = std::sync::Arc::new(pg_grammar::load(RESTORED_COPY_NEW_SITE).unwrap());
    for default in [true, false] {
        assert_eq!(
            root_ids(&grammar, "atki", default),
            ["AITIKI", "ATIKI", "ATKI"],
            "deletion-star switch {default}"
        );
    }
}

/// C# review finding F2 (sillsdev/machine#670): every `t` deletes and the suffix `TT` is "tt", so `KA+TT` (`katt`) surfaces as `ka` like `KA`. The suffix takes two of the deleted copies, one star node each, so both readings are found. The off switch gives hc.dll's `KA` only.
#[test]
fn an_affix_of_two_deleted_copies_is_read_from_the_stem() {
    let grammar = std::sync::Arc::new(pg_grammar::load(AFFIX_TWO_COPIES).unwrap());
    assert_eq!(root_ids(&grammar, "ka", true), ["KA", "KA+TT"]);
    assert_eq!(root_ids(&grammar, "ka", false), ["KA"]);
}

/// Roots `pa`, `pat` and `patt`, a slot of `-t` or `-tt` and a slot of `-t`, and every `t` after `a` or `t` deletes: all eighteen combinations surface as `pa`; the off switch finds the four that need at most one copy. Each affix takes its copies from the stars at the one place after `a`, and `pat` and `patt` leave theirs to the lexicon.
#[test]
fn every_combination_of_roots_and_suffix_runs_surface_as_the_bare_stem() {
    let grammar = std::sync::Arc::new(pg_grammar::load(SUFFIX_SLOTS).unwrap());
    for default in [true, false] {
        let found = root_ids(&grammar, "pa", default);
        let expected = if default { 18 } else { 4 };
        assert_eq!(found.len(), expected, "{found:?}");
    }
}

/// An affix that reads `any+ t t` and gives back the first and last part: `PATT+TRUNC` is `pat` and surfaces as `pa`. Its two one-segment parts are both read from the one star after `a`, and the zero-width part between them must still be captured, or the reading is lost.
#[test]
fn affix_parts_read_only_from_a_star_are_kept() {
    let grammar = std::sync::Arc::new(pg_grammar::load(TRUNCATION_TWO_STAR_PARTS).unwrap());
    let found = root_ids(&grammar, "pa", true);
    assert!(found.contains(&"PATT+TRUNC".to_owned()), "{found:?}");
}

/// A modified part takes one star node per segment: `DEV` turns the `dd` of `padd` into `tt` and both `t` delete, so `PADD+DEV` surfaces as `pa` beside `PA`.
#[test]
fn a_modified_pair_of_deleted_copies_is_read_from_the_stem() {
    let grammar = std::sync::Arc::new(pg_grammar::load(MODIFY_TWO_COPIES).unwrap());
    let found = root_ids(&grammar, "pa", true);
    assert_eq!(found.len(), 2, "{found:?}");
    assert!(root_ids(&grammar, "pa", false).len() < 2);
}

/// Three roots, `MaxRoots` 3, with `t` runs deleting at both junctions of `papapa`: the stars multiply and every reading is found (suite fixture `deletion-compound-three-roots`).
#[test]
fn a_compound_of_three_roots_finds_every_junction_reading() {
    let mut loaded = pg_grammar::load(COMPOUND_THREE_ROOTS).unwrap();
    loaded.max_stem_count = 3;
    let grammar = std::sync::Arc::new(loaded);
    let morpher = Morpher::new(std::sync::Arc::clone(&grammar), usize::MAX);
    let mut ids: Vec<String> = morpher
        .parse_word("papapa")
        .analyses
        .iter()
        .map(|(ids, _)| ids.clone())
        .collect();
    ids.sort();
    ids.dedup();
    assert_eq!(ids.len(), 57);
}

/// `a -> 0 / t _ V` on a featured grammar (`ti-one-rule.xml`): the star that undoes it is pinned to `a`, though by features alone it would take any root segment, `p` of `tpi` included. The root trie leaves the out-of-pin `p` edge out (counted as an identity refusal) and every reading stays: `tpi` can never be `ti` with `a`-copies put back, and `tpi` itself still reads as `RTPI`. The same readings come out on the tree before the bound.
#[test]
fn a_pinned_star_on_a_featured_grammar_finds_the_same_readings_and_refuses_out_of_pin_roots() {
    let grammar = std::sync::Arc::new(pg_grammar::load(ONE_RULE).unwrap());
    assert!(!grammar.phon_features.is_empty(), "the fixture is featured");
    pg_parse::root_trie::take_identity_refusals();
    assert_eq!(root_ids(&grammar, "ti", true), ["RTAAI", "RTI"]);
    let refused = pg_parse::root_trie::take_identity_refusals();
    assert!(refused > 0, "no out-of-pin root edge was refused");
    assert_eq!(root_ids(&grammar, "tpi", true), ["RTPI"]);
}

const PINNED_CLOSURE: &str = include_str!("data/pinned-roots/closure.xml");
const PINNED_OUTER_STRATUM: &str = include_str!("data/pinned-roots/outer-stratum.xml");

/// `t -> d` then `d -> 0`, all between vowels: `ata` and `ada` both surface as `aa`. The deletion's pin is `d` grown backwards through the earlier rule, so it holds `t`; a pin of `d` alone would refuse the `t` of `ata` and lose `ATA` (review of #1274, P2-1).
#[test]
fn a_root_the_deleted_segment_comes_from_through_an_earlier_rule_is_found() {
    let grammar = std::sync::Arc::new(pg_grammar::load(PINNED_CLOSURE).unwrap());
    assert_eq!(root_ids(&grammar, "aa", true), ["ADA", "ATA"]);
}

/// `p -> b` in the root's stratum, `b -> 0` in the next: `apa` surfaces as `aa` and `aba` too. The pin of the outer deletion (`b`) is dropped when the inner stratum is analysed, so the root `apa` is looked up unpinned (review of #1274, P2-1).
#[test]
fn a_root_of_an_inner_stratum_is_not_limited_by_the_outer_stratums_pin() {
    let grammar = std::sync::Arc::new(pg_grammar::load(PINNED_OUTER_STRATUM).unwrap());
    assert_eq!(root_ids(&grammar, "aa", true), ["ABA", "APA"]);
}

/// One simultaneous rule deletes `a` after `p` before `a` and `a` after `a` before `k`, so the root `paak` loses both `a` at once and surfaces as `pk`; each `a` is the other's context, so no single restored `a` recovers it. The joint pass puts back the pair (suite fixture `convergent-deletion-optional-reduplication`, cell `xsub`: `pk` spelled `êé`, its control `pak` `êæé`; PanGloss#1135, sillsdev/machine#679).
#[test]
fn two_subrules_that_each_need_the_others_deleted_segment_are_undone_together() {
    let cell = pg_conformance_fixtures::SuiteCell {
        case: "convergent-deletion-optional-reduplication",
        suffix: "xsub",
        letters: &[],
    };
    let grammar = std::sync::Arc::new(cell.load_grammar());
    for default in [true, false] {
        assert_eq!(root_ids(&grammar, "êé", default), ["PAAK_xsub"]);
        assert_eq!(
            root_ids(&grammar, "êæé", default),
            ["PAAAK_xsub", "PAK_xsub"]
        );
    }
}
