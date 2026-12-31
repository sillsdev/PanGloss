//! Extracts authored `silfw://` links, structural text references, and shared-morpheme links from interlinear texts and merges them into a `ProjectExport` link list.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use crate::export::{
    canonical_guid, nfc, percent_decode_simple, LinkEntry, LinkOrigin, ProjectExport,
};
use crate::StaleTarget;

/// Authored `silfw://` reference discovered inside an interlinear text paragraph, translation, or note.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextSilfwRef {
    pub from_guid: String,
    pub target_guid: String,
    pub raw_url: String,
    pub tool: Option<String>,
    pub text: Option<String>,
}

/// Morpheme and entry GUIDs used by one stored `WfiAnalysis` in an exported text.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TextAnalysisRef {
    pub analysis_guid: String,
    pub entry_guids: BTreeSet<String>,
    pub allomorph_guids: BTreeSet<String>,
    pub msa_guids: BTreeSet<String>,
    pub sense_guids: BTreeSet<String>,
}

/// Links and morpheme references collected while exporting one interlinear text.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TextLinkData {
    pub text_guid: String,
    pub authored_links: Vec<TextSilfwRef>,
    pub analysis_guids: BTreeSet<String>,
    pub entry_guids: BTreeSet<String>,
    pub analyses: Vec<TextAnalysisRef>,
    pub stale_targets: Vec<StaleTarget>,
}

/// Extracts a `TextSilfwRef` from a raw `externalLink`, `link`, or `objData` value if it contains a `silfw://` URL with a `guid` parameter.
pub(crate) fn parse_silfw_ref(
    from_guid: &str,
    raw_value: &str,
    run_text: &str,
) -> Option<TextSilfwRef> {
    let url = extract_silfw_url(raw_value)?;
    let query = url.split_once('?').map(|(_, q)| q).unwrap_or_default();
    let decoded = percent_decode_simple(query);
    let mut target_guid = None;
    let mut tool = None;
    for pair in decoded.split('&') {
        let Some((k, v)) = pair.split_once('=') else {
            continue;
        };
        let key = k.trim().to_ascii_lowercase();
        let val = v.trim();
        if val.is_empty() {
            continue;
        }
        match key.as_str() {
            "guid" => target_guid = Some(canonical_guid(val)),
            "tool" => tool = Some(val.to_string()),
            _ => {}
        }
    }
    let target_guid = target_guid?;
    let trimmed_text = run_text.trim();
    Some(TextSilfwRef {
        from_guid: canonical_guid(from_guid),
        target_guid,
        raw_url: url,
        tool,
        text: (!trimmed_text.is_empty()).then(|| nfc(run_text)),
    })
}

fn extract_silfw_url(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let lower = trimmed.to_ascii_lowercase();
    let pos = lower.find("silfw://")?;
    let token = trimmed[pos..]
        .split(|c: char| c.is_whitespace() || c == '"' || c == '\'')
        .next()
        .unwrap_or_default();
    (!token.is_empty()).then(|| token.to_string())
}

/// Merges text authored links, structural text references, dangling text targets, and derived shared-morpheme links into `exported`.
pub fn merge_text_links(
    exported: &mut ProjectExport,
    text_links: &[TextLinkData],
    known_objects: &BTreeMap<String, String>,
) {
    let guide_guids: HashSet<String> = exported
        .guide
        .iter()
        .map(|doc| canonical_guid(&doc.guid))
        .collect();
    // Map each object GUID linked from a Guide section back to the owning Guide section(s).
    let mut target_to_guides: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for link in &exported.links {
        if link.origin == LinkOrigin::Authored && guide_guids.contains(&link.from) {
            target_to_guides
                .entry(link.to.clone())
                .or_default()
                .insert(link.from.clone());
        }
    }

    for data in text_links {
        let text_guid = canonical_guid(&data.text_guid);
        for authored in &data.authored_links {
            let to = canonical_guid(&authored.target_guid);
            let target_class = known_objects.get(&to).cloned();
            exported.links.push(LinkEntry {
                from: canonical_guid(&authored.from_guid),
                to,
                kind: "silfw".to_string(),
                origin: LinkOrigin::Authored,
                text: authored.text.clone(),
                tool: authored.tool.clone(),
                resolved: target_class.is_some(),
                target_class,
                raw_url: Some(authored.raw_url.clone()),
            });
        }
        for wa in &data.analysis_guids {
            let to = canonical_guid(wa);
            let target_class = known_objects
                .get(&to)
                .cloned()
                .or_else(|| Some("WfiAnalysis".to_string()));
            exported.links.push(LinkEntry {
                from: text_guid.clone(),
                to,
                kind: "text-analysis".to_string(),
                origin: LinkOrigin::Derived,
                text: None,
                tool: None,
                resolved: true,
                target_class,
                raw_url: None,
            });
        }
        for entry in &data.entry_guids {
            let to = canonical_guid(entry);
            let target_class = known_objects
                .get(&to)
                .cloned()
                .or_else(|| Some("LexEntry".to_string()));
            exported.links.push(LinkEntry {
                from: text_guid.clone(),
                to,
                kind: "text-entry".to_string(),
                origin: LinkOrigin::Derived,
                text: None,
                tool: None,
                resolved: true,
                target_class,
                raw_url: None,
            });
        }
        for stale in &data.stale_targets {
            let to = canonical_guid(&stale.guid);
            let target_class = known_objects.get(&to).cloned();
            exported.links.push(LinkEntry {
                from: text_guid.clone(),
                to,
                kind: format!("text-{}", stale.kind),
                origin: LinkOrigin::Derived,
                text: stale.context.clone(),
                tool: None,
                resolved: false,
                target_class,
                raw_url: None,
            });
        }
        for analysis in &data.analyses {
            let from = canonical_guid(&analysis.analysis_guid);
            let shared_ids = analysis
                .entry_guids
                .iter()
                .chain(analysis.allomorph_guids.iter())
                .chain(analysis.msa_guids.iter())
                .chain(analysis.sense_guids.iter());
            for id in shared_ids {
                let canon = canonical_guid(id);
                let Some(guides) = target_to_guides.get(&canon) else {
                    continue;
                };
                for guide_guid in guides {
                    let target_class = known_objects
                        .get(guide_guid)
                        .cloned()
                        .or_else(|| Some("CmPossibility".to_string()));
                    exported.links.push(LinkEntry {
                        from: from.clone(),
                        to: guide_guid.clone(),
                        kind: "shared-morpheme".to_string(),
                        origin: LinkOrigin::Derived,
                        text: None,
                        tool: None,
                        resolved: true,
                        target_class,
                        raw_url: None,
                    });
                }
            }
        }
    }

    exported.links.sort();
    exported.links.dedup();
    exported.dangling_links = exported
        .links
        .iter()
        .filter(|l| !l.resolved)
        .cloned()
        .collect();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::export::{
        export_project, links_from, links_to, ExportSource, GuideSection, RichParagraph, RichRun,
        SilfwRef,
    };

    #[test]
    fn merges_text_authored_structural_dangling_and_shared_morpheme_links() {
        let guide_guid = "10000000-0000-4000-8000-000000000010";
        let entry_guid = "21000000-0000-4000-8000-000000000001";
        let allo_guid = "30000000-0000-4000-8000-000000000001";
        let analysis_guid = "71000000-0000-4000-8000-000000000001";
        let text_guid = "10000000-0000-4000-8000-000000000001";
        let missing_guid = "99999999-9999-4000-8000-999999999999";

        let known_objects = BTreeMap::from([
            (guide_guid.to_string(), "CmPossibility".to_string()),
            (entry_guid.to_string(), "LexEntry".to_string()),
            (allo_guid.to_string(), "MoStemAllomorph".to_string()),
            (analysis_guid.to_string(), "WfiAnalysis".to_string()),
            (text_guid.to_string(), "Text".to_string()),
        ]);

        let mut exported = export_project(&ExportSource {
            project_name: Some("demo".to_string()),
            default_analysis_ws: "en".to_string(),
            default_vernacular_ws: Some("qaa".to_string()),
            known_objects: known_objects.clone(),
            guide_records: vec![GuideSection {
                guid: guide_guid.to_string(),
                abbreviation: "GDR-1".to_string(),
                title: "Stems".to_string(),
                description: String::new(),
                parent_guid: None,
                position: 1,
                discussion: vec![RichParagraph {
                    style: "Normal".to_string(),
                    default_ws: None,
                    runs: vec![RichRun {
                        text: "Stem".to_string(),
                        ws: Some("en".to_string()),
                        bold: false,
                        italic: false,
                        named_style: None,
                        silfw_link: Some(SilfwRef {
                            raw_url: format!(
                                "silfw://localhost/link?database=demo&guid={entry_guid}"
                            ),
                            target_guid: entry_guid.to_string(),
                            tool: None,
                            database: Some("demo".to_string()),
                        }),
                    }],
                }],
            }],
            open_issues: Vec::new(),
        });

        let text_links = vec![TextLinkData {
            text_guid: text_guid.to_string(),
            authored_links: vec![
                parse_silfw_ref(
                    text_guid,
                    &format!("silfw://localhost/link?database%3ddemo%26tool%3dlexiconEdit%26guid%3d{{{entry_guid}}}"),
                    "See stem",
                )
                .expect("valid silfw link"),
                parse_silfw_ref(
                    text_guid,
                    &format!("silfw://localhost/link?database=demo&guid={missing_guid}"),
                    "Broken",
                )
                .expect("valid dangling silfw link"),
            ],
            analysis_guids: BTreeSet::from([analysis_guid.to_string()]),
            entry_guids: BTreeSet::from([entry_guid.to_string()]),
            analyses: vec![TextAnalysisRef {
                analysis_guid: analysis_guid.to_string(),
                entry_guids: BTreeSet::from([entry_guid.to_string()]),
                allomorph_guids: BTreeSet::from([allo_guid.to_string()]),
                msa_guids: BTreeSet::new(),
                sense_guids: BTreeSet::new(),
            }],
            stale_targets: vec![StaleTarget {
                guid: "deadbeef-0000-4000-8000-000000000099".to_string(),
                kind: "allomorph".to_string(),
                reason: "missing".to_string(),
                text_guid: Some(text_guid.to_string()),
                context: Some("WfiMorphBundle".to_string()),
            }],
        }];

        merge_text_links(&mut exported, &text_links, &known_objects);

        let from_analysis = links_from(&exported.links, analysis_guid);
        assert_eq!(from_analysis.len(), 1);
        assert_eq!(from_analysis[0].to, guide_guid);
        assert_eq!(from_analysis[0].kind, "shared-morpheme");
        assert_eq!(from_analysis[0].origin, LinkOrigin::Derived);
        assert!(from_analysis[0].resolved);

        let to_guide = links_to(&exported.links, guide_guid);
        assert_eq!(to_guide.len(), 1);
        assert_eq!(to_guide[0].from, analysis_guid);

        let from_text = links_from(&exported.links, text_guid);
        assert!(from_text.iter().any(|l| l.kind == "silfw"
            && l.origin == LinkOrigin::Authored
            && l.resolved
            && l.to == entry_guid));
        assert!(from_text.iter().any(|l| l.kind == "silfw"
            && l.origin == LinkOrigin::Authored
            && !l.resolved
            && l.to == missing_guid));
        assert!(from_text.iter().any(|l| l.kind == "text-analysis"
            && l.origin == LinkOrigin::Derived
            && l.to == analysis_guid));
        assert!(from_text.iter().any(|l| l.kind == "text-entry"
            && l.origin == LinkOrigin::Derived
            && l.to == entry_guid));
        assert!(from_text
            .iter()
            .any(|l| l.kind == "text-allomorph" && l.origin == LinkOrigin::Derived && !l.resolved));

        assert_eq!(exported.dangling_links.len(), 2);
    }
}
