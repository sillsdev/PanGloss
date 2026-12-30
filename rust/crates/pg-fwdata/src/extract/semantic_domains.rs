//! Optional FieldWorks `CmSemanticDomain` extraction for `LexSense.SemanticDomains`.

use std::collections::{BTreeMap, BTreeSet};

use pg_snapshot::{Guid, Lexicon, SemanticDomain};

use super::{Ctx, ReferenceResolution};
use crate::xml::Record;

/// Extracts sense-to-domain GUIDs and referenced domains plus ancestors; empty when no sense references a domain.
pub(crate) fn extract_semantic_domains(
    ctx: &mut Ctx<'_>,
    lang_project: Option<&Record>,
    lexicon: &Lexicon,
) -> (BTreeMap<Guid, SemanticDomain>, BTreeMap<Guid, Vec<Guid>>) {
    let mut sense_semantic_domains = BTreeMap::new();
    for entry in &lexicon.entries {
        for sense in &entry.senses {
            let Some(sense_rec) = ctx.get(&sense.guid) else {
                continue;
            };
            let domain_guids = sense_rec.node.objsur_list("SemanticDomains");
            if !domain_guids.is_empty() {
                sense_semantic_domains.insert(sense.guid.clone(), domain_guids);
            }
        }
    }
    if sense_semantic_domains.is_empty() {
        return (BTreeMap::new(), BTreeMap::new());
    }

    let parent_by_guid = build_parent_map(ctx, lang_project);
    let mut semantic_domains = BTreeMap::new();
    for (sense_guid, domain_guids) in &sense_semantic_domains {
        let Some(sense_rec) = ctx.get(sense_guid) else {
            continue;
        };
        for dom_guid in domain_guids {
            match ctx.resolve_reference(dom_guid, "CmSemanticDomain") {
                ReferenceResolution::Found(_) => {
                    insert_with_ancestors(ctx, dom_guid, &parent_by_guid, &mut semantic_domains);
                }
                resolution => {
                    ctx.require_resolution(
                        dom_guid,
                        "CmSemanticDomain",
                        "senseSemanticDomains",
                        resolution,
                        (sense_rec, "SemanticDomains"),
                    );
                }
            }
        }
    }
    (semantic_domains, sense_semantic_domains)
}

fn build_parent_map(ctx: &Ctx<'_>, lang_project: Option<&Record>) -> BTreeMap<Guid, Guid> {
    let mut parent_by_guid = BTreeMap::new();
    let mut visited = BTreeSet::new();
    if let Some(list_rec) = lang_project
        .and_then(|lp| lp.node.objsur_one("SemanticDomainList"))
        .and_then(|guid| ctx.get(&guid))
        .filter(|rec| rec.class == "CmPossibilityList")
    {
        for root_guid in list_rec.node.objsur_list("Possibilities") {
            walk_children(ctx, &root_guid, &mut visited, &mut parent_by_guid);
        }
    }
    // Covers minimal `.fwdata` graphs that omit `LangProject.SemanticDomainList`.
    for rec in ctx.graph.by_class("CmSemanticDomain") {
        if !visited.contains(&*rec.guid) {
            walk_children(ctx, &rec.guid, &mut visited, &mut parent_by_guid);
        }
    }
    parent_by_guid
}

fn walk_children(
    ctx: &Ctx<'_>,
    root_guid: &str,
    visited: &mut BTreeSet<Guid>,
    parent_by_guid: &mut BTreeMap<Guid, Guid>,
) {
    let mut stack = vec![root_guid.to_string()];
    while let Some(guid) = stack.pop() {
        if !visited.insert(guid.clone()) {
            continue;
        }
        let Some(rec) = ctx.get(&guid).filter(|rec| rec.class == "CmSemanticDomain") else {
            continue;
        };
        for child_guid in rec.node.objsur_list("SubPossibilities") {
            if child_guid != guid
                && !parent_by_guid.contains_key(&child_guid)
                && !reaches_ancestor(parent_by_guid, &guid, &child_guid)
            {
                parent_by_guid.insert(child_guid.clone(), guid.clone());
            }
            if !visited.contains(&child_guid) {
                stack.push(child_guid);
            }
        }
    }
}

fn reaches_ancestor(parent_by_guid: &BTreeMap<Guid, Guid>, start: &str, target: &str) -> bool {
    let mut current = Some(start);
    let mut seen = BTreeSet::new();
    while let Some(guid) = current {
        if guid == target {
            return true;
        }
        if !seen.insert(guid) {
            return false;
        }
        current = parent_by_guid.get(guid).map(String::as_str);
    }
    false
}

fn insert_with_ancestors(
    ctx: &Ctx<'_>,
    start_guid: &str,
    parent_by_guid: &BTreeMap<Guid, Guid>,
    out: &mut BTreeMap<Guid, SemanticDomain>,
) {
    let mut current = Some(start_guid.to_string());
    let mut seen = BTreeSet::new();
    while let Some(guid) = current {
        if !seen.insert(guid.clone()) || out.contains_key(&guid) {
            break;
        }
        let Some(rec) = ctx.get(&guid).filter(|rec| rec.class == "CmSemanticDomain") else {
            break;
        };
        let parent = parent_by_guid.get(&guid).cloned();
        out.insert(
            guid,
            SemanticDomain {
                abbreviation: rec.node.ws_forms("Abbreviation"),
                name: rec.node.ws_forms("Name"),
                parent: parent.clone(),
            },
        );
        current = parent;
    }
}

#[cfg(test)]
mod tests {
    use pg_snapshot::WsForm;

    use crate::extract::{extract, extract_lean};
    use crate::xml::parse_fwdata_reader;

    fn extract_xml(extra: &str) -> (pg_snapshot::Snapshot, Vec<pg_snapshot::Warning>) {
        let xml = format!(
            r#"<?xml version="1.0" encoding="utf-8"?>
<languageproject version="7000072">
  <rt class="LangProject" guid="00000000-0000-0000-0000-000000000001">
    <Name><AUni ws="en">Test</AUni></Name>
    <CurAnalysisWss><Uni>en</Uni></CurAnalysisWss>
    <CurVernWss><Uni>fx</Uni></CurVernWss>
    <LexDb><objsur guid="00000000-0000-0000-0000-000000000002" t="o" /></LexDb>
    <SemanticDomainList><objsur guid="00000000-0000-0000-0000-000000000003" t="o" /></SemanticDomainList>
  </rt>
  <rt class="LexDb" guid="00000000-0000-0000-0000-000000000002" />
  {extra}
</languageproject>"#
        );
        let graph = parse_fwdata_reader(xml.as_bytes()).expect("parse fwdata");
        extract(&graph, "Test").expect("extract snapshot")
    }

    fn ws(tag: &str, form: &str) -> WsForm {
        WsForm {
            ws: tag.to_string(),
            form: form.to_string(),
        }
    }

    #[test]
    fn extracts_nested_semantic_domain_hierarchy_for_top_and_subsenses() {
        let extra = r#"
  <rt class="CmPossibilityList" guid="00000000-0000-0000-0000-000000000003">
    <Possibilities>
      <objsur guid="dom-root" t="o" />
      <objsur guid="dom-unused" t="o" />
    </Possibilities>
  </rt>
  <rt class="CmSemanticDomain" guid="dom-root">
    <Abbreviation><AUni ws="en">6</AUni></Abbreviation>
    <Name><AUni ws="en">Work and occupation</AUni></Name>
    <SubPossibilities><objsur guid="dom-mid" t="o" /></SubPossibilities>
  </rt>
  <rt class="CmSemanticDomain" guid="dom-mid">
    <Abbreviation><AUni ws="en">6.5</AUni></Abbreviation>
    <Name><AUni ws="en">Working with land</AUni></Name>
    <SubPossibilities><objsur guid="dom-leaf" t="o" /></SubPossibilities>
  </rt>
  <rt class="CmSemanticDomain" guid="dom-leaf">
    <Abbreviation><AUni ws="en">6.5.2</AUni><AUni ws="fr">6.5.2</AUni></Abbreviation>
    <Name><AUni ws="en">City</AUni><AUni ws="fr">Ville</AUni></Name>
  </rt>
  <rt class="CmSemanticDomain" guid="dom-unused">
    <Abbreviation><AUni ws="en">9</AUni></Abbreviation>
    <Name><AUni ws="en">Grammar</AUni></Name>
  </rt>
  <rt class="MoStemAllomorph" guid="allo-1">
    <MorphType><objsur guid="d7f713e8-e8cf-11d3-9764-00c04f186933" t="r" /></MorphType>
    <Form><AUni ws="fx">kora</AUni></Form>
  </rt>
  <rt class="LexSense" guid="sense-top">
    <Gloss><AUni ws="en">town</AUni></Gloss>
    <SemanticDomains><objsur guid="dom-leaf" t="r" /></SemanticDomains>
    <Senses><objsur guid="sense-sub" t="o" /></Senses>
  </rt>
  <rt class="LexSense" guid="sense-sub">
    <Gloss><AUni ws="en">district</AUni></Gloss>
    <SemanticDomains>
      <objsur guid="dom-mid" t="r" />
      <objsur guid="dom-leaf" t="r" />
    </SemanticDomains>
  </rt>
  <rt class="LexEntry" guid="entry-1">
    <LexemeForm><objsur guid="allo-1" t="o" /></LexemeForm>
    <Senses><objsur guid="sense-top" t="o" /></Senses>
  </rt>"#;

        let (snap, warnings) = extract_xml(extra);
        assert!(warnings.is_empty(), "unexpected warnings: {warnings:?}");
        assert_eq!(
            snap.sense_semantic_domain_guids("sense-top"),
            &["dom-leaf".to_string()]
        );
        assert_eq!(
            snap.sense_semantic_domain_guids("sense-sub"),
            &["dom-mid".to_string(), "dom-leaf".to_string()]
        );
        assert!(snap.semantic_domains.contains_key("dom-root"));
        assert!(snap.semantic_domains.contains_key("dom-mid"));
        assert!(snap.semantic_domains.contains_key("dom-leaf"));
        assert!(!snap.semantic_domains.contains_key("dom-unused"));

        let leaf = &snap.semantic_domains["dom-leaf"];
        assert_eq!(
            leaf.abbreviation,
            vec![ws("en", "6.5.2"), ws("fr", "6.5.2")]
        );
        assert_eq!(leaf.name, vec![ws("en", "City"), ws("fr", "Ville")]);
        assert_eq!(leaf.parent.as_deref(), Some("dom-mid"));
        assert_eq!(
            snap.semantic_domains["dom-mid"].parent.as_deref(),
            Some("dom-root")
        );
        assert_eq!(snap.semantic_domains["dom-root"].parent, None);

        let xml = format!(
            r#"<?xml version="1.0" encoding="utf-8"?>
<languageproject version="7000072">
  <rt class="LangProject" guid="00000000-0000-0000-0000-000000000001">
    <Name><AUni ws="en">Test</AUni></Name>
    <CurAnalysisWss><Uni>en</Uni></CurAnalysisWss>
    <CurVernWss><Uni>fx</Uni></CurVernWss>
    <LexDb><objsur guid="00000000-0000-0000-0000-000000000002" t="o" /></LexDb>
    <SemanticDomainList><objsur guid="00000000-0000-0000-0000-000000000003" t="o" /></SemanticDomainList>
  </rt>
  <rt class="LexDb" guid="00000000-0000-0000-0000-000000000002" />
  {extra}
</languageproject>"#
        );
        let graph = parse_fwdata_reader(xml.as_bytes()).expect("parse fwdata");
        let (lean_snap, _) = extract_lean(&graph, "Test").expect("extract lean");
        assert_eq!(lean_snap.semantic_domains, snap.semantic_domains);
        assert_eq!(
            lean_snap.sense_semantic_domains,
            snap.sense_semantic_domains
        );
    }

    #[test]
    fn unreferenced_domains_are_omitted_with_zero_json_fields() {
        let extra = r#"
  <rt class="CmPossibilityList" guid="00000000-0000-0000-0000-000000000003">
    <Possibilities><objsur guid="dom-1" t="o" /></Possibilities>
  </rt>
  <rt class="CmSemanticDomain" guid="dom-1">
    <Abbreviation><AUni ws="en">1</AUni></Abbreviation>
    <Name><AUni ws="en">Universe</AUni></Name>
  </rt>
  <rt class="MoStemAllomorph" guid="allo-1">
    <MorphType><objsur guid="d7f713e8-e8cf-11d3-9764-00c04f186933" t="r" /></MorphType>
    <Form><AUni ws="fx">tala</AUni></Form>
  </rt>
  <rt class="LexSense" guid="sense-1">
    <Gloss><AUni ws="en">star</AUni></Gloss>
  </rt>
  <rt class="LexEntry" guid="entry-1">
    <LexemeForm><objsur guid="allo-1" t="o" /></LexemeForm>
    <Senses><objsur guid="sense-1" t="o" /></Senses>
  </rt>"#;

        let (snap, warnings) = extract_xml(extra);
        assert!(warnings.is_empty(), "unexpected warnings: {warnings:?}");
        assert!(snap.semantic_domains.is_empty());
        assert!(snap.sense_semantic_domains.is_empty());
        let json = snap.to_json();
        assert!(!json.contains("semanticDomains"));
        assert!(!json.contains("senseSemanticDomains"));
    }

    #[test]
    fn dangling_and_wrong_class_domain_refs_warn_and_keep_guids() {
        let extra = r#"
  <rt class="CmPossibilityList" guid="00000000-0000-0000-0000-000000000003" />
  <rt class="CmPossibility" guid="wrong-class">
    <Name><AUni ws="en">Not a domain</AUni></Name>
  </rt>
  <rt class="MoStemAllomorph" guid="allo-1">
    <MorphType><objsur guid="d7f713e8-e8cf-11d3-9764-00c04f186933" t="r" /></MorphType>
    <Form><AUni ws="fx">mora</AUni></Form>
  </rt>
  <rt class="LexSense" guid="sense-1">
    <Gloss><AUni ws="en">hill</AUni></Gloss>
    <SemanticDomains>
      <objsur guid="missing-dom" t="r" />
      <objsur guid="wrong-class" t="r" />
    </SemanticDomains>
  </rt>
  <rt class="LexEntry" guid="entry-1">
    <LexemeForm><objsur guid="allo-1" t="o" /></LexemeForm>
    <Senses><objsur guid="sense-1" t="o" /></Senses>
  </rt>"#;

        let (snap, warnings) = extract_xml(extra);
        assert_eq!(
            snap.sense_semantic_domain_guids("sense-1"),
            &["missing-dom".to_string(), "wrong-class".to_string()]
        );
        assert!(snap.semantic_domains.is_empty());
        assert_eq!(warnings.len(), 2, "warnings: {warnings:?}");
        assert!(warnings
            .iter()
            .any(|w| w.code == crate::extract::codes::DANGLING_REFERENCE.wire()));
        assert!(warnings
            .iter()
            .any(|w| w.code == crate::extract::codes::UNEXPECTED_CLASS.wire()));
    }

    #[test]
    fn cycles_in_sub_possibilities_terminate_cleanly() {
        let extra = r#"
  <rt class="CmPossibilityList" guid="00000000-0000-0000-0000-000000000003">
    <Possibilities><objsur guid="dom-a" t="o" /></Possibilities>
  </rt>
  <rt class="CmSemanticDomain" guid="dom-a">
    <Abbreviation><AUni ws="en">1</AUni></Abbreviation>
    <Name><AUni ws="en">A</AUni></Name>
    <SubPossibilities><objsur guid="dom-b" t="o" /></SubPossibilities>
  </rt>
  <rt class="CmSemanticDomain" guid="dom-b">
    <Abbreviation><AUni ws="en">1.1</AUni></Abbreviation>
    <Name><AUni ws="en">B</AUni></Name>
    <SubPossibilities><objsur guid="dom-a" t="o" /></SubPossibilities>
  </rt>
  <rt class="MoStemAllomorph" guid="allo-1">
    <MorphType><objsur guid="d7f713e8-e8cf-11d3-9764-00c04f186933" t="r" /></MorphType>
    <Form><AUni ws="fx">sela</AUni></Form>
  </rt>
  <rt class="LexSense" guid="sense-1">
    <Gloss><AUni ws="en">loop</AUni></Gloss>
    <SemanticDomains><objsur guid="dom-b" t="r" /></SemanticDomains>
  </rt>
  <rt class="LexEntry" guid="entry-1">
    <LexemeForm><objsur guid="allo-1" t="o" /></LexemeForm>
    <Senses><objsur guid="sense-1" t="o" /></Senses>
  </rt>"#;

        let (snap, warnings) = extract_xml(extra);
        assert!(warnings.is_empty(), "unexpected warnings: {warnings:?}");
        assert_eq!(snap.semantic_domains.len(), 2);
        assert_eq!(snap.semantic_domains["dom-a"].parent, None);
        assert_eq!(
            snap.semantic_domains["dom-b"].parent.as_deref(),
            Some("dom-a")
        );
    }

    #[test]
    fn unread_semantic_domain_fields_are_pruned_at_parse_time() {
        let extra = r#"
  <rt class="CmPossibilityList" guid="00000000-0000-0000-0000-000000000003">
    <Possibilities><objsur guid="dom-1" t="o" /></Possibilities>
  </rt>
  <rt class="CmSemanticDomain" guid="dom-1">
    <Abbreviation><AUni ws="en">1</AUni></Abbreviation>
    <Name><AUni ws="en">Universe</AUni></Name>
    <Description><AStr ws="en"><Run ws="en">Large unread description</Run></AStr></Description>
    <Questions><CmDomainQ><Question><AUni ws="en">What?</AUni></Question></CmDomainQ></Questions>
    <SubPossibilities />
  </rt>"#;
        let xml = format!(
            r#"<?xml version="1.0" encoding="utf-8"?>
<languageproject version="7000072">
  <rt class="LangProject" guid="00000000-0000-0000-0000-000000000001">
    <CurAnalysisWss><Uni>en</Uni></CurAnalysisWss>
    <CurVernWss><Uni>fx</Uni></CurVernWss>
    <LexDb><objsur guid="00000000-0000-0000-0000-000000000002" t="o" /></LexDb>
    <SemanticDomainList><objsur guid="00000000-0000-0000-0000-000000000003" t="o" /></SemanticDomainList>
  </rt>
  <rt class="LexDb" guid="00000000-0000-0000-0000-000000000002" />
  {extra}
</languageproject>"#
        );
        let graph = parse_fwdata_reader(xml.as_bytes()).expect("parse fwdata");
        let rec = graph.get("dom-1").expect("semantic domain retained");
        let tags: Vec<&str> = rec.node.children.iter().map(|c| &*c.tag).collect();
        assert_eq!(tags, vec!["Abbreviation", "Name", "SubPossibilities"]);
    }
}
