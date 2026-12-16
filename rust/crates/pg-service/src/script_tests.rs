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
fn a_same_script_look_alike_is_left_alone() {
    // Latin alpha looks like a but is Latin: stays out of both lists.
    let a = latin().analyse("t\u{251}y");
    assert!(a.changes.is_empty() && a.unmapped.is_empty());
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
