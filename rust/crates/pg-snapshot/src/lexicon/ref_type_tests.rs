use super::{EntryRef, RefType};

#[test]
fn ref_type_round_trips_independently_of_the_type_lists() {
    let entry_ref = EntryRef::Variant {
        guid: "00000000-0000-0000-0000-0000000000f1".into(),
        ref_type: RefType::ComplexForm,
        component_lexemes: Vec::new(),
        variant_entry_types: Vec::new(),
    };
    let json = serde_json::to_value(&entry_ref).unwrap();
    assert_eq!(json["kind"], "variant");
    assert_eq!(json["ref_type"], "complexForm");
    let back: EntryRef = serde_json::from_value(json).unwrap();
    assert_eq!(back, entry_ref);
    assert_eq!(back.ref_type(), RefType::ComplexForm);
}

#[test]
fn an_entry_ref_without_ref_type_is_refused() {
    let json = serde_json::json!({
        "kind": "variant",
        "guid": "00000000-0000-0000-0000-0000000000f1",
        "component_lexemes": [],
        "variant_entry_types": []
    });
    assert!(serde_json::from_value::<EntryRef>(json).is_err());
}
