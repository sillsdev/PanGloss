//! The classification ops answer what the C calls answer. Deleted with the C calls.

use pangloss_ffi::*;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicU64, Ordering};

fn read(mut out: HcResultBuf) -> Value {
    let value =
        serde_json::from_slice(unsafe { std::slice::from_raw_parts(out.data, out.len) }).unwrap();
    unsafe { hc_buf_free(&mut out) };
    value
}

fn guide_call(
    f: unsafe extern "C" fn(HcClassificationGuideHandle, *const u8, usize, *mut HcResultBuf) -> i32,
    guide: HcClassificationGuideHandle,
    request: &Value,
) -> Value {
    let bytes = serde_json::to_vec(request).unwrap();
    let mut out = HcResultBuf::EMPTY;
    assert_eq!(
        unsafe { f(guide, bytes.as_ptr(), bytes.len(), &mut out) },
        HC_OK
    );
    read(out)
}

fn send(service: HcServiceHandle, mut request: Value) -> Value {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    request["id"] = json!(format!("c{}", NEXT.fetch_add(1, Ordering::Relaxed)));
    let bytes = serde_json::to_vec(&request).unwrap();
    let mut out = HcResultBuf::EMPTY;
    assert_eq!(
        unsafe { hc_service_call(service, bytes.as_ptr(), bytes.len(), &mut out) },
        HC_OK
    );
    read(out)
}

#[test]
fn the_ops_answer_what_the_c_calls_answer_over_the_conformance_fixtures() {
    let mut largest = 0;
    let (mut fixtures, mut matrices, mut refusals, mut steps) = (0, 0, 0, 0);
    for fixture in pg_conformance_fixtures::discover() {
        let yaml = fixture.load_words_yaml();
        if yaml.skip_in_generic_replay().is_some() {
            continue;
        }
        let xml = fixture.load_grammar_xml();
        let mut grammar = std::ptr::null_mut();
        let mut error = HcError::EMPTY;
        if unsafe { hc_grammar_load(xml.as_ptr(), xml.len(), &mut grammar, &mut error) } != HC_OK {
            unsafe { hc_buf_free(&mut error.message) };
            continue;
        }
        let mut service = std::ptr::null_mut();
        assert_eq!(
            unsafe {
                hc_service_open(
                    grammar,
                    std::ptr::null(),
                    0,
                    &mut service,
                    std::ptr::null_mut(),
                    &mut error,
                )
            },
            HC_OK
        );
        fixtures += 1;
        for row in yaml.words.iter().take(3) {
            // No time limit that a busy machine reaches, so both runs do the same work.
            let budgets = json!({"maxForms":128,"maxDerivations":64,"maxCandidates":4096,"maxSteps":4096,
                "maxTimeMs":600000});
            let request = json!({"stem":row.word,"known":{"posId":null,"features":[],"mprIds":[]},"budgets":budgets});
            let bytes = serde_json::to_vec(&request).unwrap();
            let mut out = HcResultBuf::EMPTY;
            assert_eq!(
                unsafe {
                    hc_classification_matrix_json(grammar, bytes.as_ptr(), bytes.len(), &mut out)
                },
                HC_OK
            );
            let old = read(out);
            let mut op = request.clone();
            op["op"] = json!("classificationMatrix");
            let new = send(service, op);
            if old["ok"] != true {
                refusals += 1;
                assert_eq!(
                    new["reason"],
                    old["error"]["code"],
                    "{}: {new}",
                    fixture.label()
                );
                continue;
            }
            matrices += 1;
            assert_eq!(new["matrix"], old["value"], "{}", fixture.label());
            let matrix = new["matrix"].clone();

            let bytes = serde_json::to_vec(&matrix).unwrap();
            largest = largest.max(bytes.len());
            let mut guide = std::ptr::null_mut();
            let mut out = HcResultBuf::EMPTY;
            assert_eq!(
                unsafe {
                    hc_classification_guide_new_json(
                        bytes.as_ptr(),
                        bytes.len(),
                        &mut guide,
                        &mut out,
                    )
                },
                HC_OK
            );
            read(out);
            let mut answers: Vec<Value> = Vec::new();
            let same = |answers: &[Value]| {
                let new = send(
                    service,
                    json!({"op":"classificationGuide","matrix":matrix,"answers":answers}),
                );
                let ask = |f| guide_call(f, guide, &json!({}))["value"].clone();
                assert_eq!(
                    new["remaining"],
                    ask(hc_classification_guide_remaining_json),
                    "{new}"
                );
                assert_eq!(new["next"], ask(hc_classification_guide_next_json), "{new}");
                assert_eq!(
                    new["useful"],
                    ask(hc_classification_guide_useful_json),
                    "{new}"
                );
                let selection = ask(hc_classification_guide_selection_json);
                assert_eq!(new["remaining"], selection["signatures"], "{new}");
                assert_eq!(new["exhaustive"], selection["exhaustive"], "{new}");
                new
            };
            let mut state = same(&answers);
            // The three judgments in turn on each next form, with one changed answer undone on the way.
            for turn in 0..8 {
                let Some(id) = state["next"]["id"].as_str().map(str::to_string) else {
                    break;
                };
                let judgment = ["yes", "no", "unknown"][turn % 3];
                let answer = json!({"formId":id,"judgment":judgment});
                assert_eq!(
                    guide_call(hc_classification_guide_answer_json, guide, &answer)["ok"],
                    true
                );
                answers.push(answer);
                state = same(&answers);
                steps += 1;
                if turn == 1 {
                    let changed = json!({"formId":id,"judgment":"yes"});
                    guide_call(hc_classification_guide_answer_json, guide, &changed);
                    answers.push(changed);
                    same(&answers);
                    guide_call(hc_classification_guide_undo_json, guide, &json!({}));
                    answers.pop();
                    state = same(&answers);
                }
            }
            let unknown = json!({"formId":"missing","judgment":"yes"});
            let old = guide_call(hc_classification_guide_answer_json, guide, &unknown);
            let new = send(
                service,
                json!({"op":"classificationGuide","matrix":matrix,"answers":[unknown]}),
            );
            assert_eq!(new["reason"], old["error"]["code"], "{new}");
            assert_eq!(new["formId"], "missing", "{new}");
            unsafe { hc_classification_guide_free(guide) };
        }
        unsafe {
            hc_service_free(service);
            hc_grammar_free(grammar);
        }
    }
    println!("fixtures {fixtures} matrices {matrices} refusals {refusals} answers {steps} largest matrix {largest} bytes");
    assert!(matrices > 0 && refusals > 0 && steps > 0);
}
