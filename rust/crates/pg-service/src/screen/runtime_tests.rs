//! Tests for the screen over precompiled `CascadeLayers`, which needs no `pg-foma`.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use pg_cascade::layer::{Input, Output};
use pg_cascade::{BuildMeter, CascadeLayers, DecodeLimits, Interrupt, InterruptReason, NfaBuilder};
use pg_grammar::model::Grammar;
use pg_parse::EngineConfig;
use serde_json::json;

use super::ball::{Ball, Survivors};
use super::builds::ScreenBuilds;
use super::{ScreenSession, Verdict, Word};
use crate::bounds::{Bounds, CancelToken};
use crate::candidates::Alphabet;
use crate::{CallCtx, Request, Session};

const GRAMMAR: &str = include_str!("../../tests/data/screen-guess-roots-grammar.xml");

fn grammar() -> Grammar {
    pg_grammar::load(GRAMMAR).expect("fixture grammar loads")
}

/// Encodes and decodes a single-layer `CascadeLayers` accepting only `"kat"`.
fn roundtripped_kat_layers() -> CascadeLayers {
    let mut meter = BuildMeter::default_limits();
    let mut builder = NfaBuilder::new("lex", 3, &mut meter);
    let s0 = builder.add_state(false).unwrap();
    let s1 = builder.add_state(false).unwrap();
    let s2 = builder.add_state(false).unwrap();
    let s3 = builder.add_state(true).unwrap();
    builder.set_start(s0);
    builder
        .add_arc(s0, Input::Tok(0), Output::Tok(0), s1, &[], 0, 0)
        .unwrap();
    builder
        .add_arc(s1, Input::Tok(1), Output::Tok(1), s2, &[], 0, 0)
        .unwrap();
    builder
        .add_arc(s2, Input::Tok(2), Output::Tok(2), s3, &[], 0, 0)
        .unwrap();
    let mut char_ids = BTreeMap::new();
    char_ids.insert('k', 0);
    char_ids.insert('a', 1);
    char_ids.insert('t', 2);
    let raw = CascadeLayers {
        layers: vec![builder.finish()],
        names: vec!["lex".to_string()],
        phonology: Vec::new(),
        char_ids,
        supplied_roots: false,
    };
    let bytes = raw.encode_bytes();
    CascadeLayers::decode_bytes(&bytes, DecodeLimits::default()).expect("encoded layers decode")
}

#[test]
fn screen_session_from_layers_screens_and_runs_ball_without_foma() {
    let g = Arc::new(grammar());
    let layers = roundtripped_kat_layers();
    let session = ScreenSession::from_layers(Arc::clone(&g), layers);
    assert!(session.refusal().is_none());
    assert_eq!(session.build_json(), json!({"status": "built"}));

    let words: Vec<Word> = ["kat", "tak", "z", "+"]
        .iter()
        .enumerate()
        .map(|(index, w)| Word {
            index,
            wordform: (*w).to_string(),
            count: 1,
        })
        .collect();
    let mut rows = Vec::new();
    let run = session
        .run_plain(
            &words,
            1,
            None,
            |_| false,
            |row| {
                rows.push((row.outcome, row.reason));
                Ok(())
            },
        )
        .expect("run_plain succeeds");
    assert_eq!(
        rows,
        vec![
            (Verdict::Yes, None),
            (Verdict::No, None),
            (Verdict::No, Some("shape.invalid".to_string())),
            (
                Verdict::Undecided,
                Some("construct.unknown-character".to_string())
            ),
        ]
    );
    assert_eq!(run.tally.rows, [1, 2, 1]);

    let alphabet = Alphabet::new(["k", "a", "t"]);
    let cancel = CancelToken::new();
    let bounds = Bounds::unbounded(&cancel);
    let survivors = session.survivors("ka", 1, &alphabet, &bounds, Duration::from_secs(5));
    let Survivors::Words(found) = survivors else {
        panic!("expected ball survivors, got {survivors:?}");
    };
    assert_eq!(found.words, vec!["kat".to_string()]);

    let Ball::Filter(filter) =
        session.ball_filter("ka", 1, &alphabet, &bounds, Duration::from_secs(5))
    else {
        panic!("expected Ball::Filter");
    };
    assert!(!session.ball_excludes(&filter, "kat"));
    assert!(session.ball_excludes(&filter, "kaa"));
}

#[test]
fn screen_session_from_layers_within_honors_interrupt() {
    let g = Arc::new(grammar());
    let layers = roundtripped_kat_layers();
    let stop = Interrupt::from_poll(|| Some(InterruptReason::Cancelled));
    let err = ScreenSession::from_layers_within(
        g,
        layers,
        super::BuildLimits {
            interrupt: stop,
            ..super::BuildLimits::default()
        },
    );
    assert!(matches!(err, Err(InterruptReason::Cancelled)));
}

#[test]
fn screen_builds_and_session_with_screen_layers_back_suggest_without_foma() {
    let g = Arc::new(grammar());
    let layers = roundtripped_kat_layers();
    let builds = ScreenBuilds::from_layers(Arc::clone(&g), layers.clone(), None, 64 << 20);
    assert!(builds.has_source());
    let built = builds.get(&Interrupt::never()).expect("builds from layers");
    assert!(built.refusal().is_none());

    let session = Session::open_hc_xml(GRAMMAR, EngineConfig::cli())
        .expect("fixture opens")
        .with_screen_layers(layers);
    session
        .screen(&Interrupt::never())
        .expect("session screen initializes from layers");

    let req = Request::from_value(json!({
        "id": "s1",
        "op": "suggest",
        "word": "ka",
        "maxEdits": 1,
        "maxSuggestions": 10,
        "timeoutMs": 5000
    }))
    .expect("suggest request parses");
    let resp = crate::handle(
        &session,
        req,
        &CallCtx {
            cancel: &CancelToken::new(),
            marks: None,
        },
    );
    let val = serde_json::to_value(resp).expect("response serializes");
    assert_eq!(val["screen"], "used", "{val}");
    let group = &val["results"][0];
    assert!(
        group["screenedOut"].as_u64().unwrap_or(0) > 0,
        "expected screen to prune candidates: {val}"
    );
    assert_eq!(group["suggestions"][0]["word"], "kat", "{val}");
}

#[test]
fn run_plain_until_stops_on_serial_interrupt() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let g = Arc::new(grammar());
    let session = ScreenSession::from_layers(g, roundtripped_kat_layers());
    let words: Vec<Word> = ["kat", "tak", "kat"]
        .iter()
        .enumerate()
        .map(|(index, w)| Word {
            index,
            wordform: (*w).to_string(),
            count: 1,
        })
        .collect();
    let polls = AtomicUsize::new(0);
    let interrupt = Interrupt::from_poll(move || {
        (polls.fetch_add(1, Ordering::Relaxed) >= 1).then_some(InterruptReason::Cancelled)
    });
    let mut emitted = Vec::new();
    let run = session
        .run_plain_until(
            &words,
            1,
            None,
            &interrupt,
            |_| false,
            |row| {
                emitted.push((row.index, row.outcome));
                Ok(())
            },
        )
        .expect("run_plain_until succeeds");
    assert!(run.stopped);
    assert_eq!(emitted, vec![(0, Verdict::Yes)]);
    assert_eq!(run.tally.rows, [1, 0, 0]);
}

#[test]
fn screen_session_from_layers_refuses_supplied_roots() {
    let g = Arc::new(grammar());
    let mut layers = roundtripped_kat_layers();
    layers.supplied_roots = true;
    let bytes = layers.encode_bytes();
    let decoded = CascadeLayers::decode_bytes(&bytes, DecodeLimits::default())
        .expect("encoded layers decode");
    let session = ScreenSession::from_layers(g, decoded);
    let refusal = session
        .refusal()
        .expect("supplied_roots=true layers must be refused");
    assert_eq!(refusal.code, "construct.supplied-roots");
    assert_eq!(session.build_json()["status"], "refused");
    assert_eq!(
        session.build_json()["reason"],
        json!("construct.supplied-roots")
    );

    let words = [Word {
        index: 0,
        wordform: "kat".to_string(),
        count: 1,
    }];
    let mut rows = Vec::new();
    let run = session
        .run_plain(
            &words,
            1,
            None,
            |_| false,
            |row| {
                rows.push((row.outcome, row.reason));
                Ok(())
            },
        )
        .expect("run_plain succeeds on refused session");
    assert!(run.whole_corpus);
    assert_eq!(
        rows,
        vec![(
            Verdict::Undecided,
            Some("construct.supplied-roots".to_string())
        )]
    );
}

#[test]
fn from_layers_attaches_coreach_on_multi_layer_stack() {
    let kat = roundtripped_kat_layers();
    let two_layers = CascadeLayers {
        layers: vec![kat.layers[0].clone(), kat.layers[0].clone()],
        names: vec!["lex".to_string(), "phon".to_string()],
        phonology: Vec::new(),
        char_ids: kat.char_ids.clone(),
        supplied_roots: false,
    };
    let g = Arc::new(grammar());
    let session = ScreenSession::from_layers(Arc::clone(&g), two_layers.clone());
    assert!(session.refusal().is_none());
    assert!(session.has_coreach());

    let stop = Interrupt::from_poll(|| Some(InterruptReason::Cancelled));
    let err = ScreenSession::from_layers_within(
        g,
        two_layers,
        super::BuildLimits {
            interrupt: stop,
            ..super::BuildLimits::default()
        },
    );
    assert!(matches!(err, Err(InterruptReason::Cancelled)));
}
