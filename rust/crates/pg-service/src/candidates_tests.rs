use std::collections::HashSet;

use super::*;

fn alphabet(entries: &[&str]) -> Alphabet {
    Alphabet::new(entries.iter().copied())
}

fn words(c: &[Candidate]) -> Vec<&str> {
    c.iter().map(|c| c.word.as_str()).collect()
}

#[test]
fn units_keep_a_base_with_its_marks() {
    let nfd = "e\u{301}a\u{323}\u{301}b";
    assert_eq!(units(nfd), ["e\u{301}", "a\u{323}\u{301}", "b"]);
    assert!(units("").is_empty());
}

#[test]
fn the_alphabet_is_lowercase_nfd_units_without_bare_marks() {
    let a = alphabet(&["A", "\u{e9}", "ng", "\u{301}", " "]);
    assert_eq!(a.units, ["a", "e\u{301}", "g", "n"]);
    assert_eq!(a.by_base[&'e'], ["e\u{301}"]);
}

#[test]
fn case_candidates_come_first_and_the_word_is_never_its_own_candidate() {
    let a = alphabet(&["k", "i"]);
    let (c, capped) = tier0("kiki", &a);
    assert!(!capped);
    assert_eq!(words(&c)[..1], ["Kiki"]);
    assert!(c.iter().all(|c| c.word != "kiki"));
    let (c, _) = tier0("Kiki", &a);
    assert_eq!(
        c[0],
        Candidate {
            word: "kiki".into(),
            kind: Kind::Case,
            edits: 0
        }
    );
}

#[test]
fn diacritics_are_stripped_and_restored_over_nfd_bases() {
    let a = alphabet(&["k", "i", "t", "a", "b", "u", "\u{e1}", "\u{ed}"]);
    // Typed with a stray mark: stripping gives the bare word, restoring gives the marked variants.
    let (c, capped) = tier0("kita\u{300}bu", &a);
    assert!(!capped);
    let got = words(&c);
    assert!(got.contains(&"kitabu"), "{got:?}");
    assert!(got.contains(&"kita\u{301}bu"), "{got:?}");
    assert!(
        got.contains(&"ki\u{301}tabu") || got.contains(&"ki\u{301}ta\u{301}bu"),
        "{got:?}"
    );
    assert!(c.iter().all(|c| c.kind != Kind::Edit && c.edits == 0));
    // Fewest changed letters first: every one-letter variant precedes every two-letter variant.
    let first_double = got.iter().position(|w| *w == "ki\u{301}ta\u{301}bu");
    let single = got.iter().position(|w| *w == "kita\u{301}bu").unwrap();
    assert!(first_double.is_none_or(|d| single < d));
}

#[test]
fn a_combining_mark_is_never_edited_alone() {
    let a = alphabet(&["a", "e\u{301}", "b"]);
    let row = units("e\u{301}a");
    for w in edit1(&row, &a) {
        let u = units(&w);
        assert!(
            u.iter().all(|unit| !is_mark(base_of(unit))),
            "{w:?} holds a unit that starts with a bare mark"
        );
    }
    // Deleting the marked unit removes base and mark together.
    assert!(edit1(&row, &a).contains(&"a".to_string()));
    assert!(!edit1(&row, &a).contains(&"e\u{301}\u{301}a".to_string()));
}

#[test]
fn edit_one_deletes_inserts_substitutes_and_transposes() {
    let a = alphabet(&["a", "b", "c"]);
    let e = edit1(&units("ab"), &a);
    for expected in ["ba", "a", "b", "cb", "ac", "cab", "abc", "bab"] {
        assert!(
            e.contains(&expected.to_string()),
            "{expected} missing from {e:?}"
        );
    }
    // A same-base unit is a diacritic variant, not a substitution; the word itself is not an edit.
    assert!(!e.contains(&"ab".to_string()));
    // Transpositions come first, so the likeliest typo leads.
    assert_eq!(e[0], "ba");
}

#[test]
fn tiers_do_not_repeat_each_other() {
    let a = alphabet(&["a", "b", "c"]);
    let (t0, _) = tier0("ab", &a);
    let mut seen: HashSet<String> = t0.iter().map(|c| c.word.clone()).collect();
    seen.insert("ab".to_string());
    let t1 = tier1("ab", &a, &mut seen);
    assert_eq!(t1.len(), t1.iter().collect::<HashSet<_>>().len());
    let t2: Vec<String> = Tier2::new(&t1, &a, seen.clone()).collect();
    assert!(!t2.is_empty());
    assert!(t2.iter().all(|w| !t1.contains(w) && w != "ab"));
    assert_eq!(t2.len(), t2.iter().collect::<HashSet<_>>().len());
    // "bb"+... reachable in two edits: a to b then b to c.
    assert!(t2.contains(&"bc".to_string()));
}

#[test]
fn tier_two_is_lazy() {
    let a = alphabet(&["a", "b", "c", "d", "e", "f"]);
    let mut seen = HashSet::new();
    let t1 = tier1("abcdef", &a, &mut seen);
    let mut t2 = Tier2::new(&t1, &a, seen);
    let first: Vec<String> = t2.by_ref().take(5).collect();
    assert_eq!(first.len(), 5);
    assert!(
        t2.next < t1.len() / 2,
        "only the first parents were expanded"
    );
}

#[test]
fn the_diacritic_cap_cuts_and_says_so() {
    let marks: Vec<String> = ('a'..='z')
        .flat_map(|c| ["\u{300}", "\u{301}", "\u{302}", "\u{303}"].map(|m| format!("{c}{m}")))
        .collect();
    let a = Alphabet::new(marks.iter().map(String::as_str));
    let (c, capped) = tier0("abcdefghij", &a);
    assert!(capped);
    assert_eq!(c.len(), DIACRITIC_CAP);
    let (_, small) = tier0("ab", &alphabet(&["a", "b"]));
    assert!(!small);
}

#[test]
fn combining_marks_survive_nfc_input() {
    // A precomposed word is read as its NFD units.
    let a = alphabet(&["a", "\u{e9}", "b"]);
    let (c, _) = tier0("\u{e9}b", &a);
    assert!(words(&c).contains(&"eb"), "{:?}", words(&c));
}

/// Damerau-Levenshtein over units (an adjacent swap is one edit, as edit 1 makes it).
fn distance(a: &str, b: &str) -> usize {
    let (a, b): (Vec<&str>, Vec<&str>) = (units(a), units(b));
    let mut d = vec![vec![0usize; b.len() + 1]; a.len() + 1];
    for (i, row) in d.iter_mut().enumerate() {
        row[0] = i;
    }
    for (j, cell) in d[0].iter_mut().enumerate() {
        *cell = j;
    }
    for i in 1..=a.len() {
        for j in 1..=b.len() {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            d[i][j] = (d[i - 1][j] + 1)
                .min(d[i][j - 1] + 1)
                .min(d[i - 1][j - 1] + cost);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                d[i][j] = d[i][j].min(d[i - 2][j - 2] + 1);
            }
        }
    }
    d[a.len()][b.len()]
}

#[test]
fn the_tiers_come_in_order_case_and_diacritic_then_all_of_edit_one_then_edit_two() {
    let a = alphabet(&["k", "i", "e\u{301}", "m"]);
    let word = "kem";
    let (zero, _) = tier0(word, &a);
    assert!(zero.iter().all(|c| c.edits == 0 && c.kind != Kind::Edit));
    let mut seen: HashSet<String> = zero.iter().map(|c| c.word.clone()).collect();
    seen.insert(word.to_string());
    let one = tier1(word, &a, &mut seen);
    assert!(!one.is_empty());
    assert!(one.iter().all(|w| distance(w, word) == 1), "{one:?}");
    let two: Vec<String> = Tier2::new(&one, &a, seen).collect();
    assert!(!two.is_empty());
    // a tier-2 word is none of the earlier tiers' words and is two edits from the word
    assert!(two
        .iter()
        .all(|w| !one.contains(w) && zero.iter().all(|c| &c.word != w) && w != word));
    // and each is one edit from some edit-1 word, which is how the tier makes them
    assert!(
        two.iter().all(|w| one.iter().any(|p| distance(p, w) == 1)),
        "{two:?}"
    );
    // completeness: every one-edit word over the alphabet is in tier 1, and every edit of a tier-1 word is in tier 1 or 2
    let letters: Vec<&str> = a.units.iter().map(String::as_str).collect();
    let lowered = lower_nfd(word);
    let base = units(&lowered);
    let mut expected: Vec<String> = Vec::new();
    for at in 0..=base.len() {
        for l in &letters {
            let mut row = base.clone();
            row.insert(at, *l);
            expected.push(row.concat());
        }
    }
    for at in 0..base.len() {
        let mut row = base.clone();
        row.remove(at);
        expected.push(row.concat());
        for l in &letters {
            let mut row = base.clone();
            row[at] = *l;
            expected.push(row.concat());
        }
        if at + 1 < base.len() {
            let mut row = base.clone();
            row.swap(at, at + 1);
            expected.push(row.concat());
        }
    }
    for e in expected {
        let earlier = e == word || zero.iter().any(|c| c.word == e);
        assert!(earlier || one.contains(&e), "tier 1 lacks {e:?}");
    }
    for parent in &one {
        let row = units(parent);
        for at in 0..row.len() {
            let mut gone = row.clone();
            gone.remove(at);
            let w = gone.concat();
            let known = w == word || zero.iter().any(|c| c.word == w) || one.contains(&w);
            assert!(known || two.contains(&w), "tier 2 lacks {w:?}");
        }
    }
}
