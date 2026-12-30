use std::collections::BTreeMap;

use super::*;

#[test]
fn bidirectional_lookup_normalizes_guids_and_preserves_origin() {
    let mut known_objects = BTreeMap::new();
    known_objects.insert(
        "10000000-0000-4000-8000-000000000010".to_string(),
        "CmPossibility".to_string(),
    );
    known_objects.insert(
        "10000000-0000-4000-8000-000000000011".to_string(),
        "CmPossibility".to_string(),
    );
    known_objects.insert(
        "00000000-0000-4000-8000-000000000003".to_string(),
        "PartOfSpeech".to_string(),
    );
    let src = ExportSource {
        project_name: Some("demo".to_string()),
        default_analysis_ws: "en".to_string(),
        default_vernacular_ws: Some("qaa".to_string()),
        known_objects,
        guide_records: vec![
            GuideSection {
                guid: "10000000-0000-4000-8000-000000000010".to_string(),
                abbreviation: "GDR-1".to_string(),
                title: "Parent".to_string(),
                description: String::new(),
                parent_guid: None,
                position: 1,
                discussion: vec![RichParagraph {
                    style: "Normal".to_string(),
                    default_ws: None,
                    runs: vec![
                        RichRun {
                            text: "Verb".to_string(),
                            ws: Some("en".to_string()),
                            bold: false,
                            italic: false,
                            named_style: None,
                            silfw_link: Some(SilfwRef {
                                raw_url: "silfw://localhost/link?database=demo&tool=lexiconEdit&guid=00000000-0000-4000-8000-000000000003".to_string(),
                                target_guid: "00000000-0000-4000-8000-000000000003".to_string(),
                                tool: Some("lexiconEdit".to_string()),
                                database: Some("demo".to_string()),
                            }),
                        },
                        RichRun {
                            text: "Broken".to_string(),
                            ws: Some("en".to_string()),
                            bold: false,
                            italic: false,
                            named_style: None,
                            silfw_link: Some(SilfwRef {
                                raw_url: "silfw://localhost/link?database=demo&guid=deadbeef-dead-4eef-8eef-deadbeefdead".to_string(),
                                target_guid: "deadbeef-dead-4eef-8eef-deadbeefdead".to_string(),
                                tool: None,
                                database: Some("demo".to_string()),
                            }),
                        },
                    ],
                }],
            },
            GuideSection {
                guid: "10000000-0000-4000-8000-000000000011".to_string(),
                abbreviation: "GDR-2".to_string(),
                title: "Child".to_string(),
                description: String::new(),
                parent_guid: Some("{10000000000040008000000000000010}".to_string()),
                position: 2,
                discussion: Vec::new(),
            },
        ],
        open_issues: Vec::new(),
    };

    let exported = export_project(&src);

    let incoming = links_to(&exported.links, "{10000000000040008000000000000010}");
    assert_eq!(incoming.len(), 1);
    assert_eq!(incoming[0].kind, "guide-parent");
    assert_eq!(incoming[0].origin, LinkOrigin::Derived);
    assert!(incoming[0].resolved);

    let outgoing = links_from(&exported.links, "10000000-0000-4000-8000-000000000010");
    assert_eq!(outgoing.len(), 2);
    assert!(outgoing.iter().all(|l| l.origin == LinkOrigin::Authored));
    assert_eq!(exported.dangling_links.len(), 1);
    assert_eq!(
        exported.dangling_links[0].to,
        "deadbeef-dead-4eef-8eef-deadbeefdead"
    );
}

#[test]
fn export_is_byte_identical_regardless_of_input_insertion_order() {
    let mut objects_a = BTreeMap::new();
    objects_a.insert(
        "30000000-0000-4000-8000-000000000001".to_string(),
        "RnGenericRec".to_string(),
    );
    objects_a.insert(
        "30000000-0000-4000-8000-000000000002".to_string(),
        "RnGenericRec".to_string(),
    );
    let mut objects_b = BTreeMap::new();
    objects_b.insert(
        "30000000-0000-4000-8000-000000000002".to_string(),
        "RnGenericRec".to_string(),
    );
    objects_b.insert(
        "30000000-0000-4000-8000-000000000001".to_string(),
        "RnGenericRec".to_string(),
    );

    let issue_1 = IssueEntry {
        guid: "30000000-0000-4000-8000-000000000001".to_string(),
        number: Some(1),
        raw_number: "1".to_string(),
        title: "First".to_string(),
        status: "open".to_string(),
        parent_guid: None,
        raw_parent: None,
        position: Some(1),
        data: BTreeMap::from([
            ("by".to_string(), "alice".to_string()),
            ("area".to_string(), "morph".to_string()),
        ]),
        description: Vec::new(),
        discussion: Vec::new(),
        further_questions: Vec::new(),
    };
    let issue_2 = IssueEntry {
        guid: "30000000-0000-4000-8000-000000000002".to_string(),
        number: Some(2),
        raw_number: "2".to_string(),
        title: "Second".to_string(),
        status: "open".to_string(),
        parent_guid: Some("30000000-0000-4000-8000-000000000001".to_string()),
        raw_parent: None,
        position: Some(2),
        data: BTreeMap::new(),
        description: Vec::new(),
        discussion: Vec::new(),
        further_questions: Vec::new(),
    };

    let src_a = ExportSource {
        project_name: Some("demo".to_string()),
        default_analysis_ws: "en".to_string(),
        default_vernacular_ws: None,
        known_objects: objects_a,
        guide_records: Vec::new(),
        open_issues: vec![issue_2.clone(), issue_1.clone()],
    };
    let src_b = ExportSource {
        project_name: Some("demo".to_string()),
        default_analysis_ws: "en".to_string(),
        default_vernacular_ws: None,
        known_objects: objects_b,
        guide_records: Vec::new(),
        open_issues: vec![issue_1, issue_2],
    };

    assert_eq!(export_project(&src_a), export_project(&src_b));
}
