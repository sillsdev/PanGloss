//! The "ti"/"taai" probe grammars: with the default (deletion star, divergence 141) `ti` reads as `taai` whatever else is in the grammar; off, an unrelated rule's optional node gives `a -> 0 / t _ V` a second position (hc.dll).

use pg_parse::Morpher;

const ONE_RULE: &str = include_str!("data/deletion-unapplication/ti-one-rule.xml");
const WITH_UNRELATED: &str = include_str!("data/deletion-unapplication/ti-with-unrelated-rule.xml");

/// The root morpheme ids "ti" analyses to, sorted.
fn roots_of(xml: &str, word: &str, delreapps: u32, prune: bool) -> Vec<String> {
    let mut grammar = pg_grammar::load(xml).expect("probe grammar loads");
    grammar.deletion_reapplications = delreapps;
    let morpher =
        Morpher::new(&grammar, usize::MAX).with_remove_redundant_deletion_unapplications(prune);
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
    let grammar = pg_grammar::load(WITH_UNRELATED).unwrap();
    assert!(Morpher::new(&grammar, usize::MAX).remove_redundant_deletion_unapplications());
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
const ROOT_AND_AFFIX: &str = include_str!("data/deletion-star/root-and-affix.xml");
const RESTORED_COPY_NEW_SITE: &str = include_str!("data/deletion-star/restored-copy-new-site.xml");
const AFFIX_TWO_COPIES: &str = include_str!("data/deletion-star/affix-two-copies.xml");

/// The root morpheme ids of `word`'s analyses, sorted and without repeats.
fn root_ids(grammar: &pg_grammar_model::model::Grammar, word: &str, default: bool) -> Vec<String> {
    let morpher =
        Morpher::new(grammar, usize::MAX).with_remove_redundant_deletion_unapplications(default);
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
    let no_delp = pg_grammar::load(ELSEWHERE_NO_DELP).unwrap();
    assert_eq!(root_ids(&no_delp, "ip", true), ["RIPTT"]);
    assert!(
        root_ids(&no_delp, "ip", false).is_empty(),
        "hc.dll: no parse"
    );
    let with_delp = pg_grammar::load(ELSEWHERE_WITH_DELP).unwrap();
    for default in [true, false] {
        assert_eq!(root_ids(&with_delp, "i", default), ["RIPTT"]);
    }
}

/// `prHiatusI` deletes `i` after a high vowel, so `TUKI`, `TUIIKI`, `TUIIIKI` and `TUIIIIKI` all surface as `tuki`: the star finds all four at every DelReapps, where hc.dll finds one, three or four (suite fixture `deletion-reapplications`).
#[test]
fn a_run_of_deleted_vowels_is_found_whole_at_every_delreapps() {
    let fixture = pg_conformance_fixtures::require_fixture("edge-cases", "deletion-reapplications");
    let mut grammar = fixture.load_grammar();
    for (delreapps, hc_dll) in [(0, 1), (1, 3), (2, 4)] {
        grammar.deletion_reapplications = delreapps;
        assert_eq!(
            root_ids(&grammar, "tuki", true),
            ["TUIIIIKI", "TUIIIKI", "TUIIKI", "TUKI"],
            "DelReapps {delreapps}"
        );
        assert_eq!(
            root_ids(&grammar, "tuki", false).len(),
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
    let grammar = fixture.load_grammar();
    assert_eq!(root_ids(&grammar, "bu", true), ["BU"]);
    assert!(root_ids(&grammar, "bu", false).is_empty());
}

/// Every `t` deletes, root `KAT`, suffix `T` is "t": `ka` is `KAT` alone. `KAT+T` (`katt`) would need the stem and the suffix to take deleted copies from one star at the word end, which a morphological rule matches at most once (sillsdev/machine#670, `DeletionStar_RootAndAffixDoNotShareStar`; divergence 141); hc.dll does not find it either.
#[test]
fn a_root_and_an_affix_do_not_share_a_deletion_star() {
    let grammar = pg_grammar::load(ROOT_AND_AFFIX).unwrap();
    for default in [true, false] {
        assert_eq!(root_ids(&grammar, "ka", default), ["KAT"], "{default}");
    }
}

/// C# review finding F1 (sillsdev/machine#670), behaviour pinned until the C# resolution: `delI` deletes `i` before `t i` or `k i`, all at once, so `aitiki` and `atiki` both surface as `atki`. PanGloss finds `ATIKI` and `ATKI` but not `AITIKI`: the `i` restored before `t` needs a right context `t i` made of a restored copy, and a restored copy does not create a new deletion site. hc.dll, and the off switch, give the same.
#[test]
fn restored_copies_do_not_create_new_deletion_sites() {
    let grammar = pg_grammar::load(RESTORED_COPY_NEW_SITE).unwrap();
    for default in [true, false] {
        assert_eq!(
            root_ids(&grammar, "atki", default),
            ["ATIKI", "ATKI"],
            "{default}"
        );
    }
}

/// C# review finding F2 (sillsdev/machine#670), behaviour pinned until the C# resolution: every `t` deletes and the suffix `TT` is "tt", so `KA+TT` (`katt`) surfaces as `ka` like `KA`. PanGloss finds `KA` only: a morphological rule takes at most one copy of a star, and the affix here is two deleted copies. hc.dll, and the off switch, give the same.
#[test]
fn an_affix_of_two_deleted_copies_is_not_read_from_the_stem_alone() {
    let grammar = pg_grammar::load(AFFIX_TWO_COPIES).unwrap();
    for default in [true, false] {
        assert_eq!(root_ids(&grammar, "ka", default), ["KA"], "{default}");
    }
}
