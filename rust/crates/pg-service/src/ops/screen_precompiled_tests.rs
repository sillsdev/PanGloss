//! A session given finished screen tables answers as one that reduces the same layers itself.

use pg_cascade::screen::{Screen, ScreenCaps};
use pg_cascade::{BuildMeter, CascadeLayers, DecodeLimits};
use pg_lexicon::AddRequest;
use pg_parse::EngineConfig;
use serde_json::{json, Value};

use crate::{CallCtx, CancelToken, Session};

const GRAMMAR: &str = include_str!("../../tests/data/screen-template-stage-grammar.xml");

fn session() -> Session {
    Session::open_hc_xml(GRAMMAR, EngineConfig::cli().with_guess(Some(false))).unwrap()
}

fn layers_and_tables() -> (CascadeLayers, Screen) {
    let grammar = pg_grammar::load(GRAMMAR).unwrap();
    let mut meter = BuildMeter::default_limits();
    let (layers, _) =
        pg_foma::cascade_intersect::build_cascade(&grammar, false, &mut meter).unwrap();
    let screen = layers
        .reduced_screen(
            Default::default(),
            Default::default(),
            &mut meter,
            &Default::default(),
        )
        .unwrap();
    let bytes = layers.encode_with_screen(&screen);
    let (layers, tables) =
        CascadeLayers::decode_with_screen(&bytes, DecodeLimits::default(), ScreenCaps::default())
            .unwrap();
    (layers, tables.expect("the fixture's screen is encodable"))
}

fn send(session: &Session, request: &Value) -> Value {
    let cancel = CancelToken::new();
    let ctx = CallCtx {
        cancel: &cancel,
        marks: None,
    };
    let response = crate::handle_line(session, &request.to_string(), &ctx);
    let mut answer = serde_json::to_value(&response).unwrap();
    assert_eq!(answer["type"], "result", "{answer}");
    answer.as_object_mut().unwrap().remove("elapsedMs");
    answer
}

#[test]
fn finished_tables_answer_screen_query_and_suggest_as_rebuilt_ones_do() {
    let (layers, tables) = layers_and_tables();
    let rebuilt = session().with_screen_layers(layers.clone());
    let loaded = session().with_slot_precompiled_screen(0, layers, Some(tables));
    let words = ["taks", "task", "ta", "tas", "tasmk", "zzz"];
    let requests = [
        json!({"op": "screen", "id": "plain", "words": words}),
        json!({"op": "suggest", "id": "suggest", "word": "tak", "maxEdits": 1}),
        json!({"op": "screen", "id": "query", "words": words,
               "queries": [{"name": "q", "objects": [{"kind": "rule", "id": "mr0"}]}]}),
    ];
    let both = |stage: &str| {
        for request in &requests {
            let answer = send(&loaded, request);
            assert_eq!(answer, send(&rebuilt, request), "{stage}: {request}");
        }
    };
    both("as packed");

    for session in [&rebuilt, &loaded] {
        let lexicon = session.lexicon().expect("the grammar takes stems");
        let signature = lexicon.catalog().signatures()[0].id.clone();
        let added = AddRequest {
            stem: "tas".into(),
            gloss: String::new(),
            signatures: vec![signature],
            expected_revision: None,
        };
        lexicon.add(added).expect("the stem is added");
    }
    both("with an added stem");
}
