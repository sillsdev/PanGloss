//! Opt-in streaming reader for Grammar Guide records, open Motif issues, and `silfw://` links from `.fwdata` and `.fwbackup` files.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::File;
use std::io::{BufRead, BufReader, Read};
use std::path::Path;

use quick_xml::events::{BytesStart, Event};
use quick_xml::reader::Reader;
use serde::{Deserialize, Serialize};
use unicode_normalization::UnicodeNormalization;

use crate::ImportError;

const GUIDE_LIST_NAME: &str = "Grammar Guide";
const LEGACY_GUIDE_LIST_NAME: &str = "Grammar Design Records";
const MAX_FWDATA_BYTES: u64 = 512 * 1024 * 1024;

/// Parsed `silfw://` link extracted from a FieldWorks rich-text run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SilfwLink {
    pub raw_url: String,
    pub target_guid: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub database: Option<String>,
    pub resolved: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_class: Option<String>,
}

/// One rich-text run inside an `StTxtPara`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RichRun {
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ws: Option<String>,
    pub bold: bool,
    pub italic: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub named_style: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub silfw_link: Option<SilfwLink>,
}

/// One paragraph from an `StText` owned by a Guide record or issue.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RichParagraph {
    pub style: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_ws: Option<String>,
    pub runs: Vec<RichRun>,
}

/// One Grammar Guide section read from a `CmPossibilityList` item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GuideRecord {
    pub guid: String,
    pub abbreviation: String,
    pub title: String,
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_guid: Option<String>,
    pub position: usize,
    pub discussion: Vec<RichParagraph>,
    pub links: Vec<SilfwLink>,
}

/// One open Motif issue read from an `RnGenericRec` carrying `MotifIssueNumber`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IssueRecord {
    pub guid: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub number: Option<u64>,
    pub raw_number: String,
    pub title: String,
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_guid: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_parent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<i64>,
    pub data: BTreeMap<String, String>,
    pub description: Vec<RichParagraph>,
    pub discussion: Vec<RichParagraph>,
    pub further_questions: Vec<RichParagraph>,
    pub links: Vec<SilfwLink>,
}

/// A link whose target GUID is missing from the project (or an invalid parent target).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DanglingLink {
    pub from_guid: String,
    pub target_guid: String,
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_url: Option<String>,
    pub reason: String,
}

/// Result of reading Grammar Guide records, open issues, and links from a project file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GuideAndIssues {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_name: Option<String>,
    pub default_analysis_ws: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_vernacular_ws: Option<String>,
    pub known_objects: BTreeMap<String, String>,
    pub guide_records: Vec<GuideRecord>,
    pub open_issues: Vec<IssueRecord>,
    pub dangling_links: Vec<DanglingLink>,
    pub findings: Vec<String>,
}

/// Reads Grammar Guide records, open issues, and `silfw://` links from a `.fwdata` or `.fwbackup` file.
pub fn read_guide_and_issues_from_path(path: &Path) -> Result<GuideAndIssues, ImportError> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase());
    if ext.as_deref() == Some("fwbackup") {
        return read_from_fwbackup(path);
    }
    let file = File::open(path).map_err(ImportError::Io)?;
    let mut parsed = read_guide_and_issues_from_reader(BufReader::new(file))?;
    parsed.project_name = path
        .file_stem()
        .and_then(|s| s.to_str())
        .map(str::to_string);
    Ok(parsed)
}

/// Reads Grammar Guide records, open issues, and `silfw://` links from any buffered `.fwdata` XML reader.
pub fn read_guide_and_issues_from_reader<R: BufRead>(
    reader: R,
) -> Result<GuideAndIssues, ImportError> {
    let raw = stream_raw(reader)?;
    Ok(assemble(raw))
}

fn read_from_fwbackup(path: &Path) -> Result<GuideAndIssues, ImportError> {
    let file = File::open(path).map_err(ImportError::Io)?;
    let mut archive = zip::ZipArchive::new(file)
        .map_err(|e| ImportError::Backup(format!("{}: {e}", path.display())))?;
    let mut fwdata_name: Option<String> = None;
    for i in 0..archive.len() {
        let entry = archive
            .by_index(i)
            .map_err(|e| ImportError::Backup(e.to_string()))?;
        let raw_name = entry.name().to_string();
        let normalized = raw_name.replace('\\', "/");
        if !normalized.contains('/') && normalized.to_ascii_lowercase().ends_with(".fwdata") {
            fwdata_name = Some(raw_name);
        }
    }
    let fwdata_name = fwdata_name.ok_or_else(|| {
        ImportError::Backup(format!("{}: no top-level .fwdata entry", path.display()))
    })?;
    let project_name = Path::new(&fwdata_name)
        .file_stem()
        .and_then(|s| s.to_str())
        .map(str::to_string);
    let entry = archive
        .by_name(&fwdata_name)
        .map_err(|e| ImportError::Backup(e.to_string()))?;
    if entry.size() > MAX_FWDATA_BYTES {
        return Err(ImportError::Backup(format!(
            "{fwdata_name}: uncompressed size exceeds {MAX_FWDATA_BYTES} bytes"
        )));
    }
    let mut limited = entry.take(MAX_FWDATA_BYTES.saturating_add(1));
    let mut parsed = read_guide_and_issues_from_reader(BufReader::new(&mut limited))?;
    if limited.limit() == 0 {
        return Err(ImportError::Backup(format!(
            "{fwdata_name}: uncompressed size exceeds {MAX_FWDATA_BYTES} bytes"
        )));
    }
    parsed.project_name = project_name;
    Ok(parsed)
}

#[derive(Debug, Default)]
struct RawRun {
    text: String,
    ws: Option<String>,
    bold: bool,
    italic: bool,
    named_style: Option<String>,
    link_url: Option<String>,
}

#[derive(Debug, Default)]
struct RawPara {
    style: String,
    runs: Vec<RawRun>,
}

#[derive(Debug, Default)]
struct RawList {
    guid: String,
    names: Vec<(String, String)>,
    possibilities: Vec<String>,
}

#[derive(Debug, Default)]
struct RawPossibility {
    guid: String,
    abbreviations: Vec<(String, String)>,
    names: Vec<(String, String)>,
    descriptions: Vec<(String, String)>,
    discussion: Option<String>,
    sub_possibilities: Vec<String>,
}

#[derive(Debug, Default)]
struct RawGenericRec {
    guid: String,
    title: String,
    description: Option<String>,
    discussion: Option<String>,
    further_questions: Option<String>,
    customs: HashMap<String, String>,
}

#[derive(Debug, Default)]
struct RawData {
    saw_rt: bool,
    known_objects: BTreeMap<String, String>,
    analysis_wss: Vec<String>,
    vernacular_wss: Vec<String>,
    lists: Vec<RawList>,
    possibilities: HashMap<String, RawPossibility>,
    notebooks: Vec<Vec<String>>,
    generic_recs: HashMap<String, RawGenericRec>,
    st_texts: HashMap<String, Vec<String>>,
    st_paras: HashMap<String, RawPara>,
}

#[derive(Debug, Clone)]
struct Node {
    tag: String,
    attrs: Vec<(String, String)>,
    text: String,
    children: Vec<Node>,
}

impl Node {
    fn attr(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }

    fn child(&self, tag: &str) -> Option<&Node> {
        self.children.iter().find(|c| c.tag == tag)
    }

    fn children_named<'a>(&'a self, tag: &'a str) -> impl Iterator<Item = &'a Node> + 'a {
        self.children.iter().filter(move |c| c.tag == tag)
    }

    fn objsur_one(&self, tag: &str) -> Option<String> {
        self.child(tag)?
            .children_named("objsur")
            .next()
            .and_then(|o| o.attr("guid"))
            .map(canonical_guid)
            .filter(|g| !g.is_empty())
    }

    fn objsur_list(&self, tag: &str) -> Vec<String> {
        let Some(c) = self.child(tag) else {
            return Vec::new();
        };
        c.children_named("objsur")
            .filter_map(|o| o.attr("guid"))
            .map(canonical_guid)
            .filter(|g| !g.is_empty())
            .collect()
    }

    fn ws_forms(&self, tag: &str) -> Vec<(String, String)> {
        let Some(c) = self.child(tag) else {
            return Vec::new();
        };
        c.children
            .iter()
            .filter_map(|child| match child.tag.as_str() {
                "AUni" => Some((
                    child.attr("ws").unwrap_or_default().to_string(),
                    child.text.clone(),
                )),
                "AStr" => Some((
                    child.attr("ws").unwrap_or_default().to_string(),
                    concat_runs(child),
                )),
                _ => None,
            })
            .collect()
    }

    fn uni_text(&self, tag: &str) -> Option<String> {
        Some(self.child(tag)?.child("Uni")?.text.clone())
    }

    fn str_text(&self, tag: &str) -> Option<String> {
        Some(concat_runs(self.child(tag)?.child("Str")?))
    }
}

fn concat_runs(node: &Node) -> String {
    let mut out = String::new();
    for run in node.children_named("Run") {
        out.push_str(&run.text);
    }
    out
}

fn is_retained_class(class: &str) -> bool {
    matches!(
        class,
        "LangProject"
            | "CmPossibilityList"
            | "CmPossibility"
            | "RnResearchNbk"
            | "RnGenericRec"
            | "StText"
            | "StTxtPara"
    )
}

fn stream_raw<R: BufRead>(reader: R) -> Result<RawData, ImportError> {
    let mut xml = Reader::from_reader(reader);
    xml.config_mut().trim_text(false);
    let mut buf = Vec::new();
    let mut data = RawData::default();
    let mut stack: Vec<Node> = Vec::new();
    let mut active_class: Option<String> = None;
    let mut active_guid: Option<String> = None;
    let mut skipping_rt = false;
    let mut skip_depth = 0usize;

    loop {
        match xml.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => {
                let tag = local_name(e.name().as_ref())?;
                if skipping_rt {
                    skip_depth += 1;
                } else if active_class.is_none() && tag == "rt" {
                    data.saw_rt = true;
                    let (class, guid) = rt_header(&e)?;
                    if !guid.is_empty() && !class.is_empty() {
                        data.known_objects.insert(guid.clone(), class.clone());
                    }
                    if is_retained_class(&class) && !guid.is_empty() {
                        active_class = Some(class);
                        active_guid = Some(guid);
                        stack.push(Node {
                            tag,
                            attrs: Vec::new(),
                            text: String::new(),
                            children: Vec::new(),
                        });
                    } else {
                        skipping_rt = true;
                        skip_depth = 1;
                    }
                } else if active_class.is_some() {
                    let attrs = read_attrs(&e)?;
                    stack.push(Node {
                        tag,
                        attrs,
                        text: String::new(),
                        children: Vec::new(),
                    });
                }
            }
            Ok(Event::Empty(e)) => {
                let tag = local_name(e.name().as_ref())?;
                if skipping_rt {
                    // Self-closing tag inside a skipped record does not change skip depth.
                } else if active_class.is_none() && tag == "rt" {
                    data.saw_rt = true;
                    let (class, guid) = rt_header(&e)?;
                    if !guid.is_empty() && !class.is_empty() {
                        data.known_objects.insert(guid, class);
                    }
                } else if let Some(parent) = stack.last_mut() {
                    let attrs = read_attrs(&e)?;
                    parent.children.push(Node {
                        tag,
                        attrs,
                        text: String::new(),
                        children: Vec::new(),
                    });
                }
            }
            Ok(Event::Text(e)) => {
                if !skipping_rt {
                    if let Some(top) = stack.last_mut() {
                        let text = e
                            .unescape()
                            .map_err(|err| ImportError::Xml(err.to_string()))?;
                        top.text.push_str(&text);
                    }
                }
            }
            Ok(Event::CData(e)) => {
                if !skipping_rt {
                    if let Some(top) = stack.last_mut() {
                        let text = std::str::from_utf8(e.as_ref())
                            .map_err(|err| ImportError::Xml(err.to_string()))?;
                        top.text.push_str(text);
                    }
                }
            }
            Ok(Event::End(_)) => {
                if skipping_rt {
                    skip_depth -= 1;
                    if skip_depth == 0 {
                        skipping_rt = false;
                    }
                } else if let Some(node) = stack.pop() {
                    if let Some(parent) = stack.last_mut() {
                        parent.children.push(node);
                    } else if let (Some(class), Some(guid)) =
                        (active_class.take(), active_guid.take())
                    {
                        record_node(&mut data, &class, guid, &node);
                    }
                }
            }
            Ok(Event::Eof) => break,
            Err(e) => return Err(ImportError::Xml(e.to_string())),
            _ => {}
        }
        buf.clear();
    }

    if !data.saw_rt {
        return Err(ImportError::NotFwdata);
    }
    Ok(data)
}

fn local_name(raw: &[u8]) -> Result<String, ImportError> {
    std::str::from_utf8(raw)
        .map(str::to_string)
        .map_err(|e| ImportError::Xml(e.to_string()))
}

fn read_attrs(e: &BytesStart<'_>) -> Result<Vec<(String, String)>, ImportError> {
    let mut out = Vec::new();
    for attr in e.attributes() {
        let attr = attr.map_err(|err| ImportError::Xml(err.to_string()))?;
        let key = local_name(attr.key.as_ref())?;
        let value = attr
            .unescape_value()
            .map_err(|err| ImportError::Xml(err.to_string()))?
            .into_owned();
        out.push((key, value));
    }
    Ok(out)
}

fn rt_header(e: &BytesStart<'_>) -> Result<(String, String), ImportError> {
    let mut class = String::new();
    let mut guid = String::new();
    for attr in e.attributes() {
        let attr = attr.map_err(|err| ImportError::Xml(err.to_string()))?;
        let key = attr.key.as_ref();
        if key == b"class" && class.is_empty() {
            class = attr
                .unescape_value()
                .map_err(|err| ImportError::Xml(err.to_string()))?
                .into_owned();
        } else if key == b"guid" && guid.is_empty() {
            let v = attr
                .unescape_value()
                .map_err(|err| ImportError::Xml(err.to_string()))?;
            guid = canonical_guid(&v);
        }
    }
    Ok((class, guid))
}

fn record_node(data: &mut RawData, class: &str, guid: String, node: &Node) {
    match class {
        "LangProject" => {
            if let Some(ws) = node.uni_text("CurAnalysisWss") {
                data.analysis_wss.extend(split_ws(&ws));
            }
            if let Some(ws) = node.uni_text("AnalysisWss") {
                data.analysis_wss.extend(split_ws(&ws));
            }
            if let Some(ws) = node.uni_text("CurVernWss") {
                data.vernacular_wss.extend(split_ws(&ws));
            }
            if let Some(ws) = node.uni_text("VernWss") {
                data.vernacular_wss.extend(split_ws(&ws));
            }
        }
        "CmPossibilityList" => {
            data.lists.push(RawList {
                guid,
                names: node.ws_forms("Name"),
                possibilities: node.objsur_list("Possibilities"),
            });
        }
        "CmPossibility" => {
            data.possibilities.insert(
                guid.clone(),
                RawPossibility {
                    guid,
                    abbreviations: node.ws_forms("Abbreviation"),
                    names: node.ws_forms("Name"),
                    descriptions: node.ws_forms("Description"),
                    discussion: node.objsur_one("Discussion"),
                    sub_possibilities: node.objsur_list("SubPossibilities"),
                },
            );
        }
        "RnResearchNbk" => {
            data.notebooks.push(node.objsur_list("Records"));
        }
        "RnGenericRec" => {
            let mut customs = HashMap::new();
            for c in node.children_named("Custom") {
                if let Some(name) = c.attr("name") {
                    let value = c
                        .child("Str")
                        .map(concat_runs)
                        .or_else(|| c.child("Uni").map(|u| u.text.clone()))
                        .unwrap_or_default();
                    customs.insert(name.to_string(), value);
                }
            }
            data.generic_recs.insert(
                guid.clone(),
                RawGenericRec {
                    guid,
                    title: node.str_text("Title").unwrap_or_default(),
                    description: node.objsur_one("Description"),
                    discussion: node.objsur_one("Discussion"),
                    further_questions: node.objsur_one("FurtherQuestions"),
                    customs,
                },
            );
        }
        "StText" => {
            data.st_texts.insert(guid, node.objsur_list("Paragraphs"));
        }
        "StTxtPara" => {
            let style = node
                .child("StyleRules")
                .and_then(|sr| sr.child("Prop"))
                .and_then(|p| p.attr("namedStyle"))
                .unwrap_or_default()
                .to_string();
            let mut runs = Vec::new();
            if let Some(str_node) = node.child("Contents").and_then(|c| c.child("Str")) {
                for r in str_node.children_named("Run") {
                    let link_url = r
                        .attr("externalLink")
                        .or_else(|| r.attr("link"))
                        .map(str::to_string)
                        .or_else(|| {
                            r.attr("objData")
                                .filter(|d| d.to_ascii_lowercase().contains("silfw://"))
                                .map(extract_embedded_silfw)
                        });
                    runs.push(RawRun {
                        text: r.text.clone(),
                        ws: r.attr("ws").map(str::to_string),
                        bold: r.attr("bold").is_some_and(|v| v == "on" || v == "1"),
                        italic: r.attr("italic").is_some_and(|v| v == "on" || v == "1"),
                        named_style: r.attr("namedStyle").map(str::to_string),
                        link_url,
                    });
                }
            }
            data.st_paras.insert(guid, RawPara { style, runs });
        }
        _ => {}
    }
}

fn assemble(raw: RawData) -> GuideAndIssues {
    let default_analysis_ws = raw
        .analysis_wss
        .first()
        .cloned()
        .unwrap_or_else(|| "en".to_string());
    let default_vernacular_ws = raw.vernacular_wss.first().cloned();
    let preferred_ws = [
        Some(default_analysis_ws.clone()),
        default_vernacular_ws.clone(),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>();

    let mut dangling_links = Vec::new();
    let mut findings = Vec::new();

    let guide_records = assemble_guide(&raw, &preferred_ws, &mut dangling_links, &mut findings);
    let open_issues = assemble_open_issues(&raw, &mut dangling_links, &mut findings);

    dangling_links.sort();
    dangling_links.dedup();
    findings.sort();
    findings.dedup();

    GuideAndIssues {
        project_name: None,
        default_analysis_ws,
        default_vernacular_ws,
        known_objects: raw.known_objects,
        guide_records,
        open_issues,
        dangling_links,
        findings,
    }
}

fn assemble_guide(
    raw: &RawData,
    preferred_ws: &[String],
    dangling: &mut Vec<DanglingLink>,
    findings: &mut Vec<String>,
) -> Vec<GuideRecord> {
    let has_current = raw.lists.iter().any(|l| list_matches(l, GUIDE_LIST_NAME));
    let mut selected: Vec<&RawList> = raw
        .lists
        .iter()
        .filter(|l| {
            list_matches(l, GUIDE_LIST_NAME)
                || (!has_current && list_matches(l, LEGACY_GUIDE_LIST_NAME))
        })
        .collect();
    selected.sort_by(|a, b| a.guid.cmp(&b.guid));

    let mut records = Vec::new();
    let mut visited = HashSet::new();
    for list in selected {
        walk_possibilities(
            raw,
            &list.possibilities,
            None,
            &list.guid,
            preferred_ws,
            &mut visited,
            &mut records,
            dangling,
            findings,
        );
    }
    records
}

#[allow(clippy::too_many_arguments)]
fn walk_possibilities(
    raw: &RawData,
    guids: &[String],
    parent_guid: Option<&str>,
    owner_guid: &str,
    preferred_ws: &[String],
    visited: &mut HashSet<String>,
    out: &mut Vec<GuideRecord>,
    dangling: &mut Vec<DanglingLink>,
    findings: &mut Vec<String>,
) {
    for guid in guids {
        let Some(item) = raw.possibilities.get(guid) else {
            dangling.push(DanglingLink {
                from_guid: owner_guid.to_string(),
                target_guid: guid.clone(),
                kind: "guide-child".to_string(),
                text: None,
                tool: None,
                raw_url: None,
                reason: "target Guide record not found".to_string(),
            });
            continue;
        };
        if !visited.insert(guid.clone()) {
            findings.push(format!("guide-cycle: skipped repeated record {guid}"));
            continue;
        }
        let mut links = Vec::new();
        let discussion = resolve_st_text(
            raw,
            item.discussion.as_deref(),
            &item.guid,
            &mut links,
            dangling,
        );
        let position = out.len() + 1;
        out.push(GuideRecord {
            guid: item.guid.clone(),
            abbreviation: preferred_form(&item.abbreviations, preferred_ws).unwrap_or_default(),
            title: preferred_form(&item.names, preferred_ws).unwrap_or_default(),
            description: preferred_form(&item.descriptions, preferred_ws).unwrap_or_default(),
            parent_guid: parent_guid.map(str::to_string),
            position,
            discussion,
            links,
        });
        walk_possibilities(
            raw,
            &item.sub_possibilities,
            Some(&item.guid),
            &item.guid,
            preferred_ws,
            visited,
            out,
            dangling,
            findings,
        );
    }
}

fn assemble_open_issues(
    raw: &RawData,
    dangling: &mut Vec<DanglingLink>,
    findings: &mut Vec<String>,
) -> Vec<IssueRecord> {
    let candidate_guids: Vec<String> = if raw.notebooks.is_empty() {
        let mut keys: Vec<String> = raw.generic_recs.keys().cloned().collect();
        keys.sort();
        keys
    } else {
        let mut seen = HashSet::new();
        let mut list = Vec::new();
        for nb in &raw.notebooks {
            for guid in nb {
                if seen.insert(guid.clone()) {
                    list.push(guid.clone());
                }
            }
        }
        list
    };

    let all_issue_guids: HashSet<String> = candidate_guids
        .iter()
        .filter(|g| {
            raw.generic_recs
                .get(*g)
                .is_some_and(|rec| is_issue_record(rec))
        })
        .cloned()
        .collect();

    let mut parent_map: HashMap<String, Option<String>> = HashMap::new();
    for guid in &candidate_guids {
        let Some(rec) = raw.generic_recs.get(guid).filter(|r| is_issue_record(r)) else {
            continue;
        };
        let raw_parent = rec
            .customs
            .get("MotifIssueParent")
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let resolved_parent = raw_parent.as_deref().map(canonical_guid);
        parent_map.insert(guid.clone(), resolved_parent);
    }

    let mut issues = Vec::new();
    for guid in &candidate_guids {
        let Some(rec) = raw.generic_recs.get(guid).filter(|r| is_issue_record(r)) else {
            continue;
        };
        let status = rec
            .customs
            .get("MotifIssueStatus")
            .map(|s| s.trim().to_ascii_lowercase())
            .unwrap_or_else(|| "open".to_string());
        if status != "open" {
            continue;
        }
        let raw_number = rec
            .customs
            .get("MotifIssueNumber")
            .map(|s| s.trim().to_string())
            .unwrap_or_default();
        let number = raw_number.parse::<u64>().ok();
        let raw_parent = rec
            .customs
            .get("MotifIssueParent")
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let mut parent_guid = raw_parent.as_deref().map(canonical_guid);
        if let Some(ref p) = parent_guid {
            if !all_issue_guids.contains(p) {
                dangling.push(DanglingLink {
                    from_guid: guid.clone(),
                    target_guid: p.clone(),
                    kind: "issue-parent".to_string(),
                    text: None,
                    tool: None,
                    raw_url: None,
                    reason: "parent issue not found".to_string(),
                });
                parent_guid = None;
            } else if forms_parent_cycle(guid, &parent_map) {
                findings.push(format!("parent-loop: broke cycle at issue {guid}"));
                parent_guid = None;
            }
        }
        let position = rec
            .customs
            .get("MotifIssuePos")
            .and_then(|s| s.trim().parse::<i64>().ok());
        let data = rec
            .customs
            .get("MotifIssueData")
            .map(|s| parse_issue_data(s))
            .unwrap_or_default();
        let mut links = Vec::new();
        let description = resolve_st_text(
            raw,
            rec.description.as_deref(),
            &rec.guid,
            &mut links,
            dangling,
        );
        let discussion = resolve_st_text(
            raw,
            rec.discussion.as_deref(),
            &rec.guid,
            &mut links,
            dangling,
        );
        let further_questions = resolve_st_text(
            raw,
            rec.further_questions.as_deref(),
            &rec.guid,
            &mut links,
            dangling,
        );
        issues.push(IssueRecord {
            guid: rec.guid.clone(),
            number,
            raw_number,
            title: nfc(&rec.title),
            status,
            parent_guid,
            raw_parent,
            position,
            data,
            description,
            discussion,
            further_questions,
            links,
        });
    }

    issues.sort_by(|a, b| {
        (
            a.position.unwrap_or(i64::MAX),
            a.number.unwrap_or(u64::MAX),
            a.guid.as_str(),
        )
            .cmp(&(
                b.position.unwrap_or(i64::MAX),
                b.number.unwrap_or(u64::MAX),
                b.guid.as_str(),
            ))
    });
    issues
}

fn is_issue_record(rec: &RawGenericRec) -> bool {
    rec.customs
        .get("MotifIssueNumber")
        .is_some_and(|s| !s.trim().is_empty())
}

fn forms_parent_cycle(start: &str, parent_map: &HashMap<String, Option<String>>) -> bool {
    let mut visited = HashSet::new();
    let mut cur = start;
    while let Some(Some(next)) = parent_map.get(cur) {
        if !visited.insert(cur) {
            return true;
        }
        if next == start {
            return true;
        }
        cur = next.as_str();
    }
    false
}

fn resolve_st_text(
    raw: &RawData,
    st_guid: Option<&str>,
    owner_guid: &str,
    out_links: &mut Vec<SilfwLink>,
    dangling: &mut Vec<DanglingLink>,
) -> Vec<RichParagraph> {
    let Some(st_guid) = st_guid else {
        return Vec::new();
    };
    let Some(para_guids) = raw.st_texts.get(st_guid) else {
        return Vec::new();
    };
    let mut paras = Vec::new();
    for para_guid in para_guids {
        let Some(para) = raw.st_paras.get(para_guid) else {
            continue;
        };
        let mut runs = Vec::new();
        for run in &para.runs {
            let silfw_link = run
                .link_url
                .as_deref()
                .and_then(|url| parse_silfw_url(url, &raw.known_objects));
            if let Some(ref link) = silfw_link {
                out_links.push(link.clone());
                if !link.resolved {
                    dangling.push(DanglingLink {
                        from_guid: owner_guid.to_string(),
                        target_guid: link.target_guid.clone(),
                        kind: "silfw".to_string(),
                        text: (!run.text.is_empty()).then(|| nfc(&run.text)),
                        tool: link.tool.clone(),
                        raw_url: Some(link.raw_url.clone()),
                        reason: "target object not found in project".to_string(),
                    });
                }
            }
            runs.push(RichRun {
                text: nfc(&run.text),
                ws: run.ws.clone(),
                bold: run.bold,
                italic: run.italic,
                named_style: run.named_style.clone(),
                silfw_link,
            });
        }
        paras.push(RichParagraph {
            style: para.style.clone(),
            default_ws: None,
            runs,
        });
    }
    paras
}

/// Parses a `silfw://` URL (percent-decoding the query string first to handle FieldWorks' encoded `&`/`=`) and checks whether its target GUID exists.
pub fn parse_silfw_url(url: &str, known_objects: &BTreeMap<String, String>) -> Option<SilfwLink> {
    let trimmed = url.trim();
    if trimmed.len() < 8 || !trimmed[..8].eq_ignore_ascii_case("silfw://") {
        return None;
    }
    let query = trimmed.split_once('?').map(|(_, q)| q).unwrap_or_default();
    let decoded = percent_decode(query);
    let mut target_guid = None;
    let mut tool = None;
    let mut database = None;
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
            "database" => database = Some(val.to_string()),
            _ => {}
        }
    }
    let target_guid = target_guid?;
    let target_class = known_objects.get(&target_guid).cloned();
    let resolved = target_class.is_some();
    Some(SilfwLink {
        raw_url: trimmed.to_string(),
        target_guid,
        tool,
        database,
        resolved,
        target_class,
    })
}

/// Normalizes a GUID by stripping optional braces, lowercasing, and hyphenating 32-hex forms.
pub fn canonical_guid(raw: &str) -> String {
    let s = raw
        .trim()
        .trim_start_matches('{')
        .trim_end_matches('}')
        .to_ascii_lowercase();
    if s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit()) {
        format!(
            "{}-{}-{}-{}-{}",
            &s[0..8],
            &s[8..12],
            &s[12..16],
            &s[16..20],
            &s[20..32]
        )
    } else {
        s
    }
}

fn percent_decode(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' if i + 2 < bytes.len() => {
                if let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                    out.push((hi << 4) | lo);
                    i += 3;
                } else {
                    out.push(b'%');
                    i += 1;
                }
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn extract_embedded_silfw(obj_data: &str) -> String {
    let lower = obj_data.to_ascii_lowercase();
    if let Some(pos) = lower.find("silfw://") {
        obj_data[pos..]
            .split(|c: char| c.is_whitespace() || c == '"' || c == '\'')
            .next()
            .unwrap_or_default()
            .to_string()
    } else {
        obj_data.to_string()
    }
}

fn parse_issue_data(raw: &str) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for line in raw.split(|c| matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}')) {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some((k, v)) = trimmed.split_once(':') {
            let key = k.trim();
            if !key.is_empty() {
                out.insert(key.to_string(), nfc(v.trim()));
            }
        }
    }
    out
}

fn list_matches(list: &RawList, expected: &str) -> bool {
    list.names
        .iter()
        .any(|(_, name)| name.trim().eq_ignore_ascii_case(expected))
}

fn preferred_form(forms: &[(String, String)], preferred_ws: &[String]) -> Option<String> {
    for ws in preferred_ws {
        if let Some((_, v)) = forms
            .iter()
            .find(|(fws, fv)| fws.eq_ignore_ascii_case(ws) && !fv.trim().is_empty())
        {
            return Some(nfc(v.trim()));
        }
    }
    forms
        .iter()
        .find(|(_, fv)| !fv.trim().is_empty())
        .map(|(_, v)| nfc(v.trim()))
}

fn split_ws(raw: &str) -> Vec<String> {
    raw.split_whitespace().map(str::to_string).collect()
}

fn nfc(raw: &str) -> String {
    raw.nfc().collect()
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    fn sample_fwdata() -> &'static str {
        r#"<?xml version="1.0" encoding="utf-8"?>
<languageproject version="7000072">
  <rt class="LangProject" guid="00000000-0000-4000-8000-000000000050">
    <CurAnalysisWss><Uni>en</Uni></CurAnalysisWss>
    <CurVernWss><Uni>swh</Uni></CurVernWss>
  </rt>
  <rt class="PartOfSpeech" guid="00000000-0000-4000-8000-000000000003">
    <Name><AUni ws="en">Verb</AUni></Name>
  </rt>
  <rt class="CmPossibilityList" guid="10000000-0000-4000-8000-000000000001">
    <Name><AUni ws="en">Grammar Guide</AUni></Name>
    <Possibilities>
      <objsur guid="10000000-0000-4000-8000-000000000010" t="o" />
    </Possibilities>
  </rt>
  <rt class="CmPossibility" guid="10000000-0000-4000-8000-000000000010">
    <Abbreviation><AUni ws="en">GDR-1</AUni></Abbreviation>
    <Name><AUni ws="en">1. Orthography</AUni></Name>
    <Description><AUni ws="en">Alphabet notes</AUni></Description>
    <Discussion><objsur guid="20000000-0000-4000-8000-000000000001" t="o" /></Discussion>
    <SubPossibilities>
      <objsur guid="10000000-0000-4000-8000-000000000011" t="o" />
    </SubPossibilities>
  </rt>
  <rt class="CmPossibility" guid="10000000-0000-4000-8000-000000000011">
    <Abbreviation><AUni ws="en">GDR-2</AUni></Abbreviation>
    <Name><AUni ws="en">Digraphs</AUni></Name>
  </rt>
  <rt class="StText" guid="20000000-0000-4000-8000-000000000001">
    <Paragraphs>
      <objsur guid="20000000-0000-4000-8000-000000000002" t="o" />
    </Paragraphs>
  </rt>
  <rt class="StTxtPara" guid="20000000-0000-4000-8000-000000000002">
    <StyleRules><Prop namedStyle="Normal" /></StyleRules>
    <Contents>
      <Str>
        <Run ws="en">See </Run>
        <Run ws="en" externalLink="silfw://localhost/link?database%3dswh%26tool%3dlexiconEdit%26guid%3d00000000-0000-4000-8000-000000000003%26tag%3d">Verb</Run>
        <Run ws="en"> and </Run>
        <Run ws="en" externalLink="silfw://localhost/link?database=swh&amp;tool=lexiconEdit&amp;guid=99999999-9999-4000-8000-999999999999">Missing</Run>
      </Str>
    </Contents>
  </rt>
  <rt class="RnResearchNbk" guid="30000000-0000-4000-8000-000000000001">
    <Records>
      <objsur guid="30000000-0000-4000-8000-000000000010" t="o" />
      <objsur guid="30000000-0000-4000-8000-000000000011" t="o" />
      <objsur guid="30000000-0000-4000-8000-000000000012" t="o" />
      <objsur guid="30000000-0000-4000-8000-000000000013" t="o" />
    </Records>
  </rt>
  <rt class="RnGenericRec" guid="30000000-0000-4000-8000-000000000010">
    <Title><Str><Run ws="en">Verb epic</Run></Str></Title>
    <Custom name="MotifIssueNumber"><Str><Run ws="en">1</Run></Str></Custom>
    <Custom name="MotifIssueStatus"><Str><Run ws="en">open</Run></Str></Custom>
    <Custom name="MotifIssuePos"><Str><Run ws="en">10</Run></Str></Custom>
    <Custom name="MotifIssueData"><Str><Run ws="en">by: alice&#x2028;labels: verb</Run></Str></Custom>
  </rt>
  <rt class="RnGenericRec" guid="30000000-0000-4000-8000-000000000011">
    <Title><Str><Run ws="en">Done task</Run></Str></Title>
    <Custom name="MotifIssueNumber"><Str><Run ws="en">2</Run></Str></Custom>
    <Custom name="MotifIssueStatus"><Str><Run ws="en">done</Run></Str></Custom>
    <Custom name="MotifIssueParent"><Str><Run ws="en">{30000000-0000-4000-8000-000000000010}</Run></Str></Custom>
  </rt>
  <rt class="RnGenericRec" guid="30000000-0000-4000-8000-000000000012">
    <Title><Str><Run ws="en">Child task</Run></Str></Title>
    <Description><objsur guid="20000000-0000-4000-8000-000000000001" t="o" /></Description>
    <Custom name="MotifIssueNumber"><Str><Run ws="en">3</Run></Str></Custom>
    <Custom name="MotifIssueStatus"><Str><Run ws="en">open</Run></Str></Custom>
    <Custom name="MotifIssueParent"><Str><Run ws="en">30000000000040008000000000000010</Run></Str></Custom>
    <Custom name="MotifIssuePos"><Str><Run ws="en">20</Run></Str></Custom>
  </rt>
  <rt class="RnGenericRec" guid="30000000-0000-4000-8000-000000000013">
    <Title><Str><Run ws="en">Not an issue</Run></Str></Title>
    <Custom name="MotifIssueStatus"><Str><Run ws="en">open</Run></Str></Custom>
  </rt>
</languageproject>"#
    }

    #[test]
    fn reads_guide_records_open_issues_and_silfw_links() {
        let parsed =
            read_guide_and_issues_from_reader(Cursor::new(sample_fwdata().as_bytes())).unwrap();
        assert_eq!(parsed.default_analysis_ws, "en");
        assert_eq!(parsed.default_vernacular_ws.as_deref(), Some("swh"));
        assert_eq!(parsed.guide_records.len(), 2);
        assert_eq!(parsed.guide_records[0].abbreviation, "GDR-1");
        assert_eq!(parsed.guide_records[0].position, 1);
        assert_eq!(parsed.guide_records[0].parent_guid, None);
        assert_eq!(parsed.guide_records[1].abbreviation, "GDR-2");
        assert_eq!(parsed.guide_records[1].position, 2);
        assert_eq!(
            parsed.guide_records[1].parent_guid.as_deref(),
            Some("10000000-0000-4000-8000-000000000010")
        );

        let g1_links = &parsed.guide_records[0].links;
        assert_eq!(g1_links.len(), 2);
        assert!(g1_links[0].resolved);
        assert_eq!(g1_links[0].target_class.as_deref(), Some("PartOfSpeech"));
        assert!(!g1_links[1].resolved);
        assert_eq!(
            g1_links[1].target_guid,
            "99999999-9999-4000-8000-999999999999"
        );

        assert_eq!(parsed.open_issues.len(), 2);
        assert_eq!(parsed.open_issues[0].raw_number, "1");
        assert_eq!(
            parsed.open_issues[0].data.get("by").map(String::as_str),
            Some("alice")
        );
        assert_eq!(
            parsed.open_issues[0].data.get("labels").map(String::as_str),
            Some("verb")
        );
        assert_eq!(parsed.open_issues[1].raw_number, "3");
        assert_eq!(
            parsed.open_issues[1].parent_guid.as_deref(),
            Some("30000000-0000-4000-8000-000000000010")
        );

        assert!(parsed.dangling_links.iter().any(|d| {
            d.from_guid == "10000000-0000-4000-8000-000000000010"
                && d.target_guid == "99999999-9999-4000-8000-999999999999"
                && d.kind == "silfw"
        }));
    }

    #[test]
    fn breaks_issue_parent_cycle_and_reports_missing_parent() {
        let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<languageproject version="7000072">
  <rt class="RnResearchNbk" guid="30000000-0000-4000-8000-000000000001">
    <Records>
      <objsur guid="30000000-0000-4000-8000-000000000010" t="o" />
      <objsur guid="30000000-0000-4000-8000-000000000011" t="o" />
      <objsur guid="30000000-0000-4000-8000-000000000012" t="o" />
    </Records>
  </rt>
  <rt class="RnGenericRec" guid="30000000-0000-4000-8000-000000000010">
    <Title><Str><Run ws="en">Loop A</Run></Str></Title>
    <Custom name="MotifIssueNumber"><Str><Run ws="en">1</Run></Str></Custom>
    <Custom name="MotifIssueStatus"><Str><Run ws="en">open</Run></Str></Custom>
    <Custom name="MotifIssueParent"><Str><Run ws="en">30000000-0000-4000-8000-000000000011</Run></Str></Custom>
  </rt>
  <rt class="RnGenericRec" guid="30000000-0000-4000-8000-000000000011">
    <Title><Str><Run ws="en">Loop B</Run></Str></Title>
    <Custom name="MotifIssueNumber"><Str><Run ws="en">2</Run></Str></Custom>
    <Custom name="MotifIssueStatus"><Str><Run ws="en">open</Run></Str></Custom>
    <Custom name="MotifIssueParent"><Str><Run ws="en">30000000-0000-4000-8000-000000000010</Run></Str></Custom>
  </rt>
  <rt class="RnGenericRec" guid="30000000-0000-4000-8000-000000000012">
    <Title><Str><Run ws="en">Orphan</Run></Str></Title>
    <Custom name="MotifIssueNumber"><Str><Run ws="en">3</Run></Str></Custom>
    <Custom name="MotifIssueStatus"><Str><Run ws="en">open</Run></Str></Custom>
    <Custom name="MotifIssueParent"><Str><Run ws="en">00000000-0000-4000-8000-000000000999</Run></Str></Custom>
  </rt>
</languageproject>"#;
        let parsed = read_guide_and_issues_from_reader(Cursor::new(xml.as_bytes())).unwrap();
        assert_eq!(parsed.open_issues.len(), 3);
        assert!(parsed.open_issues.iter().all(|i| i.parent_guid.is_none()));
        assert!(parsed
            .findings
            .iter()
            .any(|f| f.starts_with("parent-loop:")));
        assert!(parsed.dangling_links.iter().any(|d| {
            d.kind == "issue-parent" && d.target_guid == "00000000-0000-4000-8000-000000000999"
        }));
    }

    #[test]
    fn canonicalizes_braced_and_compact_guids() {
        assert_eq!(
            canonical_guid("{00000000000040008000000000000010}"),
            "00000000-0000-4000-8000-000000000010"
        );
        assert_eq!(
            canonical_guid("01A21DBD-FA38-CAAC-704F-46C51BEEB9F0"),
            "01a21dbd-fa38-caac-704f-46c51beeb9f0"
        );
    }

    #[test]
    fn rejects_non_fwdata_input() {
        let err = read_guide_and_issues_from_reader(Cursor::new(b"<root/>")).unwrap_err();
        assert!(matches!(err, ImportError::NotFwdata));
    }

    #[test]
    fn reads_legacy_guide_list_name_when_new_name_is_absent() {
        let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<languageproject version="7000072">
  <rt class="CmPossibilityList" guid="10000000-0000-4000-8000-000000000001">
    <Name><AUni ws="en">Grammar Design Records</AUni></Name>
    <Possibilities>
      <objsur guid="10000000-0000-4000-8000-000000000010" t="o" />
    </Possibilities>
  </rt>
  <rt class="CmPossibility" guid="10000000-0000-4000-8000-000000000010">
    <Abbreviation><AUni ws="en">GDR-9</AUni></Abbreviation>
    <Name><AUni ws="en">Legacy record</AUni></Name>
  </rt>
</languageproject>"#;
        let parsed = read_guide_and_issues_from_reader(Cursor::new(xml.as_bytes())).unwrap();
        assert_eq!(parsed.guide_records.len(), 1);
        assert_eq!(parsed.guide_records[0].abbreviation, "GDR-9");
    }
}
