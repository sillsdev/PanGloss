//! Human-approved `WfiGloss` extraction via `CmAgent` (`Human == true`) -> `Approves` -> `WfiAnalysis.Evaluations` -> `Meanings` -> `WfiGloss.Form`.

use std::collections::{BTreeMap, HashSet};

use unicode_normalization::UnicodeNormalization;

use crate::xml::RawGraph;

/// Extracts human-approved `WfiGloss` forms keyed by wordform surface form, deduped in `(wordform_guid, Analyses, Meanings)` order.
pub(crate) fn extract(
    graph: &RawGraph,
    vernacular_writing_systems: &[String],
    analysis_writing_systems: &[String],
) -> BTreeMap<String, Vec<String>> {
    let human_approved_evals = collect_human_approved_evals(graph);
    if human_approved_evals.is_empty() {
        return BTreeMap::new();
    }

    let mut wordforms: Vec<_> = graph.by_class("WfiWordform").collect();
    wordforms.sort_by_key(|left| canonical_guid(&left.guid));

    let mut result: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for wordform in wordforms {
        let Some(surface) =
            preferred_non_empty(&wordform.node, "Form", vernacular_writing_systems, true)
        else {
            continue;
        };

        for analysis_guid in wordform.node.objsur_list("Analyses") {
            let Some(analysis) = graph
                .get(&analysis_guid)
                .filter(|record| record.class == "WfiAnalysis")
            else {
                continue;
            };
            let approved = analysis
                .node
                .objsur_list("Evaluations")
                .iter()
                .filter(|eval_guid| !eval_guid.trim().is_empty())
                .any(|eval_guid| human_approved_evals.contains(&canonical_guid(eval_guid)));
            if !approved {
                continue;
            }

            for gloss_guid in analysis.node.objsur_list("Meanings") {
                let Some(gloss) = graph
                    .get(&gloss_guid)
                    .filter(|record| record.class == "WfiGloss")
                else {
                    continue;
                };
                let Some(form) =
                    preferred_non_empty(&gloss.node, "Form", analysis_writing_systems, false)
                else {
                    continue;
                };
                let bucket = result.entry(surface.clone()).or_default();
                if !bucket.contains(&form) {
                    bucket.push(form);
                }
            }
        }
    }

    result
}

fn collect_human_approved_evals(graph: &RawGraph) -> HashSet<String> {
    let mut evals = HashSet::new();
    for agent in graph.by_class("CmAgent") {
        // Match strictly on `Human == true`, never agent `Name` (human agents may have empty names).
        if agent.node.val_bool("Human") != Some(true) {
            continue;
        }
        for eval_guid in agent.node.objsur_list("Approves") {
            if !eval_guid.trim().is_empty() {
                evals.insert(canonical_guid(&eval_guid));
            }
        }
    }
    evals
}

fn preferred_non_empty(
    node: &crate::node::Node,
    field: &str,
    preferred_writing_systems: &[String],
    fallback_any: bool,
) -> Option<String> {
    let forms = node.ws_forms(field);
    let clean = |raw: &str| -> Option<String> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.nfc().collect())
        }
    };

    for ws in preferred_writing_systems {
        if let Some(val) = forms
            .iter()
            .filter(|f| f.ws == *ws)
            .find_map(|f| clean(&f.form))
        {
            return Some(val);
        }
        if let Some(val) = forms
            .iter()
            .filter(|f| f.ws.eq_ignore_ascii_case(ws))
            .find_map(|f| clean(&f.form))
        {
            return Some(val);
        }
    }

    if preferred_writing_systems.is_empty() {
        if let Some(val) = forms
            .iter()
            .filter(|f| f.ws.eq_ignore_ascii_case("en"))
            .find_map(|f| clean(&f.form))
        {
            return Some(val);
        }
        if let Some(val) = forms
            .iter()
            .filter(|f| {
                f.ws.split('-')
                    .next()
                    .is_some_and(|l| l.eq_ignore_ascii_case("en"))
            })
            .find_map(|f| clean(&f.form))
        {
            return Some(val);
        }
        return forms.iter().find_map(|f| clean(&f.form));
    }

    if fallback_any {
        return forms.iter().find_map(|f| clean(&f.form));
    }

    None
}

fn canonical_guid(guid: &str) -> String {
    pg_snapshot::canonical_guid(guid).unwrap_or_else(|| guid.to_ascii_lowercase())
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    fn import_with_extra(extra: &str) -> (pg_snapshot::Snapshot, crate::ImportReport) {
        let base = include_str!("../../tests/data/fixture.fwdata");
        let text = base.replace("</languageproject>", &format!("{extra}</languageproject>"));
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("invented.fwdata");
        std::fs::write(&path, text).unwrap();
        crate::import_file(&path).unwrap()
    }

    fn cm_agent(
        guid: &str,
        human: &str,
        name: Option<&str>,
        approves: &[&str],
        disapproves: &[&str],
    ) -> String {
        let name_xml = match name {
            Some(n) => format!("<Name><AUni ws=\"en\">{n}</AUni></Name>"),
            None => String::new(),
        };
        let app_xml: String = approves
            .iter()
            .map(|g| format!("<objsur guid=\"{g}\" t=\"o\" />"))
            .collect();
        let dis_xml: String = disapproves
            .iter()
            .map(|g| format!("<objsur guid=\"{g}\" t=\"o\" />"))
            .collect();
        format!(
            "<rt class=\"CmAgent\" guid=\"{guid}\">\n<Human val=\"{human}\" />\n{name_xml}<Approves>{app_xml}</Approves>\n<Disapproves>{dis_xml}</Disapproves>\n</rt>\n"
        )
    }

    fn wfi_gloss(guid: &str, owner: &str, ws_forms: &[(&str, &str)]) -> String {
        let forms: String = ws_forms
            .iter()
            .map(|(ws, text)| format!("<AUni ws=\"{ws}\">{text}</AUni>"))
            .collect();
        format!("<rt class=\"WfiGloss\" guid=\"{guid}\" ownerguid=\"{owner}\"><Form>{forms}</Form></rt>\n")
    }

    fn wfi_analysis(guid: &str, owner: &str, evals: &[&str], meanings: &[&str]) -> String {
        let e: String = evals
            .iter()
            .map(|g| format!("<objsur guid=\"{g}\" t=\"r\" />"))
            .collect();
        let m: String = meanings
            .iter()
            .map(|g| format!("<objsur guid=\"{g}\" t=\"o\" />"))
            .collect();
        format!(
            "<rt class=\"WfiAnalysis\" guid=\"{guid}\" ownerguid=\"{owner}\"><Evaluations>{e}</Evaluations><Meanings>{m}</Meanings></rt>\n"
        )
    }

    fn wfi_wordform(guid: &str, form: &str, analyses: &[&str]) -> String {
        let a: String = analyses
            .iter()
            .map(|g| format!("<objsur guid=\"{g}\" t=\"o\" />"))
            .collect();
        format!(
            "<rt class=\"WfiWordform\" guid=\"{guid}\"><Checksum val=\"0\" /><Form><AUni ws=\"fx\">{form}</AUni></Form><Analyses>{a}</Analyses></rt>\n"
        )
    }

    #[test]
    fn extracts_human_approved_gloss_and_skips_unapproved_and_non_human() {
        let human_eval = "10000000-0000-0000-0000-000000000001";
        let parser_eval = "10000000-0000-0000-0000-000000000002";
        let human_disapproved = "10000000-0000-0000-0000-000000000003";

        let extra = [
            // Human agent with empty name — must still match via Human == "true".
            cm_agent(
                "20000000-0000-0000-0000-000000000001",
                "true",
                Some(""),
                &[human_eval],
                &[human_disapproved],
            ),
            // Non-human parser agent — its approvals must be ignored.
            cm_agent(
                "20000000-0000-0000-0000-000000000002",
                "false",
                Some("Parser"),
                &[parser_eval],
                &[],
            ),
            wfi_gloss(
                "30000000-0000-0000-0000-000000000001",
                "40000000-0000-0000-0000-000000000001",
                &[("en", "bright stone")],
            ),
            wfi_gloss(
                "30000000-0000-0000-0000-000000000002",
                "40000000-0000-0000-0000-000000000002",
                &[("en", "parser guess")],
            ),
            wfi_gloss(
                "30000000-0000-0000-0000-000000000003",
                "40000000-0000-0000-0000-000000000003",
                &[("en", "rejected reading")],
            ),
            wfi_analysis(
                "40000000-0000-0000-0000-000000000001",
                "50000000-0000-0000-0000-000000000001",
                &[human_eval],
                &["30000000-0000-0000-0000-000000000001"],
            ),
            wfi_analysis(
                "40000000-0000-0000-0000-000000000002",
                "50000000-0000-0000-0000-000000000002",
                &[parser_eval],
                &["30000000-0000-0000-0000-000000000002"],
            ),
            wfi_analysis(
                "40000000-0000-0000-0000-000000000003",
                "50000000-0000-0000-0000-000000000003",
                &[human_disapproved],
                &["30000000-0000-0000-0000-000000000003"],
            ),
            wfi_wordform(
                "50000000-0000-0000-0000-000000000001",
                "zopa",
                &["40000000-0000-0000-0000-000000000001"],
            ),
            wfi_wordform(
                "50000000-0000-0000-0000-000000000002",
                "melo",
                &["40000000-0000-0000-0000-000000000002"],
            ),
            wfi_wordform(
                "50000000-0000-0000-0000-000000000003",
                "taku",
                &["40000000-0000-0000-0000-000000000003"],
            ),
        ]
        .concat();

        let (snapshot, report) = import_with_extra(&extra);
        let mut expected = BTreeMap::new();
        expected.insert("zopa".to_string(), vec!["bright stone".to_string()]);
        assert_eq!(report.wfi_glosses, expected);
        // Default import must leave snapshot.wfi_glosses empty.
        assert!(snapshot.wfi_glosses.is_empty());
    }

    #[test]
    fn preserves_multiple_glosses_deterministically_dedupes_and_skips_empty_forms() {
        let eval = "11000000-0000-0000-0000-000000000001";
        let extra = [
            cm_agent(
                "21000000-0000-0000-0000-000000000001",
                "true",
                None,
                &[eval],
                &[],
            ),
            wfi_gloss(
                "31000000-0000-0000-0000-000000000001",
                "41000000-0000-0000-0000-000000000001",
                &[("en", "first gloss")],
            ),
            wfi_gloss(
                "31000000-0000-0000-0000-000000000002",
                "41000000-0000-0000-0000-000000000001",
                &[("en", "   ")],
            ),
            wfi_gloss(
                "31000000-0000-0000-0000-000000000003",
                "41000000-0000-0000-0000-000000000001",
                &[("en", "second gloss")],
            ),
            wfi_gloss(
                "31000000-0000-0000-0000-000000000004",
                "41000000-0000-0000-0000-000000000001",
                &[("en", "first gloss")],
            ),
            wfi_gloss(
                "31000000-0000-0000-0000-000000000005",
                "41000000-0000-0000-0000-000000000001",
                &[("zz", "wrong ws")],
            ),
            wfi_analysis(
                "41000000-0000-0000-0000-000000000001",
                "51000000-0000-0000-0000-000000000001",
                &[eval],
                &[
                    "31000000-0000-0000-0000-000000000001",
                    "31000000-0000-0000-0000-000000000002",
                    "31000000-0000-0000-0000-000000000003",
                    "31000000-0000-0000-0000-000000000004",
                    "31000000-0000-0000-0000-000000000005",
                ],
            ),
            wfi_wordform(
                "51000000-0000-0000-0000-000000000001",
                "nari",
                &["41000000-0000-0000-0000-000000000001"],
            ),
        ]
        .concat();

        let (_, report) = import_with_extra(&extra);
        assert_eq!(
            report.wfi_glosses.get("nari"),
            Some(&vec!["first gloss".to_string(), "second gloss".to_string()])
        );
    }

    #[test]
    fn empty_analysis_ws_is_not_mistaken_for_human_agent_with_name() {
        let eval = "12000000-0000-0000-0000-000000000001";
        let extra = [
            cm_agent(
                "22000000-0000-0000-0000-000000000001",
                "true",
                Some(""),
                &[eval],
                &[],
            ),
            wfi_gloss(
                "32000000-0000-0000-0000-000000000001",
                "42000000-0000-0000-0000-000000000001",
                &[("en", "calm river")],
            ),
            wfi_analysis(
                "42000000-0000-0000-0000-000000000001",
                "52000000-0000-0000-0000-000000000001",
                &[eval.to_ascii_uppercase().as_str()],
                &["32000000-0000-0000-0000-000000000001"],
            ),
            wfi_wordform(
                "52000000-0000-0000-0000-000000000001",
                "lumo",
                &["42000000-0000-0000-0000-000000000001"],
            ),
        ]
        .concat();

        let (with_gloss, report) = import_with_extra(&extra);
        assert_eq!(
            report.wfi_glosses.get("lumo"),
            Some(&vec!["calm river".to_string()])
        );
        // Comparing against base fixture without CmAgent/WfiGloss proves grammar_hash invariance.
        let (base_snap, _) = import_with_extra("");
        assert_eq!(with_gloss.grammar_hash(), base_snap.grammar_hash());
    }

    #[test]
    fn empty_eval_guid_never_approves_an_unapproved_analysis() {
        let extra = [
            cm_agent(
                "23000000-0000-0000-0000-000000000001",
                "true",
                Some(""),
                &["", "   "],
                &[],
            ),
            wfi_gloss(
                "33000000-0000-0000-0000-000000000001",
                "43000000-0000-0000-0000-000000000001",
                &[("en", "false approval")],
            ),
            wfi_analysis(
                "43000000-0000-0000-0000-000000000001",
                "53000000-0000-0000-0000-000000000001",
                &[""],
                &["33000000-0000-0000-0000-000000000001"],
            ),
            wfi_wordform(
                "53000000-0000-0000-0000-000000000001",
                "pavo",
                &["43000000-0000-0000-0000-000000000001"],
            ),
        ]
        .concat();

        let (_, report) = import_with_extra(&extra);
        assert!(report.wfi_glosses.is_empty(), "{:?}", report.wfi_glosses);
    }

    #[test]
    fn duplicate_ws_entries_skip_whitespace_only_first_element() {
        let eval = "14000000-0000-0000-0000-000000000001";
        let extra = [
            cm_agent(
                "24000000-0000-0000-0000-000000000001",
                "true",
                None,
                &[eval],
                &[],
            ),
            wfi_gloss(
                "34000000-0000-0000-0000-000000000001",
                "44000000-0000-0000-0000-000000000001",
                &[("en", "   "), ("en", "real gloss")],
            ),
            wfi_analysis(
                "44000000-0000-0000-0000-000000000001",
                "54000000-0000-0000-0000-000000000001",
                &[eval],
                &["34000000-0000-0000-0000-000000000001"],
            ),
            wfi_wordform(
                "54000000-0000-0000-0000-000000000001",
                "selo",
                &["44000000-0000-0000-0000-000000000001"],
            ),
        ]
        .concat();

        let (_, report) = import_with_extra(&extra);
        assert_eq!(
            report.wfi_glosses.get("selo"),
            Some(&vec!["real gloss".to_string()])
        );
    }
}
