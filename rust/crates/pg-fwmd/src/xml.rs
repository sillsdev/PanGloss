//! Streaming `.fwdata` and `.fwbackup` reader retaining only records needed for interlinear `.fw.md` export.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{BufRead, BufReader, Read};
use std::path::Path;

use quick_xml::events::{BytesStart, Event};
use quick_xml::reader::Reader;

use crate::ExportError;

const ALLOWED_CLASSES: &[&str] = &[
    "LangProject",
    "Text",
    "StText",
    "StTxtPara",
    "Segment",
    "Note",
    "WfiWordform",
    "WfiAnalysis",
    "WfiGloss",
    "WfiMorphBundle",
    "PunctuationForm",
    "CmAgent",
    "LexEntry",
    "MoStemAllomorph",
    "MoAffixAllomorph",
    "MoAffixProcess",
    "MoMorphType",
    "MoStemMsa",
    "MoInflAffMsa",
    "MoDerivAffMsa",
    "MoUnclassifiedAffixMsa",
    "LexSense",
    "CmPossibility",
    "PartOfSpeech",
];

#[derive(Debug, Clone)]
pub(crate) struct WsForm {
    pub(crate) ws: String,
    pub(crate) form: String,
}

#[derive(Debug, Clone)]
pub(crate) struct Node {
    pub(crate) tag: String,
    pub(crate) attrs: Vec<(String, String)>,
    pub(crate) text: String,
    pub(crate) children: Vec<Node>,
}

impl Node {
    pub(crate) fn attr(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }

    pub(crate) fn child(&self, tag: &str) -> Option<&Node> {
        self.children.iter().find(|c| c.tag == tag)
    }

    pub(crate) fn children_named<'a>(
        &'a self,
        tag: &'a str,
    ) -> impl Iterator<Item = &'a Node> + 'a {
        self.children.iter().filter(move |c| c.tag == tag)
    }

    pub(crate) fn val_bool(&self, tag: &str) -> Option<bool> {
        let raw = self.child(tag)?.attr("val")?;
        match raw {
            "1" => Some(true),
            "0" => Some(false),
            _ if raw.eq_ignore_ascii_case("true") => Some(true),
            _ if raw.eq_ignore_ascii_case("false") => Some(false),
            _ => None,
        }
    }

    pub(crate) fn val_int(&self, tag: &str) -> Option<i64> {
        self.child(tag)?.attr("val")?.parse().ok()
    }

    pub(crate) fn objsur_one(&self, tag: &str) -> Option<String> {
        self.child(tag)?
            .children_named("objsur")
            .next()
            .and_then(|o| o.attr("guid"))
            .map(canonical_guid)
            .filter(|g| !g.is_empty())
    }

    pub(crate) fn objsur_list(&self, tag: &str) -> Vec<String> {
        let Some(c) = self.child(tag) else {
            return Vec::new();
        };
        c.children_named("objsur")
            .filter_map(|o| o.attr("guid"))
            .map(canonical_guid)
            .filter(|g| !g.is_empty())
            .collect()
    }

    pub(crate) fn ws_forms(&self, tag: &str) -> Vec<WsForm> {
        let Some(c) = self.child(tag) else {
            return Vec::new();
        };
        c.children
            .iter()
            .filter_map(|child| match child.tag.as_str() {
                "AUni" => Some(WsForm {
                    ws: child.attr("ws").unwrap_or_default().to_string(),
                    form: child.text.clone(),
                }),
                "AStr" => Some(WsForm {
                    ws: child.attr("ws").unwrap_or_default().to_string(),
                    form: concat_runs(child),
                }),
                _ => None,
            })
            .collect()
    }

    pub(crate) fn uni_text(&self, tag: &str) -> Option<String> {
        Some(self.child(tag)?.child("Uni")?.text.clone())
    }

    pub(crate) fn str_text(&self, tag: &str) -> Option<String> {
        Some(concat_runs(self.child(tag)?.child("Str")?))
    }

    /// Reads `<Form>` regardless of whether a record uses `Str`, `Uni`, `AUni`, or `AStr`.
    pub(crate) fn any_form_text(&self, tag: &str, preferred_ws: &[String]) -> Option<String> {
        if let Some(s) = self.str_text(tag).filter(|s| !s.trim().is_empty()) {
            return Some(s);
        }
        if let Some(s) = self.uni_text(tag).filter(|s| !s.trim().is_empty()) {
            return Some(s);
        }
        preferred_form(self, tag, preferred_ws)
    }
}

fn concat_runs(node: &Node) -> String {
    let mut out = String::new();
    for run in node.children_named("Run") {
        out.push_str(&run.text);
    }
    out
}

pub(crate) fn preferred_form(node: &Node, field: &str, preferred_ws: &[String]) -> Option<String> {
    let forms = node.ws_forms(field);
    preferred_non_empty(&forms, preferred_ws)
}

pub(crate) fn preferred_non_empty(forms: &[WsForm], preferred_ws: &[String]) -> Option<String> {
    let clean = |s: &str| {
        let trimmed = s.trim();
        (!trimmed.is_empty()).then(|| trimmed.to_string())
    };
    for ws in preferred_ws {
        if let Some(v) = forms
            .iter()
            .filter(|f| f.ws == *ws)
            .find_map(|f| clean(&f.form))
        {
            return Some(v);
        }
        if let Some(v) = forms
            .iter()
            .filter(|f| f.ws.eq_ignore_ascii_case(ws))
            .find_map(|f| clean(&f.form))
        {
            return Some(v);
        }
    }
    forms.iter().find_map(|f| clean(&f.form))
}

pub(crate) fn canonical_guid(raw: &str) -> String {
    raw.trim().to_ascii_lowercase()
}

/// Returns true when `raw` is a safe path/identifier token (ASCII alphanumeric and internal hyphens only, no separators, whitespace, or Windows reserved device names).
pub fn is_safe_guid(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    (1..=128).contains(&bytes.len())
        && !bytes.starts_with(b"-")
        && !bytes.ends_with(b"-")
        && bytes
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || *b == b'-')
        && !is_windows_reserved_name(raw)
}

fn is_windows_reserved_name(raw: &str) -> bool {
    let stem = raw.split('.').next().unwrap_or(raw);
    const RESERVED: &[&str] = &[
        "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
        "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
    ];
    RESERVED.iter().any(|name| stem.eq_ignore_ascii_case(name))
}

#[derive(Debug)]
pub(crate) struct Record {
    pub(crate) class: &'static str,
    pub(crate) guid: String,
    pub(crate) owner_guid: Option<String>,
    pub(crate) node: Node,
}

#[derive(Debug, Default)]
pub(crate) struct Graph {
    records: Vec<Record>,
    index: HashMap<String, usize>,
}

impl Graph {
    pub(crate) fn get(&self, guid: &str) -> Option<&Record> {
        let key = canonical_guid(guid);
        self.index.get(&key).map(|&i| &self.records[i])
    }

    pub(crate) fn by_class<'a>(&'a self, class: &'a str) -> impl Iterator<Item = &'a Record> + 'a {
        self.records.iter().filter(move |r| r.class == class)
    }

    pub(crate) fn by_classes<'a>(
        &'a self,
        classes: &'a [&'static str],
    ) -> impl Iterator<Item = &'a Record> + 'a {
        self.records
            .iter()
            .filter(move |r| classes.contains(&r.class))
    }
}

pub(crate) fn parse_path(path: &Path) -> Result<(Graph, Option<String>), ExportError> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase());
    match ext.as_deref() {
        Some("fwbackup") => parse_fwbackup(path),
        _ => {
            let file = File::open(path).map_err(ExportError::Io)?;
            let graph = parse_reader(BufReader::new(file))?;
            let project_name = path
                .file_stem()
                .and_then(|s| s.to_str())
                .map(str::to_string);
            Ok((graph, project_name))
        }
    }
}

const MAX_FWDATA_BYTES: u64 = 512 * 1024 * 1024;

pub(crate) fn parse_limited_fwdata<R: Read>(
    entry: R,
    entry_name: &str,
    max_bytes: u64,
) -> Result<Graph, ExportError> {
    let mut limited = entry.take(max_bytes.saturating_add(1));
    let result = parse_reader(BufReader::new(&mut limited));
    if limited.limit() == 0 {
        return Err(ExportError::Backup(format!(
            "{entry_name}: uncompressed size exceeds {max_bytes} bytes"
        )));
    }
    result
}

fn parse_fwbackup(path: &Path) -> Result<(Graph, Option<String>), ExportError> {
    let file = File::open(path).map_err(ExportError::Io)?;
    let mut archive = zip::ZipArchive::new(file)
        .map_err(|e| ExportError::Backup(format!("{}: {e}", path.display())))?;
    let mut fwdata_name: Option<String> = None;
    for i in 0..archive.len() {
        let entry = archive
            .by_index(i)
            .map_err(|e| ExportError::Backup(e.to_string()))?;
        let raw_name = entry.name().to_string();
        let normalized = raw_name.replace('\\', "/");
        if !normalized.contains('/') && normalized.to_ascii_lowercase().ends_with(".fwdata") {
            fwdata_name = Some(raw_name);
        }
    }
    let fwdata_name = fwdata_name.ok_or_else(|| {
        ExportError::Backup(format!("{}: no top-level .fwdata entry", path.display()))
    })?;
    let project_name = Path::new(&fwdata_name)
        .file_stem()
        .and_then(|s| s.to_str())
        .map(str::to_string);
    let entry = archive
        .by_name(&fwdata_name)
        .map_err(|e| ExportError::Backup(e.to_string()))?;
    if entry.size() > MAX_FWDATA_BYTES {
        return Err(ExportError::Backup(format!(
            "{fwdata_name}: uncompressed size exceeds {MAX_FWDATA_BYTES} bytes"
        )));
    }
    let graph = parse_limited_fwdata(entry, &fwdata_name, MAX_FWDATA_BYTES)?;
    Ok((graph, project_name))
}

fn allowed_class(name: &str) -> Option<&'static str> {
    ALLOWED_CLASSES.iter().copied().find(|&c| c == name)
}

type RtHeader = (Option<&'static str>, Option<String>, Option<String>);

fn rt_header(e: &BytesStart<'_>) -> Result<RtHeader, ExportError> {
    let (mut class, mut guid, mut owner) = (None, None, None);
    for attr in e.attributes() {
        let attr = attr.map_err(|err| ExportError::Xml(err.to_string()))?;
        let key = attr.key.as_ref();
        if class.is_none() && key == b"class" {
            let v = attr
                .unescape_value()
                .map_err(|err| ExportError::Xml(err.to_string()))?;
            class = allowed_class(&v);
        } else if guid.is_none() && key == b"guid" {
            let v = attr
                .unescape_value()
                .map_err(|err| ExportError::Xml(err.to_string()))?;
            let canon = canonical_guid(&v);
            if is_safe_guid(&canon) {
                guid = Some(canon);
            }
        } else if owner.is_none() && key == b"ownerguid" {
            let v = attr
                .unescape_value()
                .map_err(|err| ExportError::Xml(err.to_string()))?;
            let canon = canonical_guid(&v);
            if is_safe_guid(&canon) {
                owner = Some(canon);
            }
        }
    }
    Ok((class, guid, owner))
}

pub(crate) fn parse_reader<R: BufRead>(reader: R) -> Result<Graph, ExportError> {
    let mut reader = Reader::from_reader(reader);
    // Preserve leading and trailing spaces inside `<Run>` nodes so paragraph offsets stay aligned.
    reader.config_mut().trim_text(false);

    let mut buf = Vec::new();
    let mut skip = Vec::new();
    let mut graph = Graph::default();
    let mut seen_guids = HashSet::new();
    let mut saw_any_rt = false;

    loop {
        let event = reader
            .read_event_into(&mut buf)
            .map_err(|e| ExportError::Xml(e.to_string()))?;
        let (e, empty) = match event {
            Event::Eof => break,
            Event::Start(e) if e.local_name().as_ref() == b"rt" => (e, false),
            Event::Empty(e) if e.local_name().as_ref() == b"rt" => (e, true),
            _ => {
                buf.clear();
                continue;
            }
        };
        saw_any_rt = true;
        let (class, guid, owner_guid) = rt_header(&e)?;
        let (Some(class), Some(guid)) = (class, guid) else {
            if !empty {
                reader
                    .read_to_end_into(e.name(), &mut skip)
                    .map_err(|err| ExportError::Xml(err.to_string()))?;
                skip.clear();
            }
            buf.clear();
            continue;
        };
        if !seen_guids.insert(guid.clone()) {
            // Preserve the first retained record for a duplicate guid.
            if !empty {
                reader
                    .read_to_end_into(e.name(), &mut skip)
                    .map_err(|err| ExportError::Xml(err.to_string()))?;
                skip.clear();
            }
            buf.clear();
            continue;
        }
        let node = if empty {
            Node {
                tag: class.to_string(),
                attrs: Vec::new(),
                text: String::new(),
                children: Vec::new(),
            }
        } else {
            parse_rt_body(&mut reader, class)?
        };
        let idx = graph.records.len();
        graph.index.insert(guid.clone(), idx);
        graph.records.push(Record {
            class,
            guid,
            owner_guid,
            node,
        });
        buf.clear();
    }

    if !saw_any_rt {
        return Err(ExportError::NotFwdata);
    }
    Ok(graph)
}

fn parse_rt_body<R: BufRead>(reader: &mut Reader<R>, class: &str) -> Result<Node, ExportError> {
    let mut buf = Vec::new();
    let mut stack: Vec<Node> = vec![Node {
        tag: class.to_string(),
        attrs: Vec::new(),
        text: String::new(),
        children: Vec::new(),
    }];

    loop {
        let event = reader
            .read_event_into(&mut buf)
            .map_err(|e| ExportError::Xml(e.to_string()))?;
        match event {
            Event::Start(e) => {
                let node = build_node(&e)?;
                stack.push(node);
            }
            Event::Empty(e) => {
                let node = build_node(&e)?;
                if let Some(parent) = stack.last_mut() {
                    parent.children.push(node);
                }
            }
            Event::Text(t) => {
                let text = t.unescape().map_err(|e| ExportError::Xml(e.to_string()))?;
                if let Some(top) = stack.last_mut() {
                    top.text.push_str(&text);
                }
            }
            Event::CData(t) => {
                let text = String::from_utf8_lossy(t.as_ref());
                if let Some(top) = stack.last_mut() {
                    top.text.push_str(&text);
                }
            }
            Event::End(_) => {
                if stack.len() == 1 {
                    return Ok(stack.pop().expect("root node present"));
                }
                let finished = stack.pop().expect("child node present");
                if let Some(parent) = stack.last_mut() {
                    parent.children.push(finished);
                }
            }
            Event::Eof => {
                return Err(ExportError::Xml(
                    "unexpected end of file inside <rt> element".to_string(),
                ));
            }
            _ => {}
        }
        buf.clear();
    }
}

fn build_node(e: &BytesStart<'_>) -> Result<Node, ExportError> {
    let tag = String::from_utf8_lossy(e.local_name().into_inner()).into_owned();
    let mut attrs = Vec::new();
    for attr in e.attributes() {
        let attr = attr.map_err(|err| ExportError::Xml(err.to_string()))?;
        let key = String::from_utf8_lossy(attr.key.local_name().into_inner()).into_owned();
        if matches!(key.as_str(), "val" | "guid" | "ws") {
            let value = attr
                .unescape_value()
                .map_err(|err| ExportError::Xml(err.to_string()))?
                .into_owned();
            attrs.push((key, value));
        }
    }
    Ok(Node {
        tag,
        attrs,
        text: String::new(),
        children: Vec::new(),
    })
}
