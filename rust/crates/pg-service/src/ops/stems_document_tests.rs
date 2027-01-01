use std::sync::Arc;

use pg_parse::EngineConfig;
use serde_json::json;

use super::stems_live_document;
use crate::ranking::WeightedLinearScorer;
use crate::session::Session;
use crate::suggest_weights::SuggestWeights;
use crate::{CallCtx, CancelToken, Request};

#[test]
fn a_document_shape_is_built_only_when_it_has_weight_in_stems() {
    let xml = include_str!("../../tests/data/stems-guess.xml");
    let session = Session::open_hc_xml(xml, EngineConfig::cli()).unwrap();
    let cancel = CancelToken::new();
    let ctx = CallCtx {
        cancel: &cancel,
        marks: None,
    };
    let request = Request::from_value(
        json!({"id": "d", "op": "documentStats", "documentId": "d1", "replace": "gad"}),
    )
    .unwrap();
    crate::handle(&session, request, &ctx);
    let weights = Arc::clone(SuggestWeights::default_weights());

    let shipped = WeightedLinearScorer::new(Arc::clone(&weights));
    assert!(stems_live_document(&session, 0, Some("d1"), &shipped)
        .unwrap()
        .is_none());
    let weighted = WeightedLinearScorer::with_stem_document_weight(weights, 0.5);
    assert!(stems_live_document(&session, 0, Some("d1"), &weighted)
        .unwrap()
        .is_some());
}
