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
    // Kannada ೋ (U+0CCB) decomposes into three NFD pieces (0CC6+0CC2+0CD5) that stay one unit.
    assert_eq!(
        units("\u{c95}\u{cc6}\u{cc2}\u{cd5}"),
        ["\u{c95}", "\u{cc6}\u{cc2}\u{cd5}"]
    );
}

#[test]
fn the_alphabet_is_lowercase_nfd_units_without_bare_marks() {
    let a = alphabet(&["A", "\u{e9}", "ng", "\u{301}", " "]);
    assert_eq!(a.units, ["a", "e\u{301}", "g", "n"]);
    assert_eq!(a.by_base["e"], ["e\u{301}"]);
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
            edits: 0,
            cost: 0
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
    let lowered = lower_nfd(word, None);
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

mod costed_pool {
    use std::collections::HashSet;

    use super::*;
    use crate::cost_table::{CostTableWire, CostTables};

    fn table(json: serde_json::Value) -> std::sync::Arc<crate::cost_table::CostTable> {
        let wire: CostTableWire = serde_json::from_value(json).unwrap();
        CostTables::default().get(&wire).unwrap()
    }

    fn base() -> serde_json::Value {
        serde_json::json!({"schema": "pangloss.costTable", "schemaVersion": 1, "id": "t", "version": "1", "source": "user"})
    }

    fn pool(
        word: &str,
        table: &crate::cost_table::CostTable,
        max_cost: Option<u64>,
        max_edits: u8,
    ) -> Vec<Candidate> {
        let a = alphabet(&["a", "b", "c", "d"]);
        costed(
            word,
            &a,
            &HashSet::new(),
            table,
            CostLimits {
                max_cost,
                max_edits,
                cap: MAX_COSTED_CANDIDATES,
                work: None,
            },
            &mut || false,
        )
        .candidates
    }

    #[test]
    fn the_pool_is_sorted_by_tier_then_cost_then_form_and_costs_are_the_sum_of_the_edits() {
        let mut json = base();
        json["sub"] = serde_json::json!({"b": {"a": 0.25}});
        let t = table(json);
        let got = pool("ac", &t, None, 2);
        assert!(got
            .windows(2)
            .all(|w| (w[0].tier(), w[0].cost, &w[0].word) <= (w[1].tier(), w[1].cost, &w[1].word)));
        // "bc": a typed for b, 0.25. "bd": that and c typed for d would cost 1.25; "bc" has a cheaper single path.
        assert_eq!(
            (got[0].word.as_str(), got[0].cost, got[0].edits),
            ("bc", 250_000, 1)
        );
        let swapped = got.iter().find(|c| c.word == "ca").unwrap();
        assert_eq!((swapped.cost, swapped.edits), (800_000, 1));
        let two = got.iter().find(|c| c.word == "bd").unwrap();
        assert_eq!((two.cost, two.edits), (1_250_000, 2));
    }

    #[test]
    fn a_cheap_edit_2_word_never_outranks_an_expensive_edit_1_word() {
        let mut json = base();
        json["del"] = serde_json::json!({"d": 0.1});
        json["defaultCosts"] =
            serde_json::json!({"sub": 5.0, "del": 5.0, "ins": 5.0, "trans": 5.0});
        let t = table(json);
        let got = pool("ac", &t, None, 2);
        let at = |w: &str| got.iter().position(|c| c.word == w).unwrap();
        // "a" drops c (5.0, one edit); "addc" adds two d (0.2, two edits). Pooled by cost, addc came first; by tier it is after every edit-1 word.
        let (edit_1, edit_2) = (&got[at("a")], &got[at("addc")]);
        assert_eq!((edit_1.edits, edit_2.edits), (1, 2));
        assert!(edit_2.cost < edit_1.cost);
        assert!(at("addc") > at("a"));
        let last_edit_1 = got.iter().rposition(|c| c.edits == 1).unwrap();
        let first_edit_2 = got.iter().position(|c| c.edits == 2).unwrap();
        assert!(last_edit_1 < first_edit_2);
    }

    #[test]
    fn max_cost_composes_with_the_tiers() {
        let mut json = base();
        json["del"] = serde_json::json!({"d": 0.1});
        json["defaultCosts"] =
            serde_json::json!({"sub": 5.0, "del": 5.0, "ins": 5.0, "trans": 5.0});
        let t = table(json);
        // A ceiling of 1.0 drops the expensive edit-1 words, keeps the cheap edit-1 and edit-2 ones, edit-1 first.
        let got = pool("ac", &t, Some(1_000_000), 2);
        assert!(got.iter().all(|c| c.cost <= 1_000_000));
        assert!(got.iter().any(|c| c.edits == 1) && got.iter().any(|c| c.edits == 2));
        assert!(got.windows(2).all(|w| w[0].edits <= w[1].edits));
        assert!(got.iter().all(|c| c.word != "a"));
    }

    #[test]
    fn a_word_two_cheap_edits_reach_keeps_one_edit_and_the_lower_cost() {
        let mut json = base();
        json["ins"] = serde_json::json!({"c": 0.1});
        json["del"] = serde_json::json!({"d": 0.1});
        json["defaultCosts"] = serde_json::json!({"sub": 5.0});
        let t = table(json);
        // "ad" is one substitution from "ac" (5.0), or an extra c dropped and a missing d added (0.2).
        let ad = pool("ac", &t, None, 2)
            .into_iter()
            .find(|c| c.word == "ad")
            .unwrap();
        assert_eq!((ad.edits, ad.cost), (1, 200_000));
    }

    #[test]
    fn max_cost_drops_candidates_over_it_before_the_edit_2_pool_is_built() {
        let t = table(base());
        let all = pool("ab", &t, None, 2);
        let cut = pool("ab", &t, Some(1_000_000), 2);
        assert!(cut.iter().all(|c| c.cost <= 1_000_000 && c.edits == 1));
        assert!(cut.len() < all.len());
        let swap_only = pool("ab", &t, Some(800_000), 2);
        assert_eq!(
            swap_only
                .iter()
                .map(|c| c.word.as_str())
                .collect::<Vec<_>>(),
            ["ba"]
        );
    }

    #[test]
    fn max_edits_one_makes_no_edit_2_candidates() {
        let t = table(base());
        assert!(pool("ab", &t, None, 1).iter().all(|c| c.edits == 1));
        assert!(pool("ab", &t, None, 2).iter().any(|c| c.edits == 2));
    }

    #[test]
    fn a_stop_during_generation_keeps_edit_1_whole_and_the_edit_2_made_so_far() {
        let t = table(base());
        let a = alphabet(&["a", "b", "c", "d"]);
        let limits = |max_edits| CostLimits {
            max_cost: None,
            max_edits,
            cap: MAX_COSTED_CANDIDATES,
            work: None,
        };
        let whole = costed("abc", &a, &HashSet::new(), &t, limits(1), &mut || false);
        let at_once = costed("abc", &a, &HashSet::new(), &t, limits(2), &mut || true);
        assert!(at_once.stopped && !at_once.capped);
        assert_eq!(at_once.candidates.len(), whole.candidates.len());
        let mut calls = 0;
        let some = costed("abc", &a, &HashSet::new(), &t, limits(2), &mut || {
            calls += 1;
            calls > 3
        });
        assert!(some.stopped);
        assert!(some.candidates.iter().any(|c| c.edits == 2));
        let full = costed("abc", &a, &HashSet::new(), &t, limits(2), &mut || false);
        assert!(some.candidates.len() < full.candidates.len());
    }

    #[test]
    fn a_work_bound_stops_edit_2_generation_at_the_same_place_every_run() {
        let t = table(base());
        let a = alphabet(&["a", "b", "c", "d"]);
        let limits = |work| CostLimits {
            max_cost: None,
            max_edits: 2,
            cap: MAX_COSTED_CANDIDATES,
            work,
        };
        let run = |work| costed("abc", &a, &HashSet::new(), &t, limits(work), &mut || false);
        let full = run(None);
        assert!(!full.work_stopped && full.generated > 100);
        let words = |pool: &CostedPool| -> Vec<String> {
            pool.candidates.iter().map(|c| c.word.clone()).collect()
        };
        let (first, again) = (run(Some(100)), run(Some(100)));
        assert!(first.work_stopped && first.stopped);
        assert_eq!(words(&first), words(&again));
        assert_eq!(first.generated, again.generated);
        assert!(first.candidates.len() < full.candidates.len());
        // Edit-1 is whole whatever the bound.
        let edit1 = |p: &CostedPool| p.candidates.iter().filter(|c| c.edits == 1).count();
        assert_eq!(edit1(&first), edit1(&full));
    }

    #[test]
    fn a_word_the_case_or_diacritic_tier_made_is_never_in_the_pool_and_no_word_repeats() {
        let t = table(base());
        let a = alphabet(&["a", "b", "c", "d"]);
        let (zero, _) = tier0("Abc", &a);
        assert!(zero.iter().any(|c| c.word == "abc"));
        let mut seen: HashSet<String> = zero.iter().map(|c| c.word.clone()).collect();
        seen.insert("abc".to_string());
        for max_edits in [1, 2] {
            let pool = costed(
                "Abc",
                &a,
                &seen,
                &t,
                CostLimits {
                    max_cost: None,
                    max_edits,
                    cap: MAX_COSTED_CANDIDATES,
                    work: None,
                },
                &mut || false,
            );
            let words: HashSet<&str> = pool.candidates.iter().map(|c| c.word.as_str()).collect();
            assert_eq!(words.len(), pool.candidates.len(), "each word once");
            assert!(
                words.iter().all(|w| !seen.contains(*w)),
                "tier 0 keeps its words"
            );
        }
    }

    #[test]
    fn the_cap_keeps_the_cheapest_edit_2_candidates_and_the_same_ones_every_time() {
        let mut json = base();
        json["sub"] = serde_json::json!({"b": {"a": 0.1}, "c": {"b": 0.1}});
        let t = table(json);
        let a = alphabet(&["a", "b", "c", "d", "e"]);
        let run = |cap| {
            costed(
                "abc",
                &a,
                &HashSet::new(),
                &t,
                CostLimits {
                    max_cost: None,
                    max_edits: 2,
                    cap,
                    work: None,
                },
                &mut || false,
            )
        };
        let full = run(usize::MAX);
        let two = |p: &CostedPool| -> Vec<(u64, String)> {
            p.candidates
                .iter()
                .filter(|c| c.edits == 2)
                .map(|c| (c.cost, c.word.clone()))
                .collect()
        };
        let all = two(&full);
        assert!(all.len() > 10 && !full.capped);
        let cut = run(10);
        assert!(cut.capped);
        assert_eq!(two(&cut), all[..10], "the 10 cheapest by (cost, form)");
        for _ in 0..5 {
            assert_eq!(two(&run(10)), two(&cut));
        }
        let one = |p: &CostedPool| p.candidates.iter().filter(|c| c.edits == 1).count();
        assert_eq!(one(&cut), one(&full), "edit-1 is never cut");
    }

    #[test]
    fn ins_del_sub_and_trans_read_the_typists_direction() {
        let mut json = base();
        json["ins"] = serde_json::json!({"c": 0.11});
        json["del"] = serde_json::json!({"d": 0.22});
        json["sub"] = serde_json::json!({"a": {"b": 0.33}});
        json["trans"] = serde_json::json!({"b": {"a": 0.44}});
        let t = table(json);
        let got = pool("ab", &t, None, 1);
        let cost = |w: &str| got.iter().find(|c| c.word == w).map(|c| c.cost);
        // Typed "ab" and meant "b": an extra a, which ins prices (a is unlisted: default).
        assert_eq!(cost("b"), Some(1_000_000));
        // Meant "abd", dropped d: del[d].
        assert_eq!(cost("abd"), Some(220_000));
        // Meant "aa", typed b for a: sub[a][b].
        assert_eq!(cost("aa"), Some(330_000));
        // Meant "ba", typed "ab": trans[b][a].
        assert_eq!(cost("ba"), Some(440_000));
        // A missing c is del[c] (unlisted here), not ins[c].
        assert_eq!(cost("abc"), Some(1_000_000));
    }

    #[test]
    fn lazy_costed_tier2_expands_only_needed_parents_and_matches_eager_order() {
        let mut json = base();
        json["defaultCosts"] =
            serde_json::json!({"sub": 1.0, "ins": 0.6, "del": 0.6, "trans": 0.8});
        json["sub"] = serde_json::json!({"b": {"a": 0.2}, "c": {"b": 0.2}});
        let t = table(json);
        let a = alphabet(&["a", "b", "c", "d", "e", "f"]);
        let seen = HashSet::from(["abc".to_string()]);
        let edit1 = costed_edit1("abc", &a, &seen, &t, None);
        let total_parents = edit1.parents.len();
        let mut stop = || false;
        let mut tier2 = CostedTier2::new(
            &a,
            &t,
            &seen,
            edit1.one,
            edit1.parents,
            None,
            MAX_COSTED_CANDIDATES,
            None,
            &mut stop,
        );
        let first_one: Vec<Candidate> = tier2.by_ref().take(1).collect();
        assert_eq!(first_one.len(), 1);
        assert!(
            tier2.next_parent < total_parents / 2,
            "lazy frontier expanded only {} of {} parents",
            tier2.next_parent,
            total_parents
        );
        let rest: Vec<Candidate> = tier2.by_ref().collect();
        let all_lazy: Vec<Candidate> = first_one.into_iter().chain(rest).collect();
        let eager: Vec<Candidate> = costed(
            "abc",
            &a,
            &seen,
            &t,
            CostLimits {
                max_cost: None,
                max_edits: 2,
                cap: MAX_COSTED_CANDIDATES,
                work: None,
            },
            &mut || false,
        )
        .candidates
        .into_iter()
        .filter(|c| c.edits == 2)
        .collect();
        assert_eq!(all_lazy, eager);
        let unique: HashSet<&str> = all_lazy.iter().map(|c| c.word.as_str()).collect();
        assert_eq!(unique.len(), all_lazy.len(), "every edit-2 candidate once");
    }

    #[test]
    fn max_candidates_in_costed_tier2_counts_unique_candidates_not_raw_emissions() {
        let mut json = base();
        // Cheap 0.5 subs vs dearer 0.6 indels and 0.8 transposes: unique counting preserves budget past duplicates.
        json["defaultCosts"] =
            serde_json::json!({"sub": 0.5, "ins": 0.6, "del": 0.6, "trans": 0.8});
        let t = table(json);
        let a = alphabet(&["a", "b", "c", "d", "e", "f"]);
        let seen = HashSet::from(["abcd".to_string()]);
        let edit1 = costed_edit1("abcd", &a, &seen, &t, None);
        let unique_e1 = edit1.one.len() as u64;
        // Budget allows `unique_e1 + 120` unique edit candidates.
        let budget = unique_e1 + 120;
        let mut stop = || false;
        let mut tier2 = CostedTier2::new(
            &a,
            &t,
            &seen,
            edit1.one,
            edit1.parents,
            None,
            MAX_COSTED_CANDIDATES,
            Some(budget),
            &mut stop,
        );
        let emitted: Vec<Candidate> = tier2.by_ref().collect();
        assert!(tier2.work_stopped && tier2.stopped);
        // Total raw lookups (edit-1 + edit-2) exceed `budget` because duplicates and re-visited edit-1 words do not burn `maxCandidates`.
        let total_raw = edit1.generated + tier2.generated;
        assert!(
            total_raw > budget,
            "raw lookups ({total_raw}) exceeded unique budget ({budget})"
        );
        assert!(emitted.len() >= 120, "emitted {} >= 120", emitted.len());
    }

    #[test]
    fn lazy_costed_tier2_emits_cheaper_path_when_higher_cost_parent_discovers_word_first() {
        let mut json = base();
        json["defaultCosts"] =
            serde_json::json!({"sub": 1.0, "ins": 1.0, "del": 1.0, "trans": 1.0});
        json["trans"] = serde_json::json!({"b": {"a": 0.1}});
        json["ins"] = serde_json::json!({"b": 0.3});
        json["del"] = serde_json::json!({"c": 0.3});
        let t = table(json);
        let a = alphabet(&["a", "b", "c"]);
        let seen = HashSet::from(["ab".to_string()]);
        let edit1 = costed_edit1("ab", &a, &seen, &t, None);
        let mut stop = || false;
        let tier2 = CostedTier2::new(
            &a,
            &t,
            &seen,
            edit1.one,
            edit1.parents,
            None,
            MAX_COSTED_CANDIDATES,
            None,
            &mut stop,
        );
        let emitted: Vec<Candidate> = tier2.collect();
        let ca: Vec<&Candidate> = emitted.iter().filter(|c| c.word == "ca").collect();
        assert_eq!(ca.len(), 1, "ca emitted once: {emitted:?}");
        assert_eq!(
            ca[0].cost, 600_000,
            "undercut path 0.3+0.3 wins over 0.1+1.0"
        );
    }
}

#[test]
fn a_letter_and_the_pieces_of_its_decomposition_are_one_unit() {
    use unicode_normalization::UnicodeNormalization;
    let nfd = |s: &str| s.nfd().collect::<String>();
    // Tamil au (U+0B94 = U+0B92 + U+0BD7) and the two-piece vowel sign U+0BCA: one unit each.
    assert_eq!(units(&nfd("\u{b94}")).len(), 1);
    assert_eq!(units(&nfd("\u{b95}\u{bca}")), ["\u{b95}", "\u{bc6}\u{bbe}"]);
    // A consonant and its virama/pulli are separate units; a vowel sign alone stays its own.
    assert_eq!(
        units("\u{b95}\u{bcd}\u{b95}\u{bbf}"),
        ["\u{b95}", "\u{bcd}", "\u{b95}", "\u{bbf}"]
    );
    // Hangul jamo stay letters.
    assert_eq!(units(&nfd("\u{d55c}")).len(), 3);
}

#[test]
fn standalone_virama_enters_alphabet_without_compound_pulli_units() {
    let plain = Alphabet::new(["\u{b95}", "\u{baa}", "\u{bcd}", "\u{301}"]);
    assert_eq!(plain.unit_count(), 3);
    assert!(plain.unit_list().contains(&"\u{bcd}".to_string()));
    assert!(!plain.unit_list().contains(&"\u{301}".to_string()));
    let attested = Alphabet::with_attested(
        ["\u{b95}", "\u{baa}", "\u{bcd}"],
        ["\u{b95}\u{baa}\u{bcd}\u{baa}"],
    );
    assert_eq!(attested.unit_count(), 3);
    assert!(attested.attested_list().is_empty());
    let from_form =
        Alphabet::with_attested(["\u{b95}", "\u{baa}"], ["\u{b95}\u{baa}\u{bcd}\u{baa}"]);
    assert_eq!(from_form.unit_count(), 3);
    assert_eq!(from_form.attested_list(), ["\u{bcd}"]);
}

#[test]
fn attested_units_come_after_every_candidate_the_listed_letters_make() {
    let listed = Alphabet::new(["a", "b", "t"]);
    let attested = Alphabet::with_attested(["a", "b", "t"], ["t\u{301}", "b\u{323}"]);
    let row = units("bat");
    let small = edit1(&row, &listed);
    let large = edit1(&row, &attested);
    let kept: Vec<&String> = large
        .iter()
        .filter(|w| !w.contains('\u{301}') && !w.contains('\u{323}'))
        .collect();
    assert_eq!(kept, small.iter().collect::<Vec<_>>());
    let first_extra = large
        .iter()
        .position(|w| w.contains('\u{301}') || w.contains('\u{323}'))
        .unwrap();
    assert!(
        first_extra >= small.len(),
        "{first_extra} < {}",
        small.len()
    );
}

#[test]
fn attested_units_do_not_change_the_case_and_diacritic_tier() {
    let entries = [
        "k", "\u{b95}", "\u{baa}", "\u{bb2}", "\u{bcd}", "e", "e\u{301}",
    ];
    let listed = Alphabet::new(entries);
    let attested = Alphabet::with_attested(
        entries,
        ["\u{b95}\u{baa}\u{bcd}\u{baa}\u{bb2}\u{bcd}", "k\u{323}"],
    );
    for word in [
        "kek",
        "\u{b95}\u{baa}\u{bcd}\u{baa}\u{bb2}",
        "\u{b95}\u{baa}\u{bb2}\u{bcd}",
        "Ke\u{301}k",
    ] {
        assert_eq!(tier0(word, &listed), tier0(word, &attested), "{word:?}");
    }
}

#[test]
fn a_pulli_is_inserted_as_its_own_edit_unit() {
    let a = Alphabet::with_attested(["\u{b95}"], ["\u{b95}\u{bcd}"]);
    let row = units("\u{b95}\u{b95}");
    let got = edit1(&row, &a);
    assert!(
        got.contains(&"\u{b95}\u{bcd}\u{b95}".to_string()),
        "{got:?}"
    );
}

#[test]
fn edit1_keeps_nfd_when_virama_meets_non_zero_ccc_mark() {
    let a = Alphabet::with_attested(["\u{b95}", "\u{bcd}", "e"], ["e\u{323}\u{302}"]);
    let row = units("\u{b95}\u{bcd}e\u{323}\u{302}");
    for w in edit1(&row, &a) {
        assert!(
            unicode_normalization::is_nfd(&w),
            "edit1 emitted non-NFD candidate: {w:?}"
        );
    }
}

const FROZEN_ENTRIES: &[&str] = &[
    "க", "ப", "ல", "வ", "ை", "ஒ", "ௗ", "ஔ", "ெ", "ொ", "ே", "ோ", "ா", "்", "a", "c", "f", "e",
    "\u{e9}", "\u{e8}", "i", "g", "s", "\u{161}", "z", "\u{17e}", "d", "\u{111}",
];
const FROZEN_WORDS: &[&str] = &[
    "\u{b95}\u{bca}\u{bb2}\u{bcd}",
    "\u{b95}\u{bcb}\u{bb2}\u{bcd}",
    "\u{b94}\u{bb5}\u{bc8}",
    "\u{b95}\u{baa}\u{bcd}\u{baa}\u{bb2}\u{bcd}",
    "caf\u{e9}",
    "\u{c1}igi",
    "\u{161}addu",
];

/// Expected `tier0` outputs: Indic virama/pulli stays preserved (#1761); Latin and Sami match main.
const FROZEN_TIER0: [&[&str]; 7] = [
    &[],
    &[],
    &[],
    &[],
    &["Cafe\u{301}", "cafe", "cafe\u{300}"],
    &["a\u{301}igi", "aigi"],
    &["S\u{30c}addu", "saddu"],
];

#[test]
fn tier0_preserves_indic_marks_and_matches_main_for_latin_and_sami() {
    let a = alphabet(FROZEN_ENTRIES);
    for (word, want) in FROZEN_WORDS.iter().zip(FROZEN_TIER0) {
        let (c, _) = tier0(word, &a);
        assert_eq!(words(&c), want, "tier 0 of {word:?}");
    }
}

#[test]
fn indic_marks_are_never_zero_cost_diacritics_in_tier0() {
    let a = alphabet(&[
        "\u{0b95}",
        "\u{0b95}\u{0bcd}",
        "\u{0bb2}",
        "\u{0bb2}\u{0bcd}",
        "\u{0bbf}",
        "\u{0bc0}",
        "\u{0bc7}",
        "\u{0bcd}",
        "e",
        "e\u{301}",
    ]);
    // Tamil கல்ி, கேல், கல்லி produce no zero-cost diacritic variants.
    for word in [
        "\u{0b95}\u{0bb2}\u{0bcd}\u{0bbf}",
        "\u{0b95}\u{0bc7}\u{0bb2}\u{0bcd}",
        "\u{0b95}\u{0bb2}\u{0bcd}\u{0bb2}\u{0bbf}",
    ] {
        let (c, _) = tier0(word, &a);
        assert!(
            c.is_empty(),
            "expected no tier0 variants for {word:?}, got {c:?}"
        );
    }
    // Inserting or deleting standalone pulli is a single edit; Latin diacritic stays in tier0.
    let e = edit1(&units("\u{b95}\u{bb2}\u{bbf}"), &a);
    assert!(
        e.contains(&"\u{b95}\u{bb2}\u{bcd}\u{bbf}".to_string()),
        "{e:?}"
    );
    let del = edit1(&units("\u{b95}\u{bb2}\u{bcd}\u{bbf}"), &a);
    assert!(
        del.contains(&"\u{b95}\u{bb2}\u{bbf}".to_string()),
        "{del:?}"
    );
    // Latin combining diacritic stays in tier0.
    let (latin, _) = tier0("cafe\u{301}", &a);
    assert!(words(&latin).contains(&"cafe"), "{latin:?}");
}

#[test]
fn a_huge_lexicon_adds_only_its_most_frequent_attested_units() {
    let forms: Vec<String> = (0..3000u32)
        .map(|i| char::from_u32(0x4E00 + i).unwrap().to_string())
        .collect();
    let last = forms[2999].clone();
    let mut all: Vec<&str> = forms.iter().map(String::as_str).collect();
    all.extend([last.as_str(); 3]);
    let a = Alphabet::with_attested(["a"], all);
    assert_eq!(a.unit_count(), 1 + ATTESTED_CAP);
    assert!(
        a.units.contains(&last),
        "the most frequent unit survives even when it sorts last"
    );
}

#[test]
fn structured_d2_covers_longswap_move_and_doubletwo() {
    let a = alphabet(&["a", "b", "c", "d"]);
    let seen = HashSet::from(["abcd".to_string()]);
    let got: HashSet<String> = structured_d2("abcd", &a, &seen, None, None)
        .into_iter()
        .map(|c| {
            assert_eq!(c.edits, 2);
            assert_eq!(c.cost, 2 * crate::cost_table::UNIT);
            c.word
        })
        .collect();
    // longswapchar: gap 1 (`cbad`, `adcb`) and gap 2 (`dbca`).
    assert!(got.contains("cbad"), "{got:?}");
    assert!(got.contains("adcb"), "{got:?}");
    assert!(got.contains("dbca"), "{got:?}");
    // movechar: left and right by 2 and 3 positions.
    assert!(got.contains("bcad"), "{got:?}");
    assert!(got.contains("bcda"), "{got:?}");
    assert!(got.contains("cabd"), "{got:?}");
    assert!(got.contains("dabc"), "{got:?}");
    // doubletwochars: doubling `ab` -> `abab` gives `abab` + `cd`.
    assert!(got.contains("ababcd"), "{got:?}");
    assert!(!got.contains("abcd"));

    // doubletwochars: collapsing `abab` -> `ab`.
    let collapsed = structured_d2("abab", &a, &HashSet::new(), None, None);
    assert!(collapsed.iter().any(|c| c.word == "ab"), "{collapsed:?}");

    // `seen` suppresses duplicates and `max_cost` prunes weighted candidates.
    let mut skip = HashSet::from(["abab".to_string(), "ab".to_string()]);
    let filtered = structured_d2("abab", &a, &skip, None, None);
    assert!(!filtered.iter().any(|c| c.word == "ab"), "{filtered:?}");
    skip.clear();
    // `CostTable::flat` is `[sub, ins, del, trans]`; deleting extra typed letters charges `ins`.
    let table = crate::cost_table::CostTable::flat([
        crate::cost_table::UNIT,
        crate::cost_table::UNIT / 4,
        crate::cost_table::UNIT,
        crate::cost_table::UNIT,
    ]);
    let cheap = structured_d2(
        "abab",
        &a,
        &skip,
        Some(&table),
        Some(crate::cost_table::UNIT),
    );
    let ab = cheap.iter().find(|c| c.word == "ab").unwrap();
    assert_eq!(ab.cost, crate::cost_table::UNIT / 2);
    assert!(!cheap.iter().any(|c| c.word == "ababab"), "{cheap:?}");
    assert!(cheap.iter().all(|c| c.cost <= crate::cost_table::UNIT));

    // Short words produce no panics and only valid doubletwochars output for len 2.
    assert!(structured_d2("", &a, &HashSet::new(), None, None).is_empty());
    assert!(structured_d2("a", &a, &HashSet::new(), None, None).is_empty());
    let two: Vec<String> = structured_d2("ab", &a, &HashSet::new(), None, None)
        .into_iter()
        .map(|c| c.word)
        .collect();
    assert_eq!(two, ["abab"]);
}

#[test]
fn confusable_candidates_handle_overlaps_mark_boundaries_and_bounds() {
    use crate::cost_table::CostTableWire;
    let a = alphabet(&["a", "b", "e", "f", "h", "p"]);
    let wire: CostTableWire = serde_json::from_value(serde_json::json!({
        "schema": "pangloss.costTable",
        "schemaVersion": 1,
        "id": "rep-edge",
        "version": "1",
        "source": "user",
        "confusables": [
            {"from": "ph", "to": "f", "cost": 0.3},
            {"from": "aa", "to": "b", "cost": 0.4},
            {"from": "a", "to": "e", "cost": 0.2}
        ]
    }))
    .unwrap();
    let table = wire.compiled().unwrap();
    let seen = HashSet::new();

    // Overlapping `aa` matches in `aaa` produce both `ba` and `ab`.
    let overlaps = confusable_candidates("aaa", &a, &seen, &table, None, None, &mut || false);
    assert!(overlaps.costs.contains_key("ba"), "{:?}", overlaps.costs);
    assert!(overlaps.costs.contains_key("ab"), "{:?}", overlaps.costs);
    assert!(!overlaps.stopped);

    // Combining mark stays attached to `a`, so `a -> e` must not rewrite `a\u{301}`.
    let marked = confusable_candidates("a\u{301}b", &a, &seen, &table, None, None, &mut || false);
    assert!(
        !marked.costs.contains_key("e\u{301}b"),
        "{:?}",
        marked.costs
    );

    // `max_unique` and `stop` bound confusable generation cleanly.
    let capped = confusable_candidates("phph", &a, &seen, &table, None, Some(1), &mut || false);
    assert!(capped.stopped && capped.work_stopped);
    assert_eq!(capped.costs.len(), 1);
    let mut stop_calls = 0usize;
    let long = "ph".repeat(40);
    let stopped = confusable_candidates(&long, &a, &seen, &table, None, None, &mut || {
        stop_calls += 1;
        true
    });
    assert!(stopped.stopped && !stopped.work_stopped);
    assert_eq!(stop_calls, 1);
}

#[test]
fn tier0_capitalizes_greek_iota_subscript_without_expanding_to_capital_iota() {
    let a = alphabet(&["\u{03b1}", "\u{03b4}", "\u{03b7}", "\u{03c2}"]);
    for (input, want) in [
        ("\u{03b1}\u{0345}", "\u{0391}\u{0345}"),
        ("\u{1fb3}", "\u{0391}\u{0345}"),
        ("\u{03b1}\u{0301}\u{0345}", "\u{0391}\u{0301}\u{0345}"),
        (
            "\u{1fb3}\u{03b4}\u{03b7}\u{03c2}",
            "\u{0391}\u{0345}\u{03b4}\u{03b7}\u{03c2}",
        ),
    ] {
        let (c, _) = tier0(input, &a);
        let got = words(&c);
        assert!(
            got.contains(&want),
            "input {input:?}: missing {want:?} in {got:?}"
        );
        assert!(
            !got.iter().any(|w| w.starts_with("\u{0391}\u{0399}")),
            "input {input:?}: unexpected capital iota expansion in {got:?}"
        );
    }
}
