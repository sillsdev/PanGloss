//! Resolves FieldWorks interlinear text records into deterministic `.fw.md` documents and diagnostics.

use std::collections::{BTreeSet, HashMap, HashSet};

use sha2::{Digest, Sha256};
use unicode_normalization::UnicodeNormalization;

use crate::xml::{canonical_guid, preferred_form, Graph, Record};
use crate::{ExportOptions, ExportResult, ExportedText, ParsedWord, StaleTarget, WordParser};

const MORPH_FORM_CLASSES: &[&str] = &["MoStemAllomorph", "MoAffixAllomorph", "MoAffixProcess"];
const MSA_CLASSES: &[&str] = &[
    "MoStemMsa",
    "MoInflAffMsa",
    "MoDerivAffMsa",
    "MoUnclassifiedAffixMsa",
];
const POS_CLASSES: &[&str] = &["PartOfSpeech", "CmPossibility"];

const PREFIX_GUID: &str = "d7f713db-e8cf-11d3-9764-00c04f186933";
const SUFFIX_GUID: &str = "d7f713dd-e8cf-11d3-9764-00c04f186933";
const PROCLITIC_GUID: &str = "d7f713e2-e8cf-11d3-9764-00c04f186933";
const ENCLITIC_GUID: &str = "d7f713e1-e8cf-11d3-9764-00c04f186933";

struct Lookups<'a> {
    graph: &'a Graph,
    vern_ws: Vec<String>,
    anal_ws: Vec<String>,
    project_name: Option<String>,
    human_approved: HashSet<String>,
    human_disapproved: HashSet<String>,
    parser_approved: HashSet<String>,
    gloss_to_analysis: HashMap<String, String>,
    analysis_to_wordform: HashMap<String, String>,
    allomorph_to_entry: HashMap<String, String>,
    msa_to_entry: HashMap<String, String>,
    sense_to_entry: HashMap<String, String>,
}

impl<'a> Lookups<'a> {
    fn build(graph: &'a Graph, project_name: Option<String>) -> Self {
        let lang_project = graph.by_class("LangProject").next();
        let vern_ws = lang_project
            .and_then(|lp| lp.node.uni_text("CurVernWss"))
            .map(split_ws)
            .unwrap_or_default();
        let anal_ws = lang_project
            .and_then(|lp| lp.node.uni_text("CurAnalysisWss"))
            .map(split_ws)
            .unwrap_or_default();

        let mut human_approved = HashSet::new();
        let mut human_disapproved = HashSet::new();
        let mut parser_approved = HashSet::new();
        for agent in graph.by_class("CmAgent") {
            let is_human = agent.node.val_bool("Human") == Some(true);
            for eval_guid in agent.node.objsur_list("Approves") {
                if is_human {
                    human_approved.insert(eval_guid);
                } else {
                    parser_approved.insert(eval_guid);
                }
            }
            if is_human {
                for eval_guid in agent.node.objsur_list("Disapproves") {
                    human_disapproved.insert(eval_guid);
                }
            }
        }

        let mut gloss_to_analysis = HashMap::new();
        for gloss in graph.by_class("WfiGloss") {
            if let Some(owner) = &gloss.owner_guid {
                gloss_to_analysis.insert(gloss.guid.clone(), owner.clone());
            }
        }
        for analysis in graph.by_class("WfiAnalysis") {
            for gloss_guid in analysis.node.objsur_list("Meanings") {
                gloss_to_analysis
                    .entry(gloss_guid)
                    .or_insert_with(|| analysis.guid.clone());
            }
        }

        let mut analysis_to_wordform = HashMap::new();
        for analysis in graph.by_class("WfiAnalysis") {
            if let Some(owner) = &analysis.owner_guid {
                analysis_to_wordform.insert(analysis.guid.clone(), owner.clone());
            }
        }
        for wf in graph.by_class("WfiWordform") {
            for a_guid in wf.node.objsur_list("Analyses") {
                analysis_to_wordform
                    .entry(a_guid)
                    .or_insert_with(|| wf.guid.clone());
            }
        }

        let mut allomorph_to_entry = HashMap::new();
        let mut msa_to_entry = HashMap::new();
        let mut sense_to_entry = HashMap::new();
        for entry in graph.by_class("LexEntry") {
            if let Some(lex_form) = entry.node.objsur_one("LexemeForm") {
                allomorph_to_entry.insert(lex_form, entry.guid.clone());
            }
            for alt in entry.node.objsur_list("AlternateForms") {
                allomorph_to_entry.insert(alt, entry.guid.clone());
            }
            for msa in entry.node.objsur_list("MorphoSyntaxAnalyses") {
                msa_to_entry.insert(msa, entry.guid.clone());
            }
            for sense in entry.node.objsur_list("Senses") {
                sense_to_entry.insert(sense, entry.guid.clone());
            }
        }
        // Fallback to ownerguid when an entry's owning collection list omits a child.
        for form in graph.by_classes(MORPH_FORM_CLASSES) {
            if let Some(owner) = &form.owner_guid {
                allomorph_to_entry
                    .entry(form.guid.clone())
                    .or_insert_with(|| owner.clone());
            }
        }
        for msa in graph.by_classes(MSA_CLASSES) {
            if let Some(owner) = &msa.owner_guid {
                msa_to_entry
                    .entry(msa.guid.clone())
                    .or_insert_with(|| owner.clone());
            }
        }
        for sense in graph.by_class("LexSense") {
            if let Some(owner) = &sense.owner_guid {
                sense_to_entry
                    .entry(sense.guid.clone())
                    .or_insert_with(|| owner.clone());
            }
        }

        Self {
            graph,
            vern_ws,
            anal_ws,
            project_name,
            human_approved,
            human_disapproved,
            parser_approved,
            gloss_to_analysis,
            analysis_to_wordform,
            allomorph_to_entry,
            msa_to_entry,
            sense_to_entry,
        }
    }

    fn approval_for(&self, analysis: &Record) -> &'static str {
        let evals = analysis.node.objsur_list("Evaluations");
        let mut saw_human_disapproved = false;
        let mut saw_parser_approved = false;
        for eval_guid in evals {
            if self.human_approved.contains(&eval_guid) {
                return "approved";
            }
            if self.human_disapproved.contains(&eval_guid) {
                saw_human_disapproved = true;
            }
            if self.parser_approved.contains(&eval_guid) {
                saw_parser_approved = true;
            }
        }
        if !saw_human_disapproved && saw_parser_approved {
            "parser"
        } else {
            "unapproved"
        }
    }

    fn pos_abbr(&self, pos_guid: &str) -> Option<String> {
        let rec = self
            .graph
            .get(pos_guid)
            .filter(|r| POS_CLASSES.contains(&r.class))?;
        preferred_form(&rec.node, "Abbreviation", &self.anal_ws)
            .or_else(|| preferred_form(&rec.node, "Name", &self.anal_ws))
            .map(|s| normalize_token(&s))
    }

    fn msa_pos_guid(&self, msa: &Record) -> Option<String> {
        match msa.class {
            "MoDerivAffMsa" => msa
                .node
                .objsur_one("ToPartOfSpeech")
                .or_else(|| msa.node.objsur_one("FromPartOfSpeech")),
            _ => msa.node.objsur_one("PartOfSpeech"),
        }
    }

    fn entry_lemma(&self, entry_guid: &str) -> Option<String> {
        let entry = self
            .graph
            .get(entry_guid)
            .filter(|r| r.class == "LexEntry")?;
        if let Some(cf) = preferred_form(&entry.node, "CitationForm", &self.vern_ws) {
            return Some(normalize_token(&cf));
        }
        let lex_form_guid = entry.node.objsur_one("LexemeForm")?;
        let lex_form = self
            .graph
            .get(&lex_form_guid)
            .filter(|r| MORPH_FORM_CLASSES.contains(&r.class))?;
        preferred_form(&lex_form.node, "Form", &self.vern_ws).map(|s| normalize_token(&s))
    }

    fn decorate_morph_form(&self, form: &str, morph_rec: Option<&Record>) -> String {
        let clean = normalize_token(form);
        if clean.is_empty() {
            return "?".to_string();
        }
        if clean.starts_with('-')
            || clean.ends_with('-')
            || clean.starts_with('=')
            || clean.ends_with('=')
        {
            return clean;
        }
        let Some(rec) = morph_rec else {
            return clean;
        };
        let Some(mt_guid) = rec.node.objsur_one("MorphType") else {
            return clean;
        };
        match affix_marker(&mt_guid, self.graph, &self.anal_ws) {
            AffixMarker::Prefix => format!("{clean}-"),
            AffixMarker::Suffix => format!("-{clean}"),
            AffixMarker::Proclitic => format!("{clean}="),
            AffixMarker::Enclitic => format!("={clean}"),
            AffixMarker::None => clean,
        }
    }

    fn wordform_text(&self, wf: &Record) -> Option<String> {
        wf.node
            .any_form_text("Form", &self.vern_ws)
            .map(|s| normalize_token(&s))
            .filter(|s| !s.is_empty())
    }
}

enum AffixMarker {
    Prefix,
    Suffix,
    Proclitic,
    Enclitic,
    None,
}

fn affix_marker(mt_guid: &str, graph: &Graph, anal_ws: &[String]) -> AffixMarker {
    match mt_guid {
        PREFIX_GUID => return AffixMarker::Prefix,
        SUFFIX_GUID => return AffixMarker::Suffix,
        PROCLITIC_GUID => return AffixMarker::Proclitic,
        ENCLITIC_GUID => return AffixMarker::Enclitic,
        _ => {}
    }
    let Some(mt) = graph.get(mt_guid).filter(|r| r.class == "MoMorphType") else {
        return AffixMarker::None;
    };
    let name = preferred_form(&mt.node, "Name", anal_ws)
        .unwrap_or_default()
        .to_ascii_lowercase();
    if name.contains("proclitic") {
        AffixMarker::Proclitic
    } else if name.contains("enclitic") {
        AffixMarker::Enclitic
    } else if name.contains("prefix") {
        AffixMarker::Prefix
    } else if name.contains("suffix") {
        AffixMarker::Suffix
    } else {
        AffixMarker::None
    }
}

struct MorphCell {
    mb: String,
    lc: String,
    ge: String,
    ps: String,
    am: String,
    ms: String,
    sn: String,
}

struct WordCell {
    tx: String,
    morphs: Vec<MorphCell>,
    wg: String,
    wc: String,
    ap: String,
    wa: String,
}

impl WordCell {
    fn punctuation(surface: String) -> Self {
        Self {
            tx: normalize_token(&surface),
            morphs: vec![MorphCell {
                mb: "*".to_string(),
                lc: "*".to_string(),
                ge: "*".to_string(),
                ps: "*".to_string(),
                am: "*".to_string(),
                ms: "*".to_string(),
                sn: "*".to_string(),
            }],
            wg: "*".to_string(),
            wc: "*".to_string(),
            ap: "*".to_string(),
            wa: "*".to_string(),
        }
    }

    fn unanalyzed(surface: String) -> Self {
        Self {
            tx: normalize_token(&surface),
            morphs: vec![MorphCell {
                mb: "?".to_string(),
                lc: "?".to_string(),
                ge: "?".to_string(),
                ps: "?".to_string(),
                am: "*".to_string(),
                ms: "*".to_string(),
                sn: "*".to_string(),
            }],
            wg: "?".to_string(),
            wc: "?".to_string(),
            ap: "none".to_string(),
            wa: "*".to_string(),
        }
    }
}

pub(crate) fn export_graph(
    graph: &Graph,
    options: &ExportOptions,
    discovered_project_name: Option<String>,
    parser: Option<&dyn WordParser>,
) -> ExportResult {
    let project_name = options.project_name.clone().or(discovered_project_name);
    let lookups = Lookups::build(graph, project_name);

    let mut missing_targets: Vec<StaleTarget> = Vec::new();
    let ordered_text_guids = ordered_texts(graph, &mut missing_targets);

    let filter: Option<BTreeSet<String>> = if options.text_guids.is_empty() {
        None
    } else {
        Some(
            options
                .text_guids
                .iter()
                .map(|g| canonical_guid(g))
                .filter(|g| !g.is_empty())
                .collect(),
        )
    };

    let available: HashSet<String> = ordered_text_guids.iter().cloned().collect();
    if let Some(wanted) = &filter {
        for guid in wanted {
            if !available.contains(guid) {
                missing_targets.push(StaleTarget {
                    guid: guid.clone(),
                    kind: "text".to_string(),
                    reason: "missing".to_string(),
                    text_guid: None,
                    context: Some("requested textGuid not found in project".to_string()),
                });
            }
        }
    }

    let mut texts = Vec::new();
    for text_guid in ordered_text_guids {
        if let Some(wanted) = &filter {
            if !wanted.contains(&text_guid) {
                continue;
            }
        }
        let Some(text_rec) = graph.get(&text_guid).filter(|r| r.class == "Text") else {
            continue;
        };
        let exported = export_one_text(text_rec, &lookups, options.parse_missing, parser);
        for stale in &exported.stale_targets {
            missing_targets.push(stale.clone());
        }
        texts.push(exported);
    }

    sort_and_dedup(&mut missing_targets);
    ExportResult {
        texts,
        missing_targets,
    }
}

fn ordered_texts(graph: &Graph, missing: &mut Vec<StaleTarget>) -> Vec<String> {
    let mut order = Vec::new();
    let mut seen = HashSet::new();
    if let Some(lp) = graph.by_class("LangProject").next() {
        for guid in lp.node.objsur_list("Texts") {
            if !seen.insert(guid.clone()) {
                continue;
            }
            match graph.get(&guid) {
                Some(rec) if rec.class == "Text" => order.push(guid),
                Some(rec) => missing.push(StaleTarget {
                    guid,
                    kind: "text".to_string(),
                    reason: "wrongClass".to_string(),
                    text_guid: None,
                    context: Some(format!("LangProject.Texts referenced {}", rec.class)),
                }),
                None => missing.push(StaleTarget {
                    guid,
                    kind: "text".to_string(),
                    reason: "missing".to_string(),
                    text_guid: None,
                    context: Some("LangProject.Texts".to_string()),
                }),
            }
        }
    }
    let mut extras: Vec<String> = graph
        .by_class("Text")
        .filter(|r| !seen.contains(&r.guid))
        .map(|r| r.guid.clone())
        .collect();
    extras.sort();
    order.extend(extras);
    order
}

fn export_one_text(
    text_rec: &Record,
    lookups: &Lookups<'_>,
    parse_missing: bool,
    parser: Option<&dyn WordParser>,
) -> ExportedText {
    let text_guid = text_rec.guid.clone();
    let mut stale = Vec::new();

    let st_text =
        text_rec
            .node
            .objsur_one("Contents")
            .and_then(|guid| match lookups.graph.get(&guid) {
                Some(rec) if rec.class == "StText" => Some(rec),
                Some(rec) => {
                    stale.push(StaleTarget {
                        guid,
                        kind: "stText".to_string(),
                        reason: "wrongClass".to_string(),
                        text_guid: Some(text_guid.clone()),
                        context: Some(format!("Text.Contents referenced {}", rec.class)),
                    });
                    None
                }
                None => {
                    stale.push(StaleTarget {
                        guid,
                        kind: "stText".to_string(),
                        reason: "missing".to_string(),
                        text_guid: Some(text_guid.clone()),
                        context: Some("Text.Contents".to_string()),
                    });
                    None
                }
            });

    let title = preferred_form(&text_rec.node, "Name", &lookups.anal_ws)
        .or_else(|| st_text.and_then(|st| preferred_form(&st.node, "Title", &lookups.anal_ws)))
        .or_else(|| preferred_form(&text_rec.node, "Name", &lookups.vern_ws))
        .or_else(|| preferred_form(&text_rec.node, "Abbreviation", &lookups.anal_ws))
        .unwrap_or_else(|| text_guid.clone());
    let title = normalize_prose(&title);

    let mut md = String::new();
    md.push_str("---\n");
    md.push_str(&format!("title: {}\n", yaml_quote(&title)));
    if let Some(ws) = lookups.vern_ws.first() {
        md.push_str(&format!("vernacular: {}\n", yaml_safe_bare(ws)));
    }
    if let Some(ws) = lookups.anal_ws.first() {
        md.push_str(&format!("analysis: {}\n", yaml_safe_bare(ws)));
    }
    md.push_str(&format!("fwGuid: {text_guid}\n"));
    md.push_str("---\n\n");
    md.push_str(&format!("# {title}\n\n"));
    let link = silfw_url(
        lookups.project_name.as_deref(),
        "interlinearEdit",
        &text_guid,
    );
    md.push_str(&format!("[Open in FieldWorks]({link})\n"));

    let mut paragraphs = 0usize;
    let mut segments = 0usize;
    let mut words = 0usize;

    if let Some(st) = st_text {
        for para_guid in st.node.objsur_list("Paragraphs") {
            let para = match lookups.graph.get(&para_guid) {
                Some(rec) if rec.class == "StTxtPara" => rec,
                Some(rec) => {
                    stale.push(StaleTarget {
                        guid: para_guid,
                        kind: "paragraph".to_string(),
                        reason: "wrongClass".to_string(),
                        text_guid: Some(text_guid.clone()),
                        context: Some(format!("StText.Paragraphs referenced {}", rec.class)),
                    });
                    continue;
                }
                None => {
                    stale.push(StaleTarget {
                        guid: para_guid,
                        kind: "paragraph".to_string(),
                        reason: "missing".to_string(),
                        text_guid: Some(text_guid.clone()),
                        context: Some("StText.Paragraphs".to_string()),
                    });
                    continue;
                }
            };
            paragraphs += 1;
            let para_text = para.node.str_text("Contents").unwrap_or_default();
            for seg_guid in para.node.objsur_list("Segments") {
                let seg = match lookups.graph.get(&seg_guid) {
                    Some(rec) if rec.class == "Segment" => rec,
                    Some(rec) => {
                        stale.push(StaleTarget {
                            guid: seg_guid,
                            kind: "segment".to_string(),
                            reason: "wrongClass".to_string(),
                            text_guid: Some(text_guid.clone()),
                            context: Some(format!("StTxtPara.Segments referenced {}", rec.class)),
                        });
                        continue;
                    }
                    None => {
                        stale.push(StaleTarget {
                            guid: seg_guid,
                            kind: "segment".to_string(),
                            reason: "missing".to_string(),
                            text_guid: Some(text_guid.clone()),
                            context: Some("StTxtPara.Segments".to_string()),
                        });
                        continue;
                    }
                };
                let word_cells = resolve_segment_words(
                    seg,
                    &para_text,
                    &text_guid,
                    lookups,
                    parse_missing,
                    parser,
                    &mut stale,
                );
                if word_cells.is_empty() {
                    continue;
                }
                segments += 1;
                words += word_cells.len();
                let ft = preferred_form(&seg.node, "FreeTranslation", &lookups.anal_ws)
                    .map(|s| normalize_prose(&s))
                    .filter(|s| !s.is_empty());
                let lt = preferred_form(&seg.node, "LiteralTranslation", &lookups.anal_ws)
                    .map(|s| normalize_prose(&s))
                    .filter(|s| !s.is_empty());
                let nt = resolve_notes(seg, &text_guid, lookups, &mut stale);

                md.push('\n');
                write_gloss_block(
                    &mut md,
                    &seg.guid,
                    lookups.vern_ws.first().map(String::as_str),
                    lookups.anal_ws.first().map(String::as_str),
                    &word_cells,
                    ft.as_deref(),
                    lt.as_deref(),
                    nt.as_deref(),
                );
            }
        }
    }

    sort_and_dedup(&mut stale);
    let sha256 = sha256_hex(md.as_bytes());
    ExportedText {
        guid: text_guid,
        title,
        markdown: md,
        sha256,
        paragraphs,
        segments,
        words,
        stale_targets: stale,
    }
}

fn resolve_notes(
    seg: &Record,
    text_guid: &str,
    lookups: &Lookups<'_>,
    stale: &mut Vec<StaleTarget>,
) -> Option<String> {
    let mut parts = Vec::new();
    for note_guid in seg.node.objsur_list("Notes") {
        match lookups.graph.get(&note_guid) {
            Some(rec) if rec.class == "Note" => {
                if let Some(content) = preferred_form(&rec.node, "Content", &lookups.anal_ws) {
                    let clean = normalize_prose(&content);
                    if !clean.is_empty() {
                        parts.push(clean);
                    }
                }
            }
            Some(rec) => stale.push(StaleTarget {
                guid: note_guid,
                kind: "note".to_string(),
                reason: "wrongClass".to_string(),
                text_guid: Some(text_guid.to_string()),
                context: Some(format!("Segment.Notes referenced {}", rec.class)),
            }),
            None => stale.push(StaleTarget {
                guid: note_guid,
                kind: "note".to_string(),
                reason: "missing".to_string(),
                text_guid: Some(text_guid.to_string()),
                context: Some(format!("Segment {} Notes", seg.guid)),
            }),
        }
    }
    (!parts.is_empty()).then(|| parts.join("; "))
}

fn resolve_segment_words(
    seg: &Record,
    para_text: &str,
    text_guid: &str,
    lookups: &Lookups<'_>,
    parse_missing: bool,
    parser: Option<&dyn WordParser>,
    stale: &mut Vec<StaleTarget>,
) -> Vec<WordCell> {
    let analysis_guids = seg.node.objsur_list("Analyses");
    if analysis_guids.is_empty() {
        // Slice paragraph text when a segment has offsets but no stored analyses.
        let slice = segment_slice(para_text, seg);
        let mut cells = Vec::new();
        for raw in slice.split_whitespace() {
            if raw
                .chars()
                .all(|c| c.is_ascii_punctuation() || is_unicode_punct(c))
            {
                cells.push(WordCell::punctuation(raw.to_string()));
            } else if parse_missing {
                cells.push(parse_or_unanalyzed(raw, lookups, parser));
            } else {
                cells.push(WordCell::unanalyzed(raw.to_string()));
            }
        }
        return cells;
    }

    let mut cells = Vec::with_capacity(analysis_guids.len());
    for guid in analysis_guids {
        let Some(rec) = lookups.graph.get(&guid) else {
            stale.push(StaleTarget {
                guid,
                kind: "analysis".to_string(),
                reason: "missing".to_string(),
                text_guid: Some(text_guid.to_string()),
                context: Some(format!("Segment {} Analyses", seg.guid)),
            });
            cells.push(WordCell::unanalyzed("?".to_string()));
            continue;
        };
        match rec.class {
            "PunctuationForm" => {
                let form = rec
                    .node
                    .any_form_text("Form", &lookups.vern_ws)
                    .unwrap_or_else(|| "?".to_string());
                cells.push(WordCell::punctuation(form));
            }
            "WfiWordform" => {
                let surface = lookups
                    .wordform_text(rec)
                    .unwrap_or_else(|| "?".to_string());
                if parse_missing {
                    cells.push(parse_or_unanalyzed(&surface, lookups, parser));
                } else {
                    cells.push(WordCell::unanalyzed(surface));
                }
            }
            "WfiGloss" => {
                let analysis_rec = lookups
                    .gloss_to_analysis
                    .get(&rec.guid)
                    .and_then(|ag| lookups.graph.get(ag))
                    .filter(|r| r.class == "WfiAnalysis");
                match analysis_rec {
                    Some(analysis) => {
                        cells.push(resolve_analysis(
                            analysis,
                            Some(rec),
                            text_guid,
                            lookups,
                            stale,
                        ));
                    }
                    None => {
                        stale.push(StaleTarget {
                            guid: rec.guid.clone(),
                            kind: "gloss".to_string(),
                            reason: "orphaned".to_string(),
                            text_guid: Some(text_guid.to_string()),
                            context: Some("WfiGloss has no owning WfiAnalysis".to_string()),
                        });
                        let wg = preferred_form(&rec.node, "Form", &lookups.anal_ws)
                            .map(|s| normalize_token(&s))
                            .unwrap_or_else(|| "?".to_string());
                        cells.push(WordCell {
                            tx: "?".to_string(),
                            morphs: vec![MorphCell {
                                mb: "?".to_string(),
                                lc: "?".to_string(),
                                ge: "?".to_string(),
                                ps: "?".to_string(),
                                am: "*".to_string(),
                                ms: "*".to_string(),
                                sn: "*".to_string(),
                            }],
                            wg,
                            wc: "?".to_string(),
                            ap: "unapproved".to_string(),
                            wa: "*".to_string(),
                        });
                    }
                }
            }
            "WfiAnalysis" => {
                cells.push(resolve_analysis(rec, None, text_guid, lookups, stale));
            }
            other => {
                stale.push(StaleTarget {
                    guid,
                    kind: "analysis".to_string(),
                    reason: "wrongClass".to_string(),
                    text_guid: Some(text_guid.to_string()),
                    context: Some(format!("Segment.Analyses referenced {other}")),
                });
                cells.push(WordCell::unanalyzed("?".to_string()));
            }
        }
    }
    cells
}

fn segment_slice<'a>(para_text: &'a str, seg: &Record) -> &'a str {
    let (Some(begin), Some(end)) = (
        seg.node.val_int("BeginOffset"),
        seg.node.val_int("EndOffset"),
    ) else {
        return "";
    };
    if begin < 0 || end <= begin {
        return "";
    }
    let chars: Vec<(usize, char)> = para_text.char_indices().collect();
    let b = begin as usize;
    let e = end as usize;
    if b >= chars.len() {
        return "";
    }
    let start_byte = chars[b].0;
    let end_byte = chars.get(e).map_or(para_text.len(), |(idx, _)| *idx);
    &para_text[start_byte..end_byte]
}

fn is_unicode_punct(c: char) -> bool {
    matches!(
        c,
        '\u{2010}'..='\u{2027}'
            | '\u{2030}'..='\u{205E}'
            | '\u{00A1}'
            | '\u{00AB}'
            | '\u{00BB}'
            | '\u{00BF}'
            | '\u{3001}'..='\u{3003}'
            | '\u{3008}'..='\u{3011}'
    )
}

fn parse_or_unanalyzed(
    surface: &str,
    lookups: &Lookups<'_>,
    parser: Option<&dyn WordParser>,
) -> WordCell {
    let Some(parser) = parser else {
        return WordCell::unanalyzed(surface.to_string());
    };
    let Some(parsed) = parser.parse_word(surface) else {
        return WordCell::unanalyzed(surface.to_string());
    };
    word_from_parsed(surface, parsed, lookups)
}

fn word_from_parsed(surface: &str, parsed: ParsedWord, lookups: &Lookups<'_>) -> WordCell {
    if parsed.morphs.is_empty() {
        return WordCell::unanalyzed(surface.to_string());
    }
    let mut morphs = Vec::with_capacity(parsed.morphs.len());
    for pm in parsed.morphs {
        let am_rec = pm
            .allomorph_guid
            .as_deref()
            .and_then(|g| lookups.graph.get(g))
            .filter(|r| MORPH_FORM_CLASSES.contains(&r.class));
        let msa_rec = pm
            .msa_guid
            .as_deref()
            .and_then(|g| lookups.graph.get(g))
            .filter(|r| MSA_CLASSES.contains(&r.class));
        let sense_rec = pm
            .sense_guid
            .as_deref()
            .and_then(|g| lookups.graph.get(g))
            .filter(|r| r.class == "LexSense");

        let raw_form = if !pm.form.trim().is_empty() {
            Some(pm.form)
        } else {
            am_rec.and_then(|r| preferred_form(&r.node, "Form", &lookups.vern_ws))
        };
        let mb = raw_form
            .map(|f| lookups.decorate_morph_form(&f, am_rec))
            .unwrap_or_else(|| "?".to_string());

        let entry_guid = am_rec
            .and_then(|r| lookups.allomorph_to_entry.get(&r.guid))
            .or_else(|| msa_rec.and_then(|r| lookups.msa_to_entry.get(&r.guid)))
            .or_else(|| sense_rec.and_then(|r| lookups.sense_to_entry.get(&r.guid)));

        let lc = pm
            .lemma
            .filter(|s| !s.trim().is_empty())
            .map(|s| normalize_token(&s))
            .or_else(|| entry_guid.and_then(|eg| lookups.entry_lemma(eg)))
            .unwrap_or_else(|| "?".to_string());

        let effective_sense = sense_rec.or_else(|| {
            let msa_g = msa_rec.map(|m| m.guid.as_str())?;
            let entry_g = entry_guid?;
            let entry = lookups.graph.get(entry_g)?;
            entry
                .node
                .objsur_list("Senses")
                .into_iter()
                .filter_map(|sg| lookups.graph.get(&sg))
                .find(|s| {
                    s.class == "LexSense"
                        && s.node.objsur_one("MorphoSyntaxAnalysis").as_deref() == Some(msa_g)
                })
        });

        let ge = pm
            .gloss
            .filter(|s| !s.trim().is_empty())
            .map(|s| normalize_token(&s))
            .or_else(|| {
                effective_sense
                    .and_then(|s| preferred_form(&s.node, "Gloss", &lookups.anal_ws))
                    .map(|s| normalize_token(&s))
            })
            .unwrap_or_else(|| "?".to_string());

        let ps = pm
            .pos
            .filter(|s| !s.trim().is_empty())
            .map(|s| normalize_token(&s))
            .or_else(|| {
                msa_rec
                    .and_then(|m| lookups.msa_pos_guid(m))
                    .and_then(|pg| lookups.pos_abbr(&pg))
            })
            .unwrap_or_else(|| "?".to_string());

        let am = am_rec.map_or_else(|| "*".to_string(), |r| r.guid.clone());
        let ms = msa_rec.map_or_else(|| "*".to_string(), |r| r.guid.clone());
        let sn = effective_sense.map_or_else(|| "*".to_string(), |r| r.guid.clone());
        morphs.push(MorphCell {
            mb,
            lc,
            ge,
            ps,
            am,
            ms,
            sn,
        });
    }

    let wg = parsed
        .word_gloss
        .filter(|s| !s.trim().is_empty())
        .map(|s| normalize_token(&s))
        .unwrap_or_else(|| "?".to_string());
    let wc = parsed
        .word_pos
        .filter(|s| !s.trim().is_empty())
        .map(|s| normalize_token(&s))
        .unwrap_or_else(|| "?".to_string());
    let wa = parsed
        .analysis_guid
        .filter(|g| {
            lookups
                .graph
                .get(g)
                .is_some_and(|r| r.class == "WfiAnalysis")
        })
        .unwrap_or_else(|| "*".to_string());

    WordCell {
        tx: normalize_token(surface),
        morphs,
        wg,
        wc,
        ap: "parser".to_string(),
        wa,
    }
}

fn resolve_analysis(
    analysis: &Record,
    selected_gloss: Option<&Record>,
    text_guid: &str,
    lookups: &Lookups<'_>,
    stale: &mut Vec<StaleTarget>,
) -> WordCell {
    let wf_surface = lookups
        .analysis_to_wordform
        .get(&analysis.guid)
        .and_then(|wg| lookups.graph.get(wg))
        .filter(|r| r.class == "WfiWordform")
        .and_then(|wf| lookups.wordform_text(wf))
        .unwrap_or_else(|| "?".to_string());

    let gloss_rec = selected_gloss.or_else(|| {
        analysis
            .node
            .objsur_list("Meanings")
            .into_iter()
            .filter_map(|mg| lookups.graph.get(&mg))
            .find(|r| r.class == "WfiGloss")
    });
    let wg = gloss_rec
        .and_then(|g| preferred_form(&g.node, "Form", &lookups.anal_ws))
        .map(|s| normalize_token(&s))
        .unwrap_or_else(|| "?".to_string());

    let wc = match analysis.node.objsur_one("Category") {
        Some(pos_guid) => match lookups.pos_abbr(&pos_guid) {
            Some(abbr) => abbr,
            None => {
                let reason = if lookups.graph.get(&pos_guid).is_some() {
                    "wrongClass"
                } else {
                    "missing"
                };
                stale.push(StaleTarget {
                    guid: pos_guid,
                    kind: "pos".to_string(),
                    reason: reason.to_string(),
                    text_guid: Some(text_guid.to_string()),
                    context: Some(format!("WfiAnalysis {} Category", analysis.guid)),
                });
                "?".to_string()
            }
        },
        None => "?".to_string(),
    };

    let ap = lookups.approval_for(analysis).to_string();
    let wa = analysis.guid.clone();

    let bundle_guids = analysis.node.objsur_list("MorphBundles");
    let mut morphs = Vec::with_capacity(bundle_guids.len().max(1));
    for bundle_guid in bundle_guids {
        let bundle = match lookups.graph.get(&bundle_guid) {
            Some(rec) if rec.class == "WfiMorphBundle" => rec,
            Some(rec) => {
                stale.push(StaleTarget {
                    guid: bundle_guid,
                    kind: "morphBundle".to_string(),
                    reason: "wrongClass".to_string(),
                    text_guid: Some(text_guid.to_string()),
                    context: Some(format!("WfiAnalysis.MorphBundles referenced {}", rec.class)),
                });
                continue;
            }
            None => {
                stale.push(StaleTarget {
                    guid: bundle_guid,
                    kind: "morphBundle".to_string(),
                    reason: "missing".to_string(),
                    text_guid: Some(text_guid.to_string()),
                    context: Some(format!("WfiAnalysis {} MorphBundles", analysis.guid)),
                });
                continue;
            }
        };

        let am_guid = bundle.node.objsur_one("Morph");
        let am_rec = match am_guid.as_deref() {
            Some(g) => match lookups.graph.get(g) {
                Some(r) if MORPH_FORM_CLASSES.contains(&r.class) => Some(r),
                Some(r) => {
                    stale.push(StaleTarget {
                        guid: g.to_string(),
                        kind: "allomorph".to_string(),
                        reason: "wrongClass".to_string(),
                        text_guid: Some(text_guid.to_string()),
                        context: Some(format!("WfiMorphBundle.Morph referenced {}", r.class)),
                    });
                    None
                }
                None => {
                    stale.push(StaleTarget {
                        guid: g.to_string(),
                        kind: "allomorph".to_string(),
                        reason: "missing".to_string(),
                        text_guid: Some(text_guid.to_string()),
                        context: Some(format!("WfiMorphBundle {} Morph", bundle.guid)),
                    });
                    None
                }
            },
            None => None,
        };

        let ms_guid = bundle.node.objsur_one("Msa");
        let msa_rec = match ms_guid.as_deref() {
            Some(g) => match lookups.graph.get(g) {
                Some(r) if MSA_CLASSES.contains(&r.class) => Some(r),
                Some(r) => {
                    stale.push(StaleTarget {
                        guid: g.to_string(),
                        kind: "msa".to_string(),
                        reason: "wrongClass".to_string(),
                        text_guid: Some(text_guid.to_string()),
                        context: Some(format!("WfiMorphBundle.Msa referenced {}", r.class)),
                    });
                    None
                }
                None => {
                    stale.push(StaleTarget {
                        guid: g.to_string(),
                        kind: "msa".to_string(),
                        reason: "missing".to_string(),
                        text_guid: Some(text_guid.to_string()),
                        context: Some(format!("WfiMorphBundle {} Msa", bundle.guid)),
                    });
                    None
                }
            },
            None => None,
        };

        let sn_guid = bundle.node.objsur_one("Sense");
        let sense_rec = match sn_guid.as_deref() {
            Some(g) => match lookups.graph.get(g) {
                Some(r) if r.class == "LexSense" => Some(r),
                Some(r) => {
                    stale.push(StaleTarget {
                        guid: g.to_string(),
                        kind: "sense".to_string(),
                        reason: "wrongClass".to_string(),
                        text_guid: Some(text_guid.to_string()),
                        context: Some(format!("WfiMorphBundle.Sense referenced {}", r.class)),
                    });
                    None
                }
                None => {
                    stale.push(StaleTarget {
                        guid: g.to_string(),
                        kind: "sense".to_string(),
                        reason: "missing".to_string(),
                        text_guid: Some(text_guid.to_string()),
                        context: Some(format!("WfiMorphBundle {} Sense", bundle.guid)),
                    });
                    None
                }
            },
            None => None,
        };

        let raw_form = preferred_form(&bundle.node, "Form", &lookups.vern_ws)
            .or_else(|| am_rec.and_then(|r| preferred_form(&r.node, "Form", &lookups.vern_ws)));
        let mb = raw_form
            .map(|f| lookups.decorate_morph_form(&f, am_rec))
            .unwrap_or_else(|| "?".to_string());

        let entry_guid = am_rec
            .and_then(|r| lookups.allomorph_to_entry.get(&r.guid))
            .or_else(|| msa_rec.and_then(|r| lookups.msa_to_entry.get(&r.guid)))
            .or_else(|| sense_rec.and_then(|r| lookups.sense_to_entry.get(&r.guid)));
        let lc = entry_guid
            .and_then(|eg| lookups.entry_lemma(eg))
            .unwrap_or_else(|| "?".to_string());

        let ge = preferred_form(&bundle.node, "Gloss", &lookups.anal_ws)
            .or_else(|| sense_rec.and_then(|s| preferred_form(&s.node, "Gloss", &lookups.anal_ws)))
            .map(|s| normalize_token(&s))
            .unwrap_or_else(|| "?".to_string());

        let ps = msa_rec
            .and_then(|m| lookups.msa_pos_guid(m))
            .and_then(|pg| lookups.pos_abbr(&pg))
            .unwrap_or_else(|| "?".to_string());

        let am = am_rec.map_or_else(|| "*".to_string(), |r| r.guid.clone());
        let ms = msa_rec.map_or_else(|| "*".to_string(), |r| r.guid.clone());
        let sn = sense_rec.map_or_else(|| "*".to_string(), |r| r.guid.clone());
        morphs.push(MorphCell {
            mb,
            lc,
            ge,
            ps,
            am,
            ms,
            sn,
        });
    }

    if morphs.is_empty() {
        morphs.push(MorphCell {
            mb: "?".to_string(),
            lc: "?".to_string(),
            ge: "?".to_string(),
            ps: "?".to_string(),
            am: "*".to_string(),
            ms: "*".to_string(),
            sn: "*".to_string(),
        });
    }

    WordCell {
        tx: wf_surface,
        morphs,
        wg,
        wc,
        ap,
        wa,
    }
}

#[allow(clippy::too_many_arguments)]
fn write_gloss_block(
    out: &mut String,
    seg_guid: &str,
    vern_ws: Option<&str>,
    anal_ws: Option<&str>,
    words: &[WordCell],
    ft: Option<&str>,
    lt: Option<&str>,
    nt: Option<&str>,
) {
    let tx: Vec<&str> = words.iter().map(|w| w.tx.as_str()).collect();
    let mb: Vec<&str> = words
        .iter()
        .flat_map(|w| w.morphs.iter().map(|m| m.mb.as_str()))
        .collect();
    let lc: Vec<&str> = words
        .iter()
        .flat_map(|w| w.morphs.iter().map(|m| m.lc.as_str()))
        .collect();
    let ge: Vec<&str> = words
        .iter()
        .flat_map(|w| w.morphs.iter().map(|m| m.ge.as_str()))
        .collect();
    let ps: Vec<&str> = words
        .iter()
        .flat_map(|w| w.morphs.iter().map(|m| m.ps.as_str()))
        .collect();
    let wg: Vec<&str> = words.iter().map(|w| w.wg.as_str()).collect();
    let wc: Vec<&str> = words.iter().map(|w| w.wc.as_str()).collect();
    let ap: Vec<&str> = words.iter().map(|w| w.ap.as_str()).collect();
    let wa: Vec<&str> = words.iter().map(|w| w.wa.as_str()).collect();
    let am: Vec<&str> = words
        .iter()
        .flat_map(|w| w.morphs.iter().map(|m| m.am.as_str()))
        .collect();
    let ms: Vec<&str> = words
        .iter()
        .flat_map(|w| w.morphs.iter().map(|m| m.ms.as_str()))
        .collect();
    let sn: Vec<&str> = words
        .iter()
        .flat_map(|w| w.morphs.iter().map(|m| m.sn.as_str()))
        .collect();

    // Row order follows Fieldworks-Linguistic-Markdown ADR 0004 (ID rows last).
    out.push_str(&format!("```{{.gloss #seg-{seg_guid}}}\n"));
    push_tier(out, "tx", vern_ws, &tx.join(" "));
    push_tier(out, "mb", vern_ws, &mb.join(" "));
    push_tier(out, "lc", vern_ws, &lc.join(" "));
    push_tier(out, "ge", anal_ws, &ge.join(" "));
    push_tier(out, "ps", anal_ws, &ps.join(" "));
    push_tier(out, "wg", anal_ws, &wg.join(" "));
    push_tier(out, "wc", anal_ws, &wc.join(" "));
    push_tier(out, "ap", None, &ap.join(" "));
    if let Some(ft) = ft {
        push_tier(out, "ft", anal_ws, ft);
    }
    if let Some(lt) = lt {
        push_tier(out, "lt", anal_ws, lt);
    }
    if let Some(nt) = nt {
        push_tier(out, "nt", anal_ws, nt);
    }
    push_tier(out, "wa", None, &wa.join(" "));
    push_tier(out, "am", None, &am.join(" "));
    push_tier(out, "ms", None, &ms.join(" "));
    push_tier(out, "sn", None, &sn.join(" "));
    out.push_str("```\n");
}

fn push_tier(out: &mut String, marker: &str, ws: Option<&str>, value: &str) {
    match ws.filter(|s| !s.is_empty()) {
        Some(tag) => out.push_str(&format!("\\{marker}-{tag}  {value}\n")),
        None => out.push_str(&format!("\\{marker}  {value}\n")),
    }
}

fn normalize_token(raw: &str) -> String {
    let nfc: String = raw.nfc().collect();
    let parts: Vec<&str> = nfc.split_whitespace().collect();
    if parts.is_empty() {
        String::new()
    } else {
        parts.join(".")
    }
}

fn normalize_prose(raw: &str) -> String {
    let nfc: String = raw.nfc().collect();
    nfc.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn split_ws(raw: String) -> Vec<String> {
    raw.split_whitespace().map(str::to_string).collect()
}

fn yaml_quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn yaml_safe_bare(s: &str) -> String {
    if s.chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        s.to_string()
    } else {
        yaml_quote(s)
    }
}

fn silfw_url(project: Option<&str>, tool: &str, guid: &str) -> String {
    let query = match project.filter(|p| !p.is_empty()) {
        Some(name) => format!("database={name}&tool={tool}&guid={guid}&tag="),
        None => format!("tool={tool}&guid={guid}&tag="),
    };
    format!("silfw://localhost/link?{}", encode_query(&query))
}

fn encode_query(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for byte in raw.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char);
            }
            b' ' => out.push('+'),
            b => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn sort_and_dedup(targets: &mut Vec<StaleTarget>) {
    targets.sort_by(|a, b| {
        (
            a.guid.as_str(),
            a.kind.as_str(),
            a.reason.as_str(),
            a.text_guid.as_deref(),
            a.context.as_deref(),
        )
            .cmp(&(
                b.guid.as_str(),
                b.kind.as_str(),
                b.reason.as_str(),
                b.text_guid.as_deref(),
                b.context.as_deref(),
            ))
    });
    targets.dedup();
}
