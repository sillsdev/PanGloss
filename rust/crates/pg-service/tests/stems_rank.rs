//! The order of `stems` choices, the early stop under it, and how the order behaves with few roots.

use serde_json::{json, Value};

use crate::stems::{ask, grown, proposals, session, stems_of, GUESSING};

/// A tiny seeded generator, so the words and roots below are the same on every run.
struct Lcg(u64);

impl Lcg {
    fn next(&mut self, below: usize) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        ((self.0 >> 33) as usize) % below
    }
}

/// Root-like strings of the study's shape: `g`, two to ten of `a` or `d`, then `a`.
fn root(rng: &mut Lcg) -> String {
    let mut text = String::from("g");
    for _ in 0..2 + rng.next(9) {
        text.push(['a', 'd'][rng.next(2)]);
    }
    text.push('a');
    text
}

/// The test grammar with `roots` more noun roots, none of them in `except`.
fn with_roots(roots: usize, except: &[&str]) -> String {
    let mut rng = Lcg(7);
    let mut seen: std::collections::BTreeSet<String> =
        except.iter().map(|s| s.to_string()).collect();
    let mut entries = String::new();
    while seen.len() < roots + except.len() {
        let text = root(&mut rng);
        if seen.insert(text.clone()) {
            entries.push_str(&format!(
                r#"<LexicalEntry id="r{0}" partOfSpeech="posN"><Allomorphs><Allomorph id="ar{0}"><PhoneticShape>{1}</PhoneticShape></Allomorph></Allomorphs><Gloss>r</Gloss></LexicalEntry>"#,
                seen.len(),
                text
            ));
        }
    }
    grown(3, 2).replacen(
        "</LexicalEntries>",
        &format!("{entries}</LexicalEntries>"),
        1,
    )
}

fn first_stem(session: &pg_service::Session, word: &str) -> String {
    let answer = ask(session, "stems", json!({"words": [word]}));
    stems_of(&answer)[0].to_string()
}

/// A word that is a root-like stem plus a suffix: with many roots to learn from, the stem looks like a root and the whole word does not, so the stem comes first; with a handful of roots the model earns no weight and the whole word, fewest morphemes, stays first as before.
#[test]
fn a_root_like_stem_outranks_the_whole_word_only_where_there_are_roots_to_learn_from() {
    let many = session(&with_roots(600, &["gadada"]));
    assert_eq!(first_stem(&many, "gadadad"), "gadada");
    let few = session(GUESSING);
    assert_eq!(first_stem(&few, "gadadad"), "gadadad");
}

/// The order with `roots` roots, as the stem lists of a set of words.
fn orders(roots: usize, words: &[String]) -> Vec<Vec<String>> {
    let session = session(&with_roots(roots, &[]));
    words
        .iter()
        .map(|word| {
            let answer = ask(&session, "stems", json!({"words": [word]}));
            stems_of(&answer).into_iter().map(str::to_string).collect()
        })
        .collect()
}

/// Under about 200 roots the order falls back towards fewest morphemes first: the more roots, the more it departs from the order of an empty lexicon, and at none it is that order.
#[test]
fn the_order_moves_from_todays_towards_the_model_as_roots_grow() {
    let mut rng = Lcg(99);
    let words: Vec<String> = (0..40)
        .map(|_| format!("{}{}", root(&mut rng), "d".repeat(1 + rng.next(2))))
        .collect();
    let none = orders(0, &words);
    let agreement = |roots: usize| {
        let got = orders(roots, &words);
        let same = got
            .iter()
            .zip(&none)
            .filter(|(a, b)| a.first() == b.first())
            .count();
        same as f64 / words.len() as f64
    };
    let (few, some, many) = (agreement(20), agreement(200), agreement(1500));
    assert!(few >= some && some >= many, "{few} {some} {many}");
    assert!(few >= 0.85, "{few} {some} {many}");
    assert!(many < 0.7, "{few} {some} {many}");
}

fn classes_of(choice: &Value) -> Vec<&str> {
    choice["classes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["id"].as_str().unwrap())
        .collect()
}

/// A limited answer is the head of the full answer: the same stems in the same order, the same best class and parse for each, and a class list that is never longer. Seeded words over a grammar with few roots and one with many, whose stop bound differs.
#[test]
fn a_limited_answer_is_the_head_of_the_full_answer() {
    let mut rng = Lcg(2026);
    let words: Vec<String> = (0..60)
        .map(|_| {
            let mut word = root(&mut rng);
            for _ in 0..rng.next(3) {
                word.push('d');
            }
            word
        })
        .collect();
    let mut counts = vec![];
    for roots in [0, 30, 800] {
        let session = session(&with_roots(roots, &[]));
        let mut stopped_early = 0;
        for word in &words {
            let full = ask(&session, "stems", json!({"words": [word]}));
            let full = &full["results"][0];
            if full["status"] != "choices" {
                continue;
            }
            for limit in [1, 2, 3, 5] {
                let cut = ask(&session, "stems", json!({"words": [word], "limit": limit}));
                let cut = &cut["results"][0];
                let want: Vec<&Value> = proposals(full).iter().take(limit).collect();
                let got: Vec<&Value> = proposals(cut).iter().collect();
                assert_eq!(
                    got.len(),
                    want.len(),
                    "{roots} roots {word} limit {limit}: {cut}"
                );
                for (g, w) in got.iter().zip(&want) {
                    assert_eq!(
                        g["stem"], w["stem"],
                        "{roots} roots {word} limit {limit}: {cut}"
                    );
                    assert_eq!(g["parse"], w["parse"], "{roots} roots {word} limit {limit}");
                    let (gc, wc) = (classes_of(g), classes_of(w));
                    assert_eq!(gc[0], wc[0], "{roots} roots {word} limit {limit}");
                    assert!(
                        gc.iter().all(|c| wc.contains(c)),
                        "{roots} roots {word} limit {limit}"
                    );
                }
                if cut["stopReason"] == "max_choices" && cut["complete"] == false {
                    stopped_early += 1;
                }
            }
        }
        counts.push((roots, stopped_early));
    }
    assert!(
        counts.iter().all(|&(_, n)| n > 0),
        "the stop never fired: {counts:?}"
    );
}

/// A stem added to the session counts as a root: the model after the revision change holds it, and the one before did not.
#[test]
fn an_added_root_changes_the_model_after_the_revision_changes() {
    let session = session(&with_roots(30, &[]));
    let lexicon = session.lexicon().unwrap();
    let before = lexicon.stem_shape();
    let again = lexicon.stem_shape();
    assert!(std::sync::Arc::ptr_eq(&before, &again));
    let signature = lexicon.catalog().signatures()[0].id.clone();
    lexicon
        .add(pg_lexicon::AddRequest {
            stem: "gdadadadadaa".into(),
            gloss: String::new(),
            signatures: vec![signature],
            expected_revision: None,
        })
        .unwrap();
    let after = lexicon.stem_shape();
    assert_eq!(after.roots(), before.roots() + 1);
    assert!(after.cost("gdadadadadaa") < before.cost("gdadadadadaa"));
}

/// Stems in a script whose vowel signs are combining marks: each mark is a symbol of its own, and a root-like stem costs less than a scrambled one.
#[test]
fn a_script_with_combining_marks_is_modelled_symbol_by_symbol() {
    let roots = ["கடல்", "மலர்", "நதி", "மரம்", "வீடு", "பூனை", "கதை", "நாடு"];
    let shape = pg_lexicon::StemShape::from_roots(roots);
    assert_eq!(shape.roots(), roots.len());
    assert!(shape.cost("கடல்") < shape.cost("்ல்கட"));
    assert!(shape.cost("மலர்") < shape.cost("மலர்மலர்மலர்"));
}

/// The model learns from stem, bound stem and root entries only: a particle, however many there are, leaves it unchanged.
#[test]
fn a_particle_entry_does_not_change_the_model() {
    use pg_snapshot::morphology::MorphType;
    let path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/check-spelling.fwdata");
    let load = || {
        pg_load::load(
            pg_load::Source::Path(&path),
            &pg_load::LoadOptions::default(),
        )
        .expect("the FieldWorks fixture loads")
        .grammar
    };
    let load_owned = || std::sync::Arc::try_unwrap(load()).expect("one owner");
    let whole = pg_lexicon::StemShape::of_grammar(&load(), std::iter::empty());
    let mut grammar = load_owned();
    let kept = grammar
        .entries
        .iter()
        .position(|e| e.is_root_morph() && !e.allomorphs.is_empty())
        .unwrap();
    for (at, entry) in grammar.entries.iter_mut().enumerate() {
        if at != kept {
            entry.lexeme_morph_type = Some(MorphType::Particle);
        }
    }
    let one = pg_lexicon::StemShape::of_grammar(&grammar, std::iter::empty());
    let text = grammar.entries[kept].allomorphs[0].shape.text.clone();
    let alone = pg_lexicon::StemShape::from_roots([text.as_str()]);
    assert!(whole.roots() > 1);
    assert_eq!(one.roots(), 1);
    for probe in [text.as_str(), "zzz", ""] {
        assert!(
            (one.cost(probe) - alone.cost(probe)).abs() < 1e-12,
            "{probe}"
        );
    }
}
