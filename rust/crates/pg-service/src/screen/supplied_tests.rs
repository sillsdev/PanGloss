//! Differential, fallback, cache-invalidation, and build-cost tests for supplied-root `screen` (#1582, #1698).

use std::sync::Arc;
use std::time::Instant;

use pg_cascade::screen::{Screen, ScreenCaps, Screened};
use pg_cascade::{BuildMeter, ReduceCaps, SUPPLIED_TOP_MAX_BYTES};
use pg_foma::cascade_intersect::build_cascade;
use pg_lexicon::{AddRequest, SuppliedLexiconRuntime};
use pg_parse::{EngineConfig, Morpher};
use serde_json::{json, Value};

use super::supplied::{build_supplied_top, non_head_admits_any};
use crate::{CallCtx, CancelToken, Session};

const STAGE_GRAMMAR: &str = include_str!("../../tests/data/screen-template-stage-grammar.xml");
const TWO_ROOTS_XML: &str = include_str!("../../tests/data/screen-guess-roots-grammar.xml");
const COMPOUND_XML: &str = include_str!(
    "../../../pg-conformance-fixtures/tests/data/edge-cases/compound-first-member-after-optional-starts/grammar.xml"
);

fn open(xml: &str) -> Session {
    Session::open_hc_xml(xml, EngineConfig::cli().with_guess(Some(false))).unwrap()
}

fn send(session: &Session, request: &Value) -> Value {
    let cancel = CancelToken::new();
    let ctx = CallCtx {
        cancel: &cancel,
        marks: None,
    };
    let response = crate::handle_line(session, &request.to_string(), &ctx);
    let answer = serde_json::to_value(&response).unwrap();
    assert_eq!(answer["type"], "result", "{answer}");
    answer
}

fn add_root(session: &Session, stem: &str) -> pg_lexicon::EntryId {
    let lexicon = session.lexicon().expect("grammar takes stems");
    let sig = lexicon.catalog().signatures()[0].id.clone();
    lexicon
        .add(AddRequest {
            stem: stem.into(),
            gloss: String::new(),
            signatures: vec![sig],
            expected_revision: None,
        })
        .expect("stem adds")
        .value
        .id
}

/// Build `STAGE_GRAMMAR` with additional root stems added as official `posV` entries.
fn grammar_with_roots(xml: &str, stems: &[&str]) -> Arc<pg_grammar::model::Grammar> {
    let mut extra = String::new();
    for (i, stem) in stems.iter().enumerate() {
        extra.push_str(&format!(
            "<LexicalEntry id=\"supE{i}\" partOfSpeech=\"posV\"><Allomorphs><Allomorph id=\"supA{i}\"><PhoneticShape>{stem}</PhoneticShape></Allomorph></Allomorphs><MorphemeId>supM{i}</MorphemeId></LexicalEntry>"
        ));
    }
    let patched = xml.replace("</LexicalEntries>", &format!("{extra}</LexicalEntries>"));
    assert_ne!(patched, xml, "expected </LexicalEntries> marker");
    Arc::new(pg_grammar::load(&patched).unwrap())
}

#[test]
fn plain_screen_matches_hc_and_full_rebuild_with_supplied_roots() {
    let added = ["sat", "mas", "tata"];
    let session = open(STAGE_GRAMMAR);
    for stem in added {
        add_root(&session, stem);
    }

    // Build HC morpher with supplied-root overlay and a full cascade rebuild over `g + S`.
    let lex_rt = session.lexicon().unwrap();
    let snap = lex_rt.snapshot();
    let morpher = lex_rt.morpher(&snap);
    let g_plus = grammar_with_roots(STAGE_GRAMMAR, &added);
    let (rebuilt_layers, _) =
        build_cascade(&g_plus, false, &mut BuildMeter::default_limits()).unwrap();
    let rebuilt_sl = rebuilt_layers.screen_layers(ReduceCaps::default());
    let mut rebuilt_screen = Screen::new(&rebuilt_sl.refs(), ScreenCaps::default());

    // Build test words combining official stem ("ta"), added stems, inflections ("k", "s", "m"), and misses.
    let mut words = Vec::new();
    for stem in ["ta", "sat", "mas", "tata", "kak", "sam", "taka"] {
        for s0 in ["", "k"] {
            for s1 in ["", "s"] {
                for s2 in ["", "m"] {
                    words.push(format!("{stem}{s0}{s1}{s2}"));
                }
            }
        }
    }

    let answer = send(
        &session,
        &json!({"op": "screen", "id": "1", "words": words}),
    );
    let rows = answer["rows"].as_array().unwrap();
    let mut saw_yes_added = false;
    let mut saw_no = false;
    for (word, row) in words.iter().zip(rows) {
        let tokens: Vec<u32> = word.chars().map(|c| rebuilt_layers.char_ids[&c]).collect();
        let rebuilt_verdict = rebuilt_screen.screen(&tokens);
        let outcome = row["outcome"].as_str().unwrap();
        let expected = match rebuilt_verdict {
            Screened::Yes => "yes",
            Screened::No => "no",
            Screened::Undecided(_) => "undecided",
        };
        assert_eq!(
            outcome, expected,
            "overlay screen diverged from full rebuild on {word:?}: {row}"
        );

        let hc_accepted = !morpher.parse_word(word).analyses.is_empty();
        if hc_accepted {
            assert_ne!(
                outcome, "no",
                "soundness violation: HC accepted {word:?} but screen said no"
            );
        }
        if word == "satksm" && outcome == "yes" {
            saw_yes_added = true;
        }
        if outcome == "no" {
            saw_no = true;
        }
    }
    assert!(
        saw_yes_added,
        "inflected form of added stem sat+k+s+m must be yes"
    );
    assert!(saw_no, "unrelated words must be ruled out as no");
}

#[test]
fn replace_mode_matches_only_words_from_supplied_roots() {
    let g = Arc::new(pg_grammar::load(STAGE_GRAMMAR).unwrap());
    let (base_layers, _) = build_cascade(&g, false, &mut BuildMeter::default_limits()).unwrap();
    let base_sl = base_layers.screen_layers(ReduceCaps::default());
    let base = Screen::new(&base_sl.refs(), ScreenCaps::default());

    let lex_rt = SuppliedLexiconRuntime::new(Arc::clone(&g), STAGE_GRAMMAR).unwrap();
    let sig = lex_rt.catalog().signatures()[0].id.clone();
    lex_rt
        .add(AddRequest {
            stem: "sat".into(),
            gloss: String::new(),
            signatures: vec![sig],
            expected_revision: None,
        })
        .unwrap();
    let snap = lex_rt.snapshot();
    let active: Vec<_> = snap.active_roots().values().collect();
    let top = build_supplied_top(&g, base.universe() as u32, active).unwrap();
    let mut replaced = base.with_replaced_top(top.extra_top().clone());

    let tok = |w: &str| -> Vec<u32> { w.chars().map(|c| base_layers.char_ids[&c]).collect() };
    let morpher = Morpher::new(Arc::clone(&g), 100_000);
    // Official-only words must be No under Replace(S).
    assert_eq!(replaced.screen(&tok("ta")), Screened::No);
    assert_eq!(replaced.screen(&tok("taksm")), Screened::No);
    assert!(!morpher.parse_word("taksm").analyses.is_empty());
    // Supplied-root words and their inflections must be Yes under Replace(S).
    for w in ["sat", "satk", "sats", "satm", "satksm"] {
        assert_eq!(
            replaced.screen(&tok(w)),
            Screened::Yes,
            "expected yes for {w}"
        );
    }
    // Words not derivable from `sat` must be No under Replace(S).
    assert_eq!(replaced.screen(&tok("sata")), Screened::No);
    // And under the template stage (with CoReach on Lex!), `satmk` violates template order -> No.
    let (staged_layers, _) = pg_foma::cascade_intersect::build_cascade_staged(
        &g,
        false,
        &mut BuildMeter::default_limits(),
        pg_foma::cascade_intersect::FOMA_BUILD_UNITS,
        pg_foma::cascade_intersect::OpCaps::SCREEN,
        Some(pg_foma::cascade_intersect::TemplateStage::default()),
    )
    .unwrap();
    let staged_sl = staged_layers.screen_layers(ReduceCaps::default());
    let mut staged_base = Screen::new(&staged_sl.refs(), ScreenCaps::default());
    staged_base
        .add_coreach(&mut BuildMeter::default_limits())
        .unwrap();
    let mut staged_replaced = staged_base.with_replaced_top(top.extra_top().clone());
    assert_eq!(staged_replaced.screen(&tok("ta")), Screened::No);
    assert_eq!(staged_replaced.screen(&tok("taksm")), Screened::No);
    assert_eq!(staged_replaced.screen(&tok("satksm")), Screened::Yes);
    assert_eq!(staged_replaced.screen(&tok("satmk")), Screened::No);
}

#[test]
fn compounding_non_head_match_falls_back_to_undecided() {
    let session = open(COMPOUND_XML);
    let lexicon = session.lexicon().unwrap();
    // Pick the signature with `mprOk` (matches `cr` non-head) vs the one without `mprOk`.
    let sigs = lexicon.catalog().signatures();
    let with_mpr = sigs
        .iter()
        .find(|s| !s.mpr.is_empty())
        .expect("compound fixture has mprOk class");
    let without_mpr = sigs
        .iter()
        .find(|s| s.mpr.is_empty())
        .expect("compound fixture has non-mprOk class");

    // Non-mprOk root cannot be a compound non-head: overlay IS eligible and rules out misses.
    let safe_id = lexicon
        .add(AddRequest {
            stem: "bat".into(),
            gloss: String::new(),
            signatures: vec![without_mpr.id.clone()],
            expected_revision: None,
        })
        .unwrap()
        .value
        .id;
    let snap = lexicon.snapshot();
    assert!(!non_head_admits_any(
        &session.grammars[0].grammar,
        &snap.active_roots().values().collect::<Vec<_>>()
    ));
    let safe_ans = send(
        &session,
        &json!({"op": "screen", "id": "safe", "words": ["bat", "bbb"]}),
    );
    assert_eq!(safe_ans["rows"][0]["outcome"], "yes", "{safe_ans}");
    assert_eq!(safe_ans["rows"][1]["outcome"], "no", "{safe_ans}");

    // Adding an mprOk root triggers compounding non-head fallback -> undecided(lexicon.supplied-roots).
    let unsafe_id = lexicon
        .add(AddRequest {
            stem: "ban".into(),
            gloss: String::new(),
            signatures: vec![with_mpr.id.clone()],
            expected_revision: None,
        })
        .unwrap()
        .value
        .id;
    let snap2 = lexicon.snapshot();
    assert!(non_head_admits_any(
        &session.grammars[0].grammar,
        &snap2.active_roots().values().collect::<Vec<_>>()
    ));
    let fb_ans = send(
        &session,
        &json!({"op": "screen", "id": "fb", "words": ["bbb"]}),
    );
    assert_eq!(fb_ans["rows"][0]["outcome"], "undecided", "{fb_ans}");
    assert_eq!(
        fb_ans["rows"][0]["reason"], "lexicon.supplied-roots",
        "{fb_ans}"
    );

    // Removing the mprOk root invalidates the cached Fallback and restores exact screening.
    let mut doc = lexicon.export_document();
    doc.entries.retain(|e| e.id != unsafe_id);
    lexicon.import_document(doc).unwrap();
    let restored = send(
        &session,
        &json!({"op": "screen", "id": "rest", "words": ["bat", "bbb"]}),
    );
    assert_eq!(restored["rows"][0]["outcome"], "yes", "{restored}");
    assert_eq!(restored["rows"][1]["outcome"], "no", "{restored}");

    // Removing the remaining root restores base screening (bat becomes no).
    let mut doc = lexicon.export_document();
    doc.entries.retain(|e| e.id != safe_id);
    lexicon.import_document(doc).unwrap();
    let cleared = send(
        &session,
        &json!({"op": "screen", "id": "clr", "words": ["bat"]}),
    );
    assert_eq!(cleared["rows"][0]["outcome"], "no", "{cleared}");
}

#[test]
fn oversized_overlay_falls_back_to_undecided() {
    let session = open(TWO_ROOTS_XML);
    let lexicon = session.lexicon().unwrap();
    let sig = lexicon.catalog().signatures()[0].id.clone();
    // Use a deterministic PRNG so stems share minimal prefixes and blow past SUPPLIED_TOP_MAX_BYTES.
    let alphabet = ['a', 't', 'k'];
    let mut state: u64 = 0x5eed_cafe_1234_5678;
    for _ in 0..1200usize {
        let mut stem = String::with_capacity(20);
        for _ in 0..20 {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
            stem.push(alphabet[((state >> 32) as usize) % alphabet.len()]);
        }
        lexicon
            .add(AddRequest {
                stem,
                gloss: String::new(),
                signatures: vec![sig.clone()],
                expected_revision: None,
            })
            .unwrap();
    }
    let ans = send(
        &session,
        &json!({"op": "screen", "id": "big", "words": ["ttt"]}),
    );
    assert_eq!(ans["rows"][0]["outcome"], "undecided", "{ans}");
    assert_eq!(ans["rows"][0]["reason"], "lexicon.supplied-roots", "{ans}");
}

#[test]
fn live_add_update_and_remove_invalidate_cached_overlay() {
    let session = open(TWO_ROOTS_XML);
    let id = add_root(&session, "tak");
    let a1 = send(
        &session,
        &json!({"op": "screen", "id": "1", "words": ["tak", "ata"]}),
    );
    assert_eq!(a1["rows"][0]["outcome"], "yes", "{a1}");
    assert_eq!(a1["rows"][1]["outcome"], "no", "{a1}");

    let lexicon = session.lexicon().unwrap();
    let mut doc = lexicon.export_document();
    doc.entries.iter_mut().find(|e| e.id == id).unwrap().stem = "ata".into();
    lexicon.import_document(doc).unwrap();
    let a2 = send(
        &session,
        &json!({"op": "screen", "id": "2", "words": ["tak", "ata"]}),
    );
    assert_eq!(a2["rows"][0]["outcome"], "no", "{a2}");
    assert_eq!(a2["rows"][1]["outcome"], "yes", "{a2}");

    let mut doc = lexicon.export_document();
    doc.entries.retain(|e| e.id != id);
    lexicon.import_document(doc).unwrap();
    let a3 = send(
        &session,
        &json!({"op": "screen", "id": "3", "words": ["tak", "ata"]}),
    );
    assert_eq!(a3["rows"][0]["outcome"], "no", "{a3}");
    assert_eq!(a3["rows"][1]["outcome"], "no", "{a3}");
}

#[test]
fn measure_100_supplied_roots_build_time_and_bytes() {
    let g = Arc::new(pg_grammar::load(STAGE_GRAMMAR).unwrap());
    let (base_layers, _) = build_cascade(&g, false, &mut BuildMeter::default_limits()).unwrap();
    let uni = base_layers.layers[0].universe();
    let lex_rt = SuppliedLexiconRuntime::new(Arc::clone(&g), STAGE_GRAMMAR).unwrap();
    let sig = lex_rt.catalog().signatures()[0].id.clone();
    let alphabet = ['a', 't', 'k', 's', 'm'];
    let mut state: u64 = 0x1582_0000_0000_0064;
    for _ in 0..100usize {
        let mut stem = String::with_capacity(8);
        for _ in 0..8 {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
            stem.push(alphabet[((state >> 32) as usize) % alphabet.len()]);
        }
        lex_rt
            .add(AddRequest {
                stem,
                gloss: String::new(),
                signatures: vec![sig.clone()],
                expected_revision: None,
            })
            .unwrap();
    }
    let snap = lex_rt.snapshot();
    let active: Vec<_> = snap.active_roots().values().collect();
    let t0 = Instant::now();
    let top = build_supplied_top(&g, uni, active).expect("100 stems fit under 1 MiB");
    let elapsed_us = t0.elapsed().as_micros();
    assert!(top.bytes() <= SUPPLIED_TOP_MAX_BYTES);
    eprintln!(
        "MEASURE supplied_top 100 stems: bytes={} states={} build_us={elapsed_us}",
        top.bytes(),
        top.state_count()
    );
}
