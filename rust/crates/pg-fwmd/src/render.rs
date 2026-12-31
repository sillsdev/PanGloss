//! Resolves FieldWorks interlinear text records into deterministic `.fw.md` documents and diagnostics.

use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};

use crate::format::{
    align_word_morphs, is_unicode_punct, normalize_prose, normalize_token, sanitize_core,
    segment_slice, sha256_hex, silfw_url, sort_and_dedup, split_morph_boundaries, split_ws,
    write_gloss_block, yaml_quote, yaml_safe_bare, MorphCell, WordCell,
};
use crate::text_links::{parse_silfw_ref, TextAnalysisRef, TextLinkData};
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
    sense_to_owner: HashMap<String, String>,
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
        let mut sense_to_owner = HashMap::new();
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
                sense_to_owner.insert(sense, entry.guid.clone());
            }
        }
        // Record parent-sense edges so subsenses walk up to their owning LexEntry.
        for sense in graph.by_class("LexSense") {
            for sub in sense.node.objsur_list("Senses") {
                sense_to_owner
                    .entry(sub)
                    .or_insert_with(|| sense.guid.clone());
            }
            if let Some(owner) = &sense.owner_guid {
                sense_to_owner
                    .entry(sense.guid.clone())
                    .or_insert_with(|| owner.clone());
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
            sense_to_owner,
        }
    }

    fn entry_for_sense(&self, sense_guid: &str) -> Option<String> {
        let mut current = sense_guid;
        let mut visited = HashSet::new();
        while visited.insert(current) {
            let owner = self.sense_to_owner.get(current)?;
            if let Some(rec) = self.graph.get(owner) {
                if rec.class == "LexEntry" {
                    return Some(rec.guid.clone());
                }
                if rec.class == "LexSense" {
                    current = owner.as_str();
                    continue;
                }
                return None;
            }
            return None;
        }
        None
    }

    fn find_sense_for_msa(&self, entry_guid: &str, msa_guid: &str) -> Option<&'a Record> {
        let entry = self
            .graph
            .get(entry_guid)
            .filter(|r| r.class == "LexEntry")?;
        let mut queue: VecDeque<String> = entry.node.objsur_list("Senses").into();
        let mut visited = HashSet::new();
        while let Some(sg) = queue.pop_front() {
            if !visited.insert(sg.clone()) {
                continue;
            }
            let Some(sense) = self.graph.get(&sg).filter(|r| r.class == "LexSense") else {
                continue;
            };
            if sense.node.objsur_one("MorphoSyntaxAnalysis").as_deref() == Some(msa_guid) {
                return Some(sense);
            }
            for sub in sense.node.objsur_list("Senses") {
                queue.push_back(sub);
            }
        }
        None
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
            .map(|s| sanitize_core(&s))
            .filter(|s| !s.is_empty())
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
            return Some(split_morph_boundaries(&cf).2);
        }
        let lex_form_guid = entry.node.objsur_one("LexemeForm")?;
        let lex_form = self
            .graph
            .get(&lex_form_guid)
            .filter(|r| MORPH_FORM_CLASSES.contains(&r.class))?;
        preferred_form(&lex_form.node, "Form", &self.vern_ws).map(|s| split_morph_boundaries(&s).2)
    }

    /// Splits outer `-`/`=` markers from `form`, falling back to `MoMorphType` when unmarked.
    fn morph_parts(
        &self,
        form: &str,
        morph_rec: Option<&Record>,
    ) -> (Option<char>, Option<char>, String) {
        let (mut leading, mut trailing, core) = split_morph_boundaries(form);
        if leading.is_none() && trailing.is_none() {
            if let Some(mt_guid) = morph_rec.and_then(|r| r.node.objsur_one("MorphType")) {
                match affix_marker(&mt_guid, self.graph, &self.anal_ws) {
                    AffixMarker::Prefix => trailing = Some('-'),
                    AffixMarker::Suffix => leading = Some('-'),
                    AffixMarker::Proclitic => trailing = Some('='),
                    AffixMarker::Enclitic => leading = Some('='),
                    AffixMarker::None => {}
                }
            }
        }
        (leading, trailing, core)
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

pub(crate) fn export_graph(
    graph: &Graph,
    options: &ExportOptions,
    discovered_project_name: Option<String>,
    parser: Option<&dyn WordParser>,
) -> ExportResult {
    export_graph_with_links(graph, options, discovered_project_name, parser).0
}

pub(crate) fn export_graph_with_links(
    graph: &Graph,
    options: &ExportOptions,
    discovered_project_name: Option<String>,
    parser: Option<&dyn WordParser>,
) -> (ExportResult, Vec<TextLinkData>) {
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
    let mut all_links = Vec::new();
    for text_guid in ordered_text_guids {
        if let Some(wanted) = &filter {
            if !wanted.contains(&text_guid) {
                continue;
            }
        }
        let Some(text_rec) = graph.get(&text_guid).filter(|r| r.class == "Text") else {
            continue;
        };
        let (exported, link_data) =
            export_one_text(text_rec, &lookups, options.parse_missing, parser);
        for stale in &exported.stale_targets {
            missing_targets.push(stale.clone());
        }
        texts.push(exported);
        all_links.push(link_data);
    }

    sort_and_dedup(&mut missing_targets);
    (
        ExportResult {
            texts,
            missing_targets,
        },
        all_links,
    )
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

fn resolve_typed_ref<'a>(
    graph: &'a Graph,
    guid: Option<&str>,
    expected: &[&str],
    kind: &str,
    text_guid: &str,
    context: &str,
    stale: &mut Vec<StaleTarget>,
) -> Option<&'a Record> {
    let g = guid?;
    match graph.get(g) {
        Some(rec) if expected.contains(&rec.class) => Some(rec),
        Some(rec) => {
            stale.push(StaleTarget {
                guid: g.to_string(),
                kind: kind.to_string(),
                reason: "wrongClass".to_string(),
                text_guid: Some(text_guid.to_string()),
                context: Some(format!("{context} referenced {}", rec.class)),
            });
            None
        }
        None => {
            stale.push(StaleTarget {
                guid: g.to_string(),
                kind: kind.to_string(),
                reason: "missing".to_string(),
                text_guid: Some(text_guid.to_string()),
                context: Some(context.to_string()),
            });
            None
        }
    }
}

fn collect_silfw_links(
    node: &crate::xml::Node,
    field: &str,
    text_guid: &str,
    links: &mut TextLinkData,
) {
    for (raw_url, run_text) in node.run_links(field) {
        if let Some(silfw) = parse_silfw_ref(text_guid, &raw_url, &run_text) {
            links.authored_links.push(silfw);
        }
    }
}

fn export_one_text(
    text_rec: &Record,
    lookups: &Lookups<'_>,
    parse_missing: bool,
    parser: Option<&dyn WordParser>,
) -> (ExportedText, TextLinkData) {
    let text_guid = text_rec.guid.clone();
    let mut stale = Vec::new();
    let mut links = TextLinkData {
        text_guid: text_guid.clone(),
        ..Default::default()
    };
    let st_guid = text_rec.node.objsur_one("Contents");
    let st_text = resolve_typed_ref(
        lookups.graph,
        st_guid.as_deref(),
        &["StText"],
        "stText",
        &text_guid,
        "Text.Contents",
        &mut stale,
    );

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

    let (mut paragraphs, mut segments, mut words) = (0usize, 0usize, 0usize);
    if let Some(st) = st_text {
        for para_guid in st.node.objsur_list("Paragraphs") {
            let Some(para) = resolve_typed_ref(
                lookups.graph,
                Some(&para_guid),
                &["StTxtPara"],
                "paragraph",
                &text_guid,
                "StText.Paragraphs",
                &mut stale,
            ) else {
                continue;
            };
            paragraphs += 1;
            collect_silfw_links(&para.node, "Contents", &text_guid, &mut links);
            let para_text = para.node.str_text("Contents").unwrap_or_default();
            for seg_guid in para.node.objsur_list("Segments") {
                let Some(seg) = resolve_typed_ref(
                    lookups.graph,
                    Some(&seg_guid),
                    &["Segment"],
                    "segment",
                    &text_guid,
                    "StTxtPara.Segments",
                    &mut stale,
                ) else {
                    continue;
                };
                collect_silfw_links(&seg.node, "FreeTranslation", &text_guid, &mut links);
                collect_silfw_links(&seg.node, "LiteralTranslation", &text_guid, &mut links);
                let word_cells = resolve_segment_words(
                    seg,
                    &para_text,
                    &text_guid,
                    lookups,
                    parse_missing,
                    parser,
                    &mut stale,
                    &mut links,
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
                let nt = resolve_notes(seg, &text_guid, lookups, &mut stale, &mut links);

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
    links.stale_targets = stale.clone();
    let sha256 = sha256_hex(md.as_bytes());
    (
        ExportedText {
            guid: text_guid,
            title,
            markdown: md,
            sha256,
            paragraphs,
            segments,
            words,
            stale_targets: stale,
        },
        links,
    )
}

fn resolve_notes(
    seg: &Record,
    text_guid: &str,
    lookups: &Lookups<'_>,
    stale: &mut Vec<StaleTarget>,
    links: &mut TextLinkData,
) -> Option<String> {
    let mut parts = Vec::new();
    for note_guid in seg.node.objsur_list("Notes") {
        let context = format!("Segment {} Notes", seg.guid);
        let Some(rec) = resolve_typed_ref(
            lookups.graph,
            Some(&note_guid),
            &["Note"],
            "note",
            text_guid,
            &context,
            stale,
        ) else {
            continue;
        };
        collect_silfw_links(&rec.node, "Content", text_guid, links);
        if let Some(content) = preferred_form(&rec.node, "Content", &lookups.anal_ws) {
            let clean = normalize_prose(&content);
            if !clean.is_empty() {
                parts.push(clean);
            }
        }
    }
    (!parts.is_empty()).then(|| parts.join("; "))
}

#[allow(clippy::too_many_arguments)]
fn resolve_segment_words(
    seg: &Record,
    para_text: &str,
    text_guid: &str,
    lookups: &Lookups<'_>,
    parse_missing: bool,
    parser: Option<&dyn WordParser>,
    stale: &mut Vec<StaleTarget>,
    links: &mut TextLinkData,
) -> Vec<WordCell> {
    let analysis_guids = seg.node.objsur_list("Analyses");
    if analysis_guids.is_empty() {
        // Slice paragraph text using UTF-16 offsets when a segment lacks stored analyses.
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
                let Some(form) = rec
                    .node
                    .any_form_text("Form", &lookups.vern_ws)
                    .map(|s| normalize_token(&s))
                    .filter(|s| !s.is_empty())
                else {
                    continue;
                };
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
                            links,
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
                            morphs: vec![MorphCell::unknown()],
                            wg,
                            wc: "?".to_string(),
                            ap: "unapproved".to_string(),
                            wa: "*".to_string(),
                        });
                    }
                }
            }
            "WfiAnalysis" => {
                cells.push(resolve_analysis(
                    rec, None, text_guid, lookups, stale, links,
                ));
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
        let (leading, trailing, mb) = raw_form
            .map(|f| lookups.morph_parts(&f, am_rec))
            .unwrap_or((None, None, "?".to_string()));

        let entry_guid = am_rec
            .and_then(|r| lookups.allomorph_to_entry.get(&r.guid).cloned())
            .or_else(|| msa_rec.and_then(|r| lookups.msa_to_entry.get(&r.guid).cloned()))
            .or_else(|| sense_rec.and_then(|r| lookups.entry_for_sense(&r.guid)));

        let lc = pm
            .lemma
            .filter(|s| !s.trim().is_empty())
            .map(|s| split_morph_boundaries(&s).2)
            .or_else(|| entry_guid.as_deref().and_then(|eg| lookups.entry_lemma(eg)))
            .unwrap_or_else(|| "?".to_string());

        let effective_sense = sense_rec.or_else(|| {
            let msa_g = msa_rec.map(|m| m.guid.as_str())?;
            let entry_g = entry_guid.as_deref()?;
            lookups.find_sense_for_msa(entry_g, msa_g)
        });

        let ge = pm
            .gloss
            .filter(|s| !s.trim().is_empty())
            .map(|s| sanitize_core(&s))
            .or_else(|| {
                effective_sense
                    .and_then(|s| preferred_form(&s.node, "Gloss", &lookups.anal_ws))
                    .map(|s| sanitize_core(&s))
            })
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "?".to_string());

        let ps = pm
            .pos
            .filter(|s| !s.trim().is_empty())
            .map(|s| sanitize_core(&s))
            .or_else(|| {
                msa_rec
                    .and_then(|m| lookups.msa_pos_guid(m))
                    .and_then(|pg| lookups.pos_abbr(&pg))
            })
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "?".to_string());

        morphs.push(MorphCell::new(
            leading,
            trailing,
            mb,
            lc,
            ge,
            ps,
            am_rec.map_or_else(|| "*".to_string(), |r| r.guid.clone()),
            msa_rec.map_or_else(|| "*".to_string(), |r| r.guid.clone()),
            effective_sense.map_or_else(|| "*".to_string(), |r| r.guid.clone()),
        ));
    }
    align_word_morphs(&mut morphs);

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
        .map(|g| canonical_guid(&g))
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
    links: &mut TextLinkData,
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

    let wc_guid = analysis.node.objsur_one("Category");
    let wc = resolve_typed_ref(
        lookups.graph,
        wc_guid.as_deref(),
        POS_CLASSES,
        "pos",
        text_guid,
        &format!("WfiAnalysis {} Category", analysis.guid),
        stale,
    )
    .and_then(|rec| lookups.pos_abbr(&rec.guid))
    .unwrap_or_else(|| "?".to_string());

    let ap = lookups.approval_for(analysis).to_string();
    let wa = analysis.guid.clone();
    let record_links = links.analysis_guids.insert(wa.clone());
    let mut analysis_ref = TextAnalysisRef {
        analysis_guid: wa.clone(),
        ..Default::default()
    };

    let bundle_guids = analysis.node.objsur_list("MorphBundles");
    let mut morphs = Vec::with_capacity(bundle_guids.len().max(1));
    for bundle_guid in bundle_guids {
        let Some(bundle) = resolve_typed_ref(
            lookups.graph,
            Some(&bundle_guid),
            &["WfiMorphBundle"],
            "morphBundle",
            text_guid,
            &format!("WfiAnalysis {} MorphBundles", analysis.guid),
            stale,
        ) else {
            continue;
        };

        let am_guid = bundle.node.objsur_one("Morph");
        let am_rec = resolve_typed_ref(
            lookups.graph,
            am_guid.as_deref(),
            MORPH_FORM_CLASSES,
            "allomorph",
            text_guid,
            &format!("WfiMorphBundle {} Morph", bundle.guid),
            stale,
        );
        let ms_guid = bundle.node.objsur_one("Msa");
        let msa_rec = resolve_typed_ref(
            lookups.graph,
            ms_guid.as_deref(),
            MSA_CLASSES,
            "msa",
            text_guid,
            &format!("WfiMorphBundle {} Msa", bundle.guid),
            stale,
        );
        let sn_guid = bundle.node.objsur_one("Sense");
        let sense_rec = resolve_typed_ref(
            lookups.graph,
            sn_guid.as_deref(),
            &["LexSense"],
            "sense",
            text_guid,
            &format!("WfiMorphBundle {} Sense", bundle.guid),
            stale,
        );

        let raw_form = preferred_form(&bundle.node, "Form", &lookups.vern_ws)
            .or_else(|| am_rec.and_then(|r| preferred_form(&r.node, "Form", &lookups.vern_ws)));
        let (leading, trailing, mb) = raw_form
            .map(|f| lookups.morph_parts(&f, am_rec))
            .unwrap_or((None, None, "?".to_string()));

        let entry_guid = am_rec
            .and_then(|r| lookups.allomorph_to_entry.get(&r.guid).cloned())
            .or_else(|| msa_rec.and_then(|r| lookups.msa_to_entry.get(&r.guid).cloned()))
            .or_else(|| sense_rec.and_then(|r| lookups.entry_for_sense(&r.guid)));
        if let Some(ref eg) = entry_guid {
            links.entry_guids.insert(eg.clone());
            if record_links {
                analysis_ref.entry_guids.insert(eg.clone());
            }
        }
        if record_links {
            if let Some(r) = am_rec {
                analysis_ref.allomorph_guids.insert(r.guid.clone());
            }
            if let Some(r) = msa_rec {
                analysis_ref.msa_guids.insert(r.guid.clone());
            }
            if let Some(r) = sense_rec {
                analysis_ref.sense_guids.insert(r.guid.clone());
            }
        }
        let lc = entry_guid
            .as_deref()
            .and_then(|eg| lookups.entry_lemma(eg))
            .unwrap_or_else(|| "?".to_string());

        let ge = preferred_form(&bundle.node, "Gloss", &lookups.anal_ws)
            .or_else(|| sense_rec.and_then(|s| preferred_form(&s.node, "Gloss", &lookups.anal_ws)))
            .map(|s| sanitize_core(&s))
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "?".to_string());

        let ps = msa_rec
            .and_then(|m| lookups.msa_pos_guid(m))
            .and_then(|pg| lookups.pos_abbr(&pg))
            .unwrap_or_else(|| "?".to_string());

        morphs.push(MorphCell::new(
            leading,
            trailing,
            mb,
            lc,
            ge,
            ps,
            am_rec.map_or_else(|| "*".to_string(), |r| r.guid.clone()),
            msa_rec.map_or_else(|| "*".to_string(), |r| r.guid.clone()),
            sense_rec.map_or_else(|| "*".to_string(), |r| r.guid.clone()),
        ));
    }

    if morphs.is_empty() {
        morphs.push(MorphCell::unknown());
    }
    align_word_morphs(&mut morphs);
    if record_links {
        links.analyses.push(analysis_ref);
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
