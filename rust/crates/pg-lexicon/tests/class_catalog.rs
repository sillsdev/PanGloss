use pg_lexicon::{ClassCatalog, SignatureId};

const PREFIX: &str = r#"<HermitCrabInput><Language><Name>T</Name>
<PartsOfSpeech><PartOfSpeech id="posN"><Name>noun</Name></PartOfSpeech></PartsOfSpeech>
<Families><Family id="fam">family</Family></Families>
<HeadFeatures><SymbolicFeature id="featNum"><Name>number</Name><Symbols>
<Symbol id="valSg">sg</Symbol><Symbol id="valPl">pl</Symbol>
</Symbols></SymbolicFeature><SymbolicFeature id="featCase"><Name>case</Name><Symbols>
<Symbol id="valNom">nom</Symbol><Symbol id="valAcc">acc</Symbol>
</Symbols></SymbolicFeature><ComplexFeature id="featAgr"><Name>agreement</Name></ComplexFeature></HeadFeatures>
<MorphologicalPhonologicalRuleFeatures>
<MorphologicalPhonologicalRuleFeature id="mprA">same</MorphologicalPhonologicalRuleFeature>
<MorphologicalPhonologicalRuleFeature id="mprB">same</MorphologicalPhonologicalRuleFeature>
</MorphologicalPhonologicalRuleFeatures>
<CharacterDefinitionTable id="t"><Name>T</Name><SegmentDefinitions>
<SegmentDefinition id="a"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
<SegmentDefinition id="b"><Representations><Representation>b</Representation></Representations></SegmentDefinition>
</SegmentDefinitions></CharacterDefinitionTable><NaturalClasses><SegmentNaturalClass id="v"><Name>V</Name><Segment segment="a"/></SegmentNaturalClass></NaturalClasses>
<Strata><Stratum characterDefinitionTable="t"><Name>S</Name><LexicalEntries>"#;
const SUFFIX: &str = "</LexicalEntries></Stratum></Strata></Language></HermitCrabInput>";

fn entry(id: &str, shape: &str, attrs: &str, allo_attrs: &str, fs: &str) -> String {
    let assigned = if fs.is_empty() {
        String::new()
    } else {
        format!("<AssignedHeadFeatures>{fs}</AssignedHeadFeatures>")
    };
    format!(
        r#"<LexicalEntry id="{id}" partOfSpeech="posN" {attrs}>{assigned}<Allomorphs><Allomorph id="a{id}" {allo_attrs}><PhoneticShape>{shape}</PhoneticShape></Allomorph></Allomorphs></LexicalEntry>"#
    )
}

fn load(entries: String) -> pg_grammar::model::Grammar {
    pg_grammar::load(&format!("{PREFIX}{entries}{SUFFIX}")).expect("fixture loads")
}

#[test]
fn exact_signatures_deduplicate_but_subset_superset_and_authored_ids_do_not() {
    let sg = r#"<FeatureValue feature="featNum" symbolValues="valSg"/>"#;
    let grammar = load(
        [
            entry("e1", "a", r#"ruleFeatures="mprA""#, "", sg),
            entry("e2", "b", r#"ruleFeatures="mprA""#, "", sg),
            entry("e3", "a", r#"ruleFeatures="mprA mprB""#, "", sg),
            entry("e4", "b", r#"ruleFeatures="mprB""#, "", sg),
            entry("e5", "a", r#"ruleFeatures="mprA""#, "", ""),
        ]
        .concat(),
    );
    let catalog = ClassCatalog::from_grammar(&grammar).expect("catalog");
    assert_eq!(catalog.len(), 4, "{:#?}", catalog.signatures());
    assert_eq!(
        catalog
            .signatures()
            .iter()
            .map(|s| s.entry_count)
            .sum::<usize>(),
        5
    );
}

#[test]
fn excludes_partial_bound_pattern_and_restricted_entries() {
    let entries = [
        entry("ok", "a", "", "", ""),
        entry("partial", "b", r#"partial="true""#, "", ""),
        entry("bound", "a", "", r#"isBound="true""#, ""),
        entry("pattern", "[V]*", "", "", ""),
        entry("restricted", "b", "", "", "").replace(
            "</Allomorph>",
            "<RequiredEnvironments><Environment/></RequiredEnvironments></Allomorph>",
        ),
        entry("family", "a", r#"family="fam""#, "", ""),
        entry("mixed", "a", "", r#"isBound="true""#, "").replace(
            "</Allomorphs>",
            "<Allomorph id=\"amixedFree\"><PhoneticShape>b</PhoneticShape></Allomorph></Allomorphs>",
        ),
    ]
    .concat();
    let xml = format!("{PREFIX}{entries}</LexicalEntries></Stratum></Strata><MorphemeCoOccurrenceRules><MorphemeCoOccurrenceRule type=\"exclude\" primaryMorpheme=\"ok\" otherMorphemes=\"mixed\" adjacency=\"anywhere\"/></MorphemeCoOccurrenceRules></Language></HermitCrabInput>");
    let grammar = pg_grammar::load(&xml).expect("restricted fixture loads");
    let catalog = ClassCatalog::from_grammar(&grammar).expect("catalog");
    assert_eq!(catalog.len(), 1);
    assert_eq!(catalog.signatures()[0].entry_count, 1);
}

#[test]
fn recursive_authored_identity_changes_and_symbol_order_is_canonical() {
    let nested = r#"<FeatureValue feature="featAgr"><FeatureValue feature="featNum" symbolValues="valPl valSg"/></FeatureValue><FeatureValue feature="featCase" symbolValues="valNom valAcc"/>"#;
    let base = format!("{PREFIX}{}{SUFFIX}", entry("e", "a", "", "", nested));
    let id = |xml: &str| {
        ClassCatalog::from_grammar(&pg_grammar::load(xml).unwrap())
            .unwrap()
            .signatures()[0]
            .id
            .clone()
    };
    let base_id = id(&base);
    assert_ne!(base_id, id(&base.replace("posN", "posChanged")));
    assert_ne!(base_id, id(&base.replace("featCase", "featCaseChanged")));
    assert_ne!(base_id, id(&base.replace("valNom", "valNomChanged")));
    let reordered = base
        .replace(
            "<Symbol id=\"valSg\">sg</Symbol><Symbol id=\"valPl\">pl</Symbol>",
            "<Symbol id=\"valPl\">pl</Symbol><Symbol id=\"valSg\">sg</Symbol>",
        )
        .replace(
            "<SymbolicFeature id=\"featNum\"><Name>number</Name><Symbols>\n<Symbol id=\"valPl\">pl</Symbol><Symbol id=\"valSg\">sg</Symbol>\n</Symbols></SymbolicFeature><SymbolicFeature id=\"featCase\"><Name>case</Name><Symbols>\n<Symbol id=\"valNom\">nom</Symbol><Symbol id=\"valAcc\">acc</Symbol>\n</Symbols></SymbolicFeature>",
            "<SymbolicFeature id=\"featCase\"><Name>case</Name><Symbols>\n<Symbol id=\"valNom\">nom</Symbol><Symbol id=\"valAcc\">acc</Symbol>\n</Symbols></SymbolicFeature><SymbolicFeature id=\"featNum\"><Name>number</Name><Symbols>\n<Symbol id=\"valPl\">pl</Symbol><Symbol id=\"valSg\">sg</Symbol>\n</Symbols></SymbolicFeature>",
        )
        .replace(
            "symbolValues=\"valPl valSg\"",
            "symbolValues=\"valSg valPl\"",
        );
    let reordered_grammar = pg_grammar::load(&reordered).unwrap();
    assert!(
        reordered_grammar
            .syn_features
            .feature_by_xml_id("featCase")
            .unwrap()
            < reordered_grammar
                .syn_features
                .feature_by_xml_id("featNum")
                .unwrap()
    );
    assert_eq!(
        base_id,
        ClassCatalog::from_grammar(&reordered_grammar)
            .unwrap()
            .signatures()[0]
            .id
    );
}

#[test]
fn declaration_order_and_display_renames_do_not_change_identity() {
    let sg = r#"<FeatureValue feature="featNum" symbolValues="valSg"/>"#;
    let a = load(entry("e", "a", r#"ruleFeatures="mprA mprB""#, "", sg));
    let b_prefix = PREFIX.replace(
        "<MorphologicalPhonologicalRuleFeature id=\"mprA\">same</MorphologicalPhonologicalRuleFeature>\n<MorphologicalPhonologicalRuleFeature id=\"mprB\">same</MorphologicalPhonologicalRuleFeature>",
        "<MorphologicalPhonologicalRuleFeature id=\"mprB\">same</MorphologicalPhonologicalRuleFeature>\n<MorphologicalPhonologicalRuleFeature id=\"mprA\">same</MorphologicalPhonologicalRuleFeature>",
    );
    let b_xml = format!(
        "{b_prefix}{}{SUFFIX}",
        entry("e", "a", r#"ruleFeatures="mprB mprA""#, "", sg)
    )
    .replace(">noun<", ">renamed<")
    .replace(">same<", ">renamed-mpr<")
    .replace(">number<", ">renamed-feature<")
    .replace(">sg<", ">renamed-value<");
    let b = pg_grammar::load(&b_xml).expect("renamed fixture loads");
    assert_eq!(
        ClassCatalog::from_grammar(&a).unwrap().signatures()[0].id,
        ClassCatalog::from_grammar(&b).unwrap().signatures()[0].id
    );
}

#[test]
fn canonical_encoding_and_signature_id_are_golden() {
    let grammar = load(entry("e", "a", r#"ruleFeatures="mprA""#, "", ""));
    let catalog = ClassCatalog::from_grammar(&grammar).unwrap();
    let sig = &catalog.signatures()[0];
    assert_eq!(
        sig.canonical_encoding,
        r#"{"pos":"posN","features":[{"id":"__pos__","symbolic":["posN"]}],"mpr":["mprA"]}"#
    );
    assert_eq!(
        sig.id,
        SignatureId::parse("sig_2db1c5e06e900a88b0f2440b82a04be8172f36de6b32f25ad4fe64471c2c1f4c")
            .unwrap()
    );
}

#[test]
fn signature_id_parser_rejects_malformed_values() {
    assert!(SignatureId::parse("sig_short").is_err());
    assert!(SignatureId::parse(&format!("sig_{}", "G".repeat(64))).is_err());
}

#[test]
fn authored_mpr_signatures_survive_wide_numeric_reindexing() {
    let entries = [
        entry("a", "a", r#"ruleFeatures="mprA""#, "", ""),
        entry("b", "b", r#"ruleFeatures="mprB""#, "", ""),
    ]
    .concat();
    let low = load(entries.clone());
    let padding = (0..256).map(|id| format!(r#"<MorphologicalPhonologicalRuleFeature id="padding{id}">padding</MorphologicalPhonologicalRuleFeature>"#)).collect::<String>();
    let wide_xml = format!("{PREFIX}{entries}{SUFFIX}").replace(
        "<MorphologicalPhonologicalRuleFeatures>",
        &format!("<MorphologicalPhonologicalRuleFeatures>{padding}"),
    );
    let wide = pg_grammar::load(&wide_xml).unwrap();
    assert!(wide.entries[0].mpr.contains(pg_grammar::model::MprId(256)));
    assert!(!wide.entries[0].mpr.contains(pg_grammar::model::MprId(0)));
    let before = ClassCatalog::from_grammar(&low).unwrap();
    let after = ClassCatalog::from_grammar(&wide).unwrap();
    assert_eq!(before.signatures(), after.signatures());
    assert_eq!(after.len(), 2);
}

fn info_for(catalog: &ClassCatalog) -> Vec<(String, Vec<String>)> {
    catalog
        .infos_with(std::iter::empty())
        .into_iter()
        .map(|(_, info)| (info.name, info.sample_roots))
        .collect()
}

#[test]
fn class_info_names_the_class_and_picks_at_most_three_distinct_roots_in_grammar_order() {
    let grammar = load(
        [
            entry("e1", "b", r#"ruleFeatures="mprA""#, "", ""),
            entry("e2", "a", r#"ruleFeatures="mprA""#, "", ""),
            entry("e3", "b", r#"ruleFeatures="mprA""#, "", ""),
            entry("e4", "ab", r#"ruleFeatures="mprA""#, "", ""),
            entry("e5", "bb", r#"ruleFeatures="mprA""#, "", ""),
            entry("e6", "a", r#"ruleFeatures="mprB""#, "", ""),
        ]
        .concat(),
    );
    let catalog = ClassCatalog::from_grammar(&grammar).unwrap();
    let again = ClassCatalog::from_grammar(&grammar).unwrap();
    assert_eq!(
        info_for(&catalog),
        info_for(&again),
        "deterministic across loads"
    );
    let infos = catalog.infos_with(std::iter::empty());
    assert_eq!(infos.len(), 2);
    let mut rooted: Vec<_> = infos.iter().map(|(_, i)| i.sample_roots.clone()).collect();
    rooted.sort();
    assert_eq!(rooted, vec![vec!["a"], vec!["b", "a", "ab"]]);
    for (_, info) in &infos {
        assert_eq!(info.name, "noun", "no inflection class: the part of speech");
        assert_eq!(info.parts[0].id, "posN");
        assert!(info
            .parts
            .iter()
            .skip(1)
            .all(|p| p.kind == pg_lexicon::ClassPartKind::RuleFeature));
        assert_eq!(info.abbreviation, None);
        assert_eq!(info.description, None);
    }
}

#[test]
fn class_info_carries_abbreviation_and_description_when_present_and_omits_when_absent() {
    let mut grammar = load(
        [
            entry("e1", "a", r#"ruleFeatures="mprA""#, "", ""),
            entry("e2", "b", "", "", ""),
        ]
        .concat(),
    );
    grammar
        .syn_features
        .set_pos_display(vec![pg_grammar::model::PosDisplayInfo {
            xml_id: "posN".into(),
            abbreviation: Some("n".into()),
            description: Some("Naming words".into()),
        }]);
    // Put mprA into an `inflClasses` group with abbreviation and description.
    let mpr_a_id = grammar
        .mpr_features
        .iter()
        .position(|f| f.xml_id == "mprA")
        .unwrap();
    grammar.mpr_features[mpr_a_id].name = "Class 1/2".into();
    grammar.mpr_features[mpr_a_id].abbreviation = Some("1/2".into());
    grammar.mpr_features[mpr_a_id].description = Some("Animate nouns".into());
    let mut members = pg_grammar::model::MprSet::EMPTY;
    members.insert(pg_grammar::model::MprId(mpr_a_id as u32));
    grammar.mpr_groups.push(pg_grammar::model::MprGroup {
        name: Some("inflClasses".into()),
        match_type: pg_grammar::model::MprGroupMatchType::Any,
        output: pg_grammar::model::MprGroupOutput::Overwrite,
        members,
    });

    let catalog = ClassCatalog::from_grammar(&grammar).unwrap();
    let infos = catalog.infos_with(std::iter::empty());
    let pos_only = infos
        .iter()
        .find(|(_, info)| info.parts.len() == 1)
        .map(|(_, info)| info)
        .unwrap();
    assert_eq!(pos_only.abbreviation.as_deref(), Some("n"));
    assert_eq!(pos_only.description.as_deref(), Some("Naming words"));

    let infl = infos
        .iter()
        .find(|(_, info)| info.parts.len() == 2)
        .map(|(_, info)| info)
        .unwrap();
    assert_eq!(infl.name, "Class 1/2");
    assert_eq!(infl.abbreviation.as_deref(), Some("1/2"));
    assert_eq!(infl.description.as_deref(), Some("Animate nouns"));
    let json = serde_json::to_value(infl).unwrap();
    assert_eq!(json["abbreviation"], "1/2");
    assert_eq!(json["description"], "Animate nouns");

    // Empty-label inflection class falls back to POS for `name`, `abbreviation` and `description`.
    grammar.mpr_features[mpr_a_id].name.clear();
    let fallback_catalog = ClassCatalog::from_grammar(&grammar).unwrap();
    let fallback_infl = fallback_catalog
        .infos_with(std::iter::empty())
        .into_iter()
        .find(|(_, info)| info.parts.len() == 2)
        .map(|(_, info)| info)
        .unwrap();
    assert_eq!(fallback_infl.name, "noun");
    assert_eq!(fallback_infl.abbreviation.as_deref(), Some("n"));
    assert_eq!(fallback_infl.description.as_deref(), Some("Naming words"));
}
