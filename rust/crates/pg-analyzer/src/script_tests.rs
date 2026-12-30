use super::*;

fn latin() -> Inventory {
    Inventory::new([
        "a", "b", "e", "i", "k", "m", "o", "p", "t", "u", "y", "c", "x", "\u{e1}",
    ])
}

fn swaps(analysis: &Analysis) -> Vec<(usize, &str, &str)> {
    analysis
        .changes
        .iter()
        .map(|c| (c.at, c.from.as_str(), c.to.as_str()))
        .collect()
}

#[test]
fn cyrillic_look_alikes_map_to_the_latin_letters() {
    // Cyrillic a e o p c x are the classic cases.
    let a = latin().analyse("\u{430}\u{435}\u{43e}\u{440}\u{441}\u{445}");
    assert_eq!(a.mapped, "aeopcx");
    assert!(a.unmapped.is_empty());
    assert_eq!(a.changes[0].from_script, "Cyrl");
    assert_eq!(a.changes[0].to_script, "Latn");
}

#[test]
fn greek_omicron_maps_to_o() {
    let a = latin().analyse("k\u{3bf}m");
    assert_eq!(swaps(&a), [(1, "\u{3bf}", "o")]);
    assert_eq!(a.changes[0].from_script, "Grek");
}

#[test]
fn an_uppercase_source_keeps_its_case() {
    let a = latin().analyse("\u{410}ta");
    assert_eq!(a.mapped, "Ata");
}

#[test]
fn a_foreign_letter_with_no_look_alike_is_listed_not_mapped() {
    let a = latin().analyse("k\u{3bb}m");
    assert!(a.changes.is_empty());
    assert_eq!(
        a.unmapped,
        [ForeignLetter {
            at: 1,
            letter: "\u{3bb}".into(),
            script: "Grek".into()
        }]
    );
    assert!(!a.has_candidate_fix());
}

#[test]
fn one_unmappable_letter_leaves_no_candidate_fix() {
    let a = latin().analyse("\u{430}\u{3bb}");
    assert_eq!(a.changes.len(), 1);
    assert!(!a.has_candidate_fix());
}

#[test]
fn a_letter_in_the_inventory_is_never_foreign() {
    // A Serbian-like inventory holds both scripts, so neither is foreign.
    let both = Inventory::new(["a", "o", "\u{430}", "\u{43e}"]);
    let a = both.analyse("\u{430}o");
    assert!(a.changes.is_empty() && a.unmapped.is_empty());
}

#[test]
fn a_same_script_look_alike_is_listed_out_of_inventory_and_left_unfixed() {
    // Latin alpha looks like a but is Latin: stays out of changes/unmapped and enters out_of_inventory.
    let a = latin().analyse("t\u{251}y");
    assert!(a.changes.is_empty() && a.unmapped.is_empty());
    assert_eq!(
        a.out_of_inventory,
        [ForeignLetter {
            at: 1,
            letter: "\u{251}".into(),
            script: "Latn".into()
        }]
    );
    assert_eq!(a.mapped, "t\u{251}y");
}

#[test]
fn an_empty_inventory_flags_nothing() {
    let none = Inventory::new([]);
    let a = none.analyse("k\u{430}m\u{3bb}");
    assert!(a.changes.is_empty() && a.unmapped.is_empty());
}

#[test]
fn at_counts_code_points_of_the_word_as_sent() {
    // NFD sent: a, combining acute, Cyrillic a. The Cyrillic letter is the third code point.
    let a = latin().analyse("a\u{301}\u{430}");
    assert_eq!(swaps(&a), [(2, "\u{430}", "a")]);
}

#[test]
fn a_precomposed_inventory_letter_is_in_the_inventory() {
    let a = latin().analyse("\u{e1}\u{430}");
    assert_eq!(swaps(&a), [(1, "\u{430}", "a")]);
}

#[test]
fn a_combining_mark_after_a_look_alike_is_kept() {
    let a = latin().analyse("\u{430}\u{301}");
    assert_eq!(a.mapped, "a\u{301}");
    assert_eq!(a.into_fix().word, "\u{e1}");
}

#[test]
fn a_precomposed_foreign_letter_maps_by_its_base_and_keeps_its_mark() {
    // Cyrillic yo is e plus a diaeresis; the inventory has e and the diaeresis.
    let inv = Inventory::new(["e", "k", "\u{308}"]);
    let a = inv.analyse("k\u{451}");
    assert_eq!(swaps(&a), [(1, "\u{451}", "\u{eb}")]);
    assert_eq!(a.mapped, "ke\u{308}");
    assert_eq!(a.into_fix().word, "k\u{eb}");
}

fn tamil() -> Inventory {
    Inventory::new(["\u{b95}", "\u{bae}", "\u{bb2}", "\u{bbe}", "\u{bcd}"])
}

#[test]
fn a_latin_word_in_a_tamil_inventory_is_wholly_another_script() {
    assert!(tamil().analyse("hello").wholly_other_script());
}

#[test]
fn a_tamil_word_in_a_latin_inventory_is_wholly_another_script() {
    assert!(latin()
        .analyse("\u{b95}\u{bae}\u{bb2}")
        .wholly_other_script());
}

#[test]
fn a_word_mixing_scripts_is_not_wholly_another() {
    assert!(!tamil().analyse("\u{b95}x\u{bae}").wholly_other_script());
    assert!(!latin().analyse("k\u{3bb}m").wholly_other_script());
}

#[test]
fn digits_and_punctuation_neither_make_a_word_other_nor_save_it() {
    assert!(!latin().analyse("123").wholly_other_script());
    assert!(!latin().analyse("12-3").wholly_other_script());
    // Common characters beside a foreign word do not stop it being wholly another script.
    assert!(latin()
        .analyse("\u{3bb}\u{3bf}\u{3b3}-12")
        .wholly_other_script());
    // Common characters beside an own-script letter keep it ours.
    assert!(!latin().analyse("k1").wholly_other_script());
}

#[test]
fn a_word_of_only_marks_is_not_another_script() {
    assert!(!latin().analyse("\u{301}\u{323}").wholly_other_script());
}

#[test]
fn a_whole_word_of_look_alikes_is_left_to_the_fix_path() {
    // Every letter swaps, so a swap decides it; only a word with a letter that swaps to nothing is other-script.
    assert!(!latin()
        .analyse("\u{430}\u{435}\u{43e}")
        .wholly_other_script());
    assert!(latin()
        .analyse("\u{43f}\u{440}\u{438}")
        .wholly_other_script());
}

#[test]
fn a_letter_shared_with_the_inventory_script_is_not_another_script() {
    // U+11303 is Grantha by Script but its Script_Extensions include Tamil, so in a Tamil inventory it is one of the language's scripts.
    assert!(!tamil().analyse("\u{11303}").wholly_other_script());
    // In a Latin inventory the same letter is another script.
    assert!(latin().analyse("\u{11303}").foreign_letters > 0);
}

#[test]
fn same_script_out_of_inventory_letters_keep_own_letters_and_report_positions() {
    // Synthetic Latin inventory omitting c, q, x.
    let latin_subset = Inventory::new(["a", "b", "d", "e", "i", "k", "m", "o", "p", "t", "u"]);
    let kaca = latin_subset.analyse("kacac");
    assert!(kaca.changes.is_empty() && kaca.unmapped.is_empty());
    assert!(!kaca.wholly_other_script());
    assert_eq!(
        kaca.out_of_inventory,
        [
            ForeignLetter {
                at: 2,
                letter: "c".into(),
                script: "Latn".into(),
            },
            ForeignLetter {
                at: 4,
                letter: "c".into(),
                script: "Latn".into(),
            },
        ]
    );
    let nfd = latin_subset.analyse("a\u{301}qx");
    assert_eq!(
        nfd.out_of_inventory,
        [
            ForeignLetter {
                at: 2,
                letter: "q".into(),
                script: "Latn".into(),
            },
            ForeignLetter {
                at: 3,
                letter: "x".into(),
                script: "Latn".into(),
            },
        ]
    );
}

#[test]
fn encoding_defects_are_detected_without_nfkc_and_excluded_from_letter_lists() {
    let a = latin().analyse("k\u{fb01}m\u{fffd}\u{0007}");
    assert!(a.changes.is_empty());
    assert!(a.unmapped.is_empty());
    assert!(a.out_of_inventory.is_empty());
    assert_eq!(a.mapped, "k\u{fb01}m\u{fffd}\u{0007}");
    assert_eq!(
        a.encoding_defects,
        [
            EncodingDefect {
                at: 1,
                character: "\u{fb01}".into(),
                kind: EncodingDefectKind::CompatibilityLigature,
            },
            EncodingDefect {
                at: 3,
                character: "\u{fffd}".into(),
                kind: EncodingDefectKind::ReplacementChar,
            },
            EncodingDefect {
                at: 4,
                character: "\u{0007}".into(),
                kind: EncodingDefectKind::ControlChar,
            },
        ]
    );
    // Hebrew presentation form in FB1D..=FB4F is caught before NFD decomposition.
    let heb = latin().analyse("\u{fb21}");
    assert!(heb.unmapped.is_empty() && heb.out_of_inventory.is_empty());
    assert_eq!(
        heb.encoding_defects,
        [EncodingDefect {
            at: 0,
            character: "\u{fb21}".into(),
            kind: EncodingDefectKind::CompatibilityLigature,
        }]
    );
}

#[test]
fn encoding_defects_alone_or_with_foreign_letters_follow_own_script_rules() {
    // A Latin ligature beside a Greek letter keeps the word in Latin, not other-script.
    assert!(!latin().analyse("\u{fb01}\u{3bb}").wholly_other_script());
    // A Latin ligature or replacement character alone never flips a Tamil word to other-script.
    assert!(!tamil().analyse("\u{fb01}").wholly_other_script());
    assert!(!tamil().analyse("\u{fffd}").wholly_other_script());
    // An empty inventory still reports encoding defects while leaving letter lists empty.
    let empty = Inventory::new([]);
    let a = empty.analyse("\u{fb01}a\u{fffd}\u{0000}");
    assert!(a.changes.is_empty() && a.unmapped.is_empty() && a.out_of_inventory.is_empty());
    assert_eq!(a.encoding_defects.len(), 3);
    assert_eq!(a.encoding_defects[2].kind, EncodingDefectKind::ControlChar);
}

#[test]
fn bcp47_script_subtags_expand_composite_and_ignore_unknown_or_private() {
    assert_eq!(scripts_from_bcp47("sr-Latn"), [Script::Latin]);
    assert_eq!(scripts_from_bcp47("en-latn-US"), [Script::Latin]);
    assert_eq!(scripts_from_bcp47("zh-Hans-CN"), [Script::Han]);
    assert_eq!(scripts_from_bcp47("zh-cmn-Hant"), [Script::Han]);
    assert_eq!(
        scripts_from_bcp47("zh-Hanb"),
        [Script::Han, Script::Bopomofo]
    );
    assert_eq!(
        scripts_from_bcp47("ja-Jpan"),
        [Script::Han, Script::Hiragana, Script::Katakana]
    );
    assert_eq!(
        scripts_from_bcp47("ja-Hrkt"),
        [Script::Hiragana, Script::Katakana]
    );
    assert_eq!(scripts_from_bcp47("ko-Kore"), [Script::Hangul, Script::Han]);
    // Bare language, region-only, private-use, non-real, and post-region/variant codes return empty.
    for tag in [
        "en",
        "en-US",
        "en-US-Latn",
        "es-419-Latn",
        "sl-rozaj-Latn",
        "de-1996-Latn",
        "en-x-latn",
        "x-Latn",
        "-Latn",
        "hawaa-aaa-Latn",
        "zh-aaa-bbb-ccc-ddd-Hant",
        "xx-Zyyy",
        "xx-Zzzz",
        "xx-Qaaa",
        "Latn",
    ] {
        assert!(scripts_from_bcp47(tag).is_empty(), "{tag}");
    }
    assert_eq!(scripts_from_bcp47("zh-aaa-bbb-ccc-Hant"), [Script::Han]);
}

#[test]
fn dictionary_wholly_other_script_rejects_mixed_and_empty_sets() {
    let latn: HashSet<Script> = [Script::Latin].into_iter().collect();
    assert!(foreign_if_wholly_other_script("\u{3bb}\u{3bf}\u{3b3}-12", &latn).is_some());
    assert!(foreign_if_wholly_other_script("a\u{3bb}", &latn).is_none());
    assert!(foreign_if_wholly_other_script("123", &latn).is_none());
    assert!(foreign_if_wholly_other_script("\u{301}", &latn).is_none());
    assert!(foreign_if_wholly_other_script("\u{fb01}", &latn).is_none());
    assert!(foreign_if_wholly_other_script("\u{fb01}\u{3bb}", &latn).is_none());
    assert!(foreign_if_wholly_other_script("\u{3bb}", &HashSet::new()).is_none());
}

#[test]
fn a_counted_script_is_one_the_foreign_word_check_finds_in_the_letter() {
    // `sole_script` reads the letter and `foreign_if_wholly_other_script` its base: a counted script must never read as other.
    for c in '\0'..=char::MAX {
        if let Some(script) = sole_script(c) {
            let known = HashSet::from([script]);
            assert!(
                foreign_if_wholly_other_script(&c.to_string(), &known).is_none(),
                "U+{:04X}",
                u32::from(c)
            );
        }
    }
}

#[test]
fn a_letter_several_scripts_share_adds_no_script() {
    // U+02BC, the modifier apostrophe, lists Cyrillic among its scripts.
    let inventory = Inventory::new(["k", "o", "t", "a", "\u{2bc}"]);
    let a = inventory.analyse("k\u{43e}t\u{2bc}a");
    assert_eq!(swaps(&a), [(1, "\u{43e}", "o")]);
    assert_eq!(a.changes[0].from_script, "Cyrl");
    assert!(a.out_of_inventory.is_empty());
    assert!(inventory.analyse("k\u{2bc}ot").changes.is_empty());
}

#[test]
fn an_inventory_of_one_script_beside_a_shared_letter_still_holds_its_script() {
    let cyrillic = Inventory::new(["\u{43a}", "\u{43e}", "\u{442}", "\u{2bc}"]);
    // A Cyrillic letter the inventory does not list is out of inventory, not foreign.
    let a = cyrillic.analyse("\u{43c}\u{43e}\u{2bc}");
    assert!(a.changes.is_empty() && a.unmapped.is_empty());
    assert_eq!(a.out_of_inventory.len(), 1);
    let both = Inventory::new(["k", "\u{43e}", "\u{2bc}"]);
    let a = both.analyse("m\u{43c}");
    assert!(a.changes.is_empty() && a.unmapped.is_empty());
    assert_eq!(a.out_of_inventory.len(), 2);
}

#[test]
fn an_inventory_of_shared_letters_only_is_not_empty() {
    assert!(!Inventory::new(["\u{2bc}"]).is_empty());
}
