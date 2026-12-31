//! Pure deterministic `.fw.md` exporter, bidirectional link list builder, and structural validator for Grammar Guide sections and open issues.

use std::collections::{BTreeMap, HashSet};

use serde::{Deserialize, Serialize};
use unicode_normalization::UnicodeNormalization;

use crate::format::{sha256_hex, yaml_quote};
use crate::is_safe_guid;

/// Parsed `silfw://` reference carried by a rich-text run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SilfwRef {
    pub raw_url: String,
    pub target_guid: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub database: Option<String>,
}

/// One rich-text run inside a Guide or issue paragraph.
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
    pub silfw_link: Option<SilfwRef>,
}

/// One paragraph belonging to a Guide or issue rich-text field.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RichParagraph {
    pub style: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_ws: Option<String>,
    pub runs: Vec<RichRun>,
}

/// One Grammar Guide section ready for `.fw.md` export.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GuideSection {
    pub guid: String,
    pub abbreviation: String,
    pub title: String,
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_guid: Option<String>,
    pub position: usize,
    pub discussion: Vec<RichParagraph>,
}

/// One open Motif issue ready for `.fw.md` export.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IssueEntry {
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
}

/// Project input for pure Guide, issue, and link-list `.fw.md` export.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportSource {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_name: Option<String>,
    pub default_analysis_ws: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_vernacular_ws: Option<String>,
    pub known_objects: BTreeMap<String, String>,
    pub guide_records: Vec<GuideSection>,
    pub open_issues: Vec<IssueEntry>,
}

/// Whether a link was authored in prose (`silfw://`) or derived from structure (parent-child).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LinkOrigin {
    Authored,
    Derived,
}

/// One entry in the exported bidirectional link list.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkEntry {
    pub from: String,
    pub to: String,
    pub kind: String,
    pub origin: LinkOrigin,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool: Option<String>,
    pub resolved: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_class: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_url: Option<String>,
}

/// One deterministic exported `.fw.md` document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportedDoc {
    pub kind: String,
    pub guid: String,
    pub id: String,
    pub title: String,
    pub markdown: String,
    pub sha256: String,
}

/// Complete deterministic output of exporting Guide sections, open issues, and links.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectExport {
    pub guide: Vec<ExportedDoc>,
    pub issues: Vec<ExportedDoc>,
    pub links: Vec<LinkEntry>,
    pub dangling_links: Vec<LinkEntry>,
}

/// One structural validation problem reported on a `.fw.md` document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FwmdValidationError {
    pub code: String,
    pub line: usize,
    pub message: String,
}

/// Exports Grammar Guide sections, open issues, and a deduplicated bidirectional link list deterministically.
pub fn export_project(source: &ExportSource) -> ProjectExport {
    let mut guide_sections: Vec<&GuideSection> = source.guide_records.iter().collect();
    guide_sections
        .sort_by(|a, b| (a.position, a.guid.as_str()).cmp(&(b.position, b.guid.as_str())));

    let mut issues: Vec<&IssueEntry> = source.open_issues.iter().collect();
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

    let mut links = Vec::new();
    let mut guide_docs = Vec::with_capacity(guide_sections.len());
    for section in guide_sections {
        let from_guid = canonical_guid(&section.guid);
        if let Some(ref parent) = section.parent_guid {
            let to_guid = canonical_guid(parent);
            links.push(make_derived_link(
                &from_guid,
                &to_guid,
                "guide-parent",
                &source.known_objects,
            ));
        }
        collect_authored_links(
            &from_guid,
            &section.discussion,
            &source.known_objects,
            &mut links,
        );
        guide_docs.push(render_guide_section(section, source));
    }

    let open_issue_guids: HashSet<String> =
        issues.iter().map(|i| canonical_guid(&i.guid)).collect();

    let mut issue_docs = Vec::with_capacity(issues.len());
    for issue in issues {
        let from_guid = canonical_guid(&issue.guid);
        if let Some(ref parent) = issue.parent_guid {
            let to_guid = canonical_guid(parent);
            links.push(make_derived_link(
                &from_guid,
                &to_guid,
                "issue-parent",
                &source.known_objects,
            ));
        } else if let Some(ref raw_parent) = issue.raw_parent {
            let to_guid = canonical_guid(raw_parent);
            if !to_guid.is_empty() && !open_issue_guids.contains(&to_guid) {
                let target_class = source.known_objects.get(&to_guid).cloned();
                links.push(LinkEntry {
                    from: from_guid.clone(),
                    to: to_guid,
                    kind: "issue-parent".to_string(),
                    origin: LinkOrigin::Derived,
                    text: None,
                    tool: None,
                    resolved: false,
                    target_class,
                    raw_url: None,
                });
            }
        }
        collect_authored_links(
            &from_guid,
            &issue.description,
            &source.known_objects,
            &mut links,
        );
        collect_authored_links(
            &from_guid,
            &issue.discussion,
            &source.known_objects,
            &mut links,
        );
        collect_authored_links(
            &from_guid,
            &issue.further_questions,
            &source.known_objects,
            &mut links,
        );
        issue_docs.push(render_issue(issue, source));
    }

    links.sort();
    links.dedup();
    let dangling_links: Vec<LinkEntry> = links.iter().filter(|l| !l.resolved).cloned().collect();

    ProjectExport {
        guide: guide_docs,
        issues: issue_docs,
        links,
        dangling_links,
    }
}

/// Returns all outgoing links whose `from` GUID matches `guid`.
pub fn links_from<'a>(links: &'a [LinkEntry], guid: &str) -> Vec<&'a LinkEntry> {
    let target = canonical_guid(guid);
    links.iter().filter(|l| l.from == target).collect()
}

/// Returns all incoming links whose `to` GUID matches `guid`.
pub fn links_to<'a>(links: &'a [LinkEntry], guid: &str) -> Vec<&'a LinkEntry> {
    let target = canonical_guid(guid);
    links.iter().filter(|l| l.to == target).collect()
}

fn make_derived_link(
    from: &str,
    to: &str,
    kind: &str,
    known_objects: &BTreeMap<String, String>,
) -> LinkEntry {
    let target_class = known_objects.get(to).cloned();
    LinkEntry {
        from: from.to_string(),
        to: to.to_string(),
        kind: kind.to_string(),
        origin: LinkOrigin::Derived,
        text: None,
        tool: None,
        resolved: target_class.is_some(),
        target_class,
        raw_url: None,
    }
}

fn collect_authored_links(
    from: &str,
    paragraphs: &[RichParagraph],
    known_objects: &BTreeMap<String, String>,
    out: &mut Vec<LinkEntry>,
) {
    for para in paragraphs {
        for run in &para.runs {
            let Some(ref link) = run.silfw_link else {
                continue;
            };
            let to_guid = canonical_guid(&link.target_guid);
            let target_class = known_objects.get(&to_guid).cloned();
            let text = (!run.text.is_empty()).then(|| nfc(&run.text));
            out.push(LinkEntry {
                from: from.to_string(),
                to: to_guid,
                kind: "silfw".to_string(),
                origin: LinkOrigin::Authored,
                text,
                tool: link.tool.clone(),
                resolved: target_class.is_some(),
                target_class,
                raw_url: Some(link.raw_url.clone()),
            });
        }
    }
}

fn render_guide_section(section: &GuideSection, source: &ExportSource) -> ExportedDoc {
    let guid = safe_guid_token(&section.guid);
    let id = if section.abbreviation.trim().is_empty() {
        guid.clone()
    } else {
        sanitize_prose(section.abbreviation.trim())
    };
    let record_path = format!("/lists/GDR/{id}");
    let parent = section
        .parent_guid
        .as_deref()
        .map(|p| sanitize_prose(&canonical_guid(p)))
        .unwrap_or_default();
    let title = sanitize_prose(section.title.trim());
    let description = sanitize_prose(section.description.trim());
    let discussion = render_paragraphs(&section.discussion, source);

    let mut out = String::new();
    out.push_str("---\n");
    out.push_str("fwmd: 1\n");
    out.push_str(&format!("record: {}\n", yaml_quote(&record_path)));
    out.push_str(&format!("guid: {guid}\n"));
    out.push_str(&format!("parent: {}\n", yaml_quote(&parent)));
    out.push_str(&format!("position: {}\n", section.position));
    out.push_str("---\n\n");
    write_field_block(&mut out, "title", &escape_leading_list_marker(&title));
    out.push('\n');
    write_field_block(&mut out, "description", &description);
    out.push('\n');
    write_field_block(&mut out, "discussion", &discussion);

    let sha256 = sha256_hex(out.as_bytes());
    ExportedDoc {
        kind: "guide".to_string(),
        guid,
        id,
        title,
        markdown: out,
        sha256,
    }
}

fn render_issue(issue: &IssueEntry, source: &ExportSource) -> ExportedDoc {
    let guid = safe_guid_token(&issue.guid);
    let num_part = if issue.raw_number.trim().is_empty() {
        guid.clone()
    } else {
        sanitize_prose(issue.raw_number.trim())
    };
    let id = format!("BI-{num_part}");
    let record_path = format!("/issues/{id}");
    let parent = issue
        .parent_guid
        .as_deref()
        .map(|p| sanitize_prose(&canonical_guid(p)))
        .unwrap_or_default();
    let title = sanitize_prose(issue.title.trim());
    let status = sanitize_prose(issue.status.trim()).to_ascii_lowercase();
    let description = render_paragraphs(&issue.description, source);
    let discussion = render_paragraphs(&issue.discussion, source);
    let further_questions = render_paragraphs(&issue.further_questions, source);

    let mut out = String::new();
    out.push_str("---\n");
    out.push_str("fwmd: 1\n");
    out.push_str(&format!("record: {}\n", yaml_quote(&record_path)));
    out.push_str(&format!("guid: {guid}\n"));
    out.push_str(&format!("number: {}\n", yaml_quote(&num_part)));
    out.push_str(&format!("status: {}\n", yaml_quote(&status)));
    out.push_str(&format!("parent: {}\n", yaml_quote(&parent)));
    if let Some(pos) = issue.position {
        out.push_str(&format!("position: {pos}\n"));
    }
    out.push_str("---\n\n");
    write_field_block(&mut out, "title", &escape_leading_list_marker(&title));
    out.push('\n');
    write_field_block(&mut out, "description", &description);
    out.push('\n');
    write_field_block(&mut out, "discussion", &discussion);
    out.push('\n');
    write_field_block(&mut out, "further_questions", &further_questions);
    if !issue.data.is_empty() {
        let mut data_lines = Vec::with_capacity(issue.data.len());
        for (k, v) in &issue.data {
            data_lines.push(format!("{}: {}", sanitize_prose(k), sanitize_prose(v)));
        }
        out.push('\n');
        write_field_block(&mut out, "data", &data_lines.join("\n"));
    }

    let sha256 = sha256_hex(out.as_bytes());
    ExportedDoc {
        kind: "issue".to_string(),
        guid,
        id,
        title,
        markdown: out,
        sha256,
    }
}

fn write_field_block(out: &mut String, name: &str, body: &str) {
    let fence = field_fence(body);
    out.push_str(&format!("{fence} {{field={name}}}\n"));
    if !body.is_empty() {
        out.push_str(body);
        if !body.ends_with('\n') {
            out.push('\n');
        }
    }
    out.push_str(&format!("{fence}\n"));
}

fn field_fence(body: &str) -> String {
    let mut max_colons = 2usize;
    for line in body.lines() {
        let trimmed = line.trim();
        if trimmed.len() >= 3 && trimmed.bytes().all(|b| b == b':') {
            max_colons = max_colons.max(trimmed.len());
        }
    }
    ":".repeat(max_colons + 1)
}

fn render_paragraphs(paragraphs: &[RichParagraph], source: &ExportSource) -> String {
    let mut blocks = Vec::new();
    let mut prev_is_list = false;
    for para in paragraphs {
        let content = render_runs(&para.runs, source);
        let style = para.style.trim();
        let (line, is_list) = match style {
            "Heading 1" => (format!("# {content}"), false),
            "Heading 2" => (format!("## {content}"), false),
            "Heading 3" => (format!("### {content}"), false),
            "Heading 4" => (format!("#### {content}"), false),
            "Heading 5" => (format!("##### {content}"), false),
            "Heading 6" => (format!("###### {content}"), false),
            "Bulleted List" => (format!("- {content}"), true),
            "Numbered List" => (format!("1. {content}"), true),
            _ => (content, false),
        };
        if !blocks.is_empty() && !(is_list && prev_is_list) {
            blocks.push(String::new());
        }
        blocks.push(line);
        prev_is_list = is_list;
    }
    blocks.join("\n")
}

fn render_runs(runs: &[RichRun], source: &ExportSource) -> String {
    let mut out = String::new();
    for run in runs {
        let text = sanitize_prose(&run.text);
        if text.is_empty() && run.silfw_link.is_none() {
            continue;
        }
        if let Some(ref link) = run.silfw_link {
            let target = safe_guid_token(&link.target_guid);
            let label = if text.is_empty() {
                target.as_str()
            } else {
                text.as_str()
            };
            let escaped_url = sanitize_url_attr(&link.raw_url);
            out.push_str(&format!(
                "[{label}](/objects/{target}){{url=\"{escaped_url}\"}}"
            ));
            continue;
        }
        let mut rendered = if run.named_style.as_deref() == Some("Code") {
            format!("`{text}`")
        } else if is_vernacular_run(run, source) {
            format!("[{text}]{{.v}}")
        } else if let Some(ref ws) = run.ws {
            if !ws.is_empty() && !ws.eq_ignore_ascii_case(&source.default_analysis_ws) {
                format!("[{text}]{{lang={}}}", escape_attr(ws))
            } else {
                text
            }
        } else {
            text
        };
        if run.bold {
            rendered = format!("**{rendered}**");
        }
        if run.italic {
            rendered = format!("*{rendered}*");
        }
        out.push_str(&rendered);
    }
    out
}

fn is_vernacular_run(run: &RichRun, source: &ExportSource) -> bool {
    let (Some(ref ws), Some(ref vern)) = (&run.ws, &source.default_vernacular_ws) else {
        return false;
    };
    !ws.is_empty()
        && ws.eq_ignore_ascii_case(vern)
        && !ws.eq_ignore_ascii_case(&source.default_analysis_ws)
}

fn sanitize_prose(raw: &str) -> String {
    raw.nfc()
        .filter(|c| !is_disallowed_control(*c))
        .collect::<String>()
        .replace("\r\n", "\n")
        .replace('\r', "\n")
}

fn is_disallowed_control(c: char) -> bool {
    matches!(c, '\0'..='\x08' | '\x0b' | '\x0c' | '\x0e'..='\x1f')
}

fn escape_attr(raw: &str) -> String {
    raw.replace('\\', "\\\\").replace('"', "\\\"")
}

fn sanitize_url_attr(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .filter(|c| !matches!(c, '\r' | '\n') && !is_disallowed_control(*c))
        .collect();
    escape_attr(&cleaned)
}

fn safe_guid_token(raw: &str) -> String {
    let g = canonical_guid(raw);
    if is_safe_guid(&g) {
        g
    } else {
        format!("invalid-{}", &sha256_hex(raw.as_bytes())[..16])
    }
}

fn escape_leading_list_marker(text: &str) -> String {
    let digit_end = text.bytes().take_while(|b| b.is_ascii_digit()).count();
    if digit_end > 0 && text[digit_end..].starts_with(". ") {
        format!("{}\\.{}", &text[..digit_end], &text[digit_end + 1..])
    } else {
        text.to_string()
    }
}

pub(crate) fn canonical_guid(raw: &str) -> String {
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

pub(crate) fn nfc(raw: &str) -> String {
    raw.nfc().collect()
}

/// Validates Guide and issue record `.fw.md` documents (distinct from interlinear text `.fw.md` documents) for line endings, control characters, YAML front matter, fenced field blocks, and object links.
pub fn validate_fwmd_document(markdown: &str) -> Vec<FwmdValidationError> {
    let mut errors = Vec::new();
    let push = |errors: &mut Vec<FwmdValidationError>, code: &str, line: usize, message: &str| {
        errors.push(FwmdValidationError {
            code: code.to_string(),
            line,
            message: message.to_string(),
        });
    };

    if markdown.contains('\r') {
        push(
            &mut errors,
            "non-lf-ending",
            1,
            "document must use LF line endings only",
        );
    }
    if !markdown.ends_with('\n') {
        let last = markdown.lines().count().max(1);
        push(
            &mut errors,
            "missing-trailing-newline",
            last,
            "document must end with a newline",
        );
    }
    for (idx, line) in markdown.lines().enumerate() {
        if line.chars().any(is_disallowed_control) {
            push(
                &mut errors,
                "control-char",
                idx + 1,
                "disallowed control character in output",
            );
        }
    }

    let Some(rest) = markdown.strip_prefix("---\n") else {
        push(
            &mut errors,
            "missing-front-matter",
            1,
            "document must start with '---' front matter",
        );
        return errors;
    };
    let Some((front, body)) = rest.split_once("\n---\n") else {
        push(
            &mut errors,
            "unclosed-front-matter",
            1,
            "front matter is missing closing '---'",
        );
        return errors;
    };
    validate_front_matter(front, &mut errors);

    let body_start_line = front.lines().count() + 3;
    validate_body(body, body_start_line, &mut errors);
    errors
}

fn validate_front_matter(front: &str, errors: &mut Vec<FwmdValidationError>) {
    let mut saw_fwmd = false;
    let mut saw_record = false;
    let mut saw_guid = false;
    for (idx, line) in front.lines().enumerate() {
        let line_no = idx + 2;
        if let Some(val) = line.strip_prefix("fwmd:") {
            if val.trim() != "1" {
                errors.push(FwmdValidationError {
                    code: "bad-fwmd-version".to_string(),
                    line: line_no,
                    message: format!("expected fwmd: 1, got {}", val.trim()),
                });
            }
            saw_fwmd = true;
        } else if let Some(val) = line.strip_prefix("record:") {
            let trimmed = val.trim().trim_matches('"');
            if !trimmed.is_empty() {
                saw_record = true;
            }
        } else if let Some(val) = line.strip_prefix("guid:") {
            let trimmed = val.trim().trim_matches('"');
            if is_safe_guid(trimmed) && trimmed == trimmed.to_ascii_lowercase() {
                saw_guid = true;
            } else {
                errors.push(FwmdValidationError {
                    code: "bad-guid".to_string(),
                    line: line_no,
                    message: format!("invalid canonical guid '{trimmed}'"),
                });
            }
        }
    }
    if !saw_fwmd {
        errors.push(FwmdValidationError {
            code: "missing-fwmd-version".to_string(),
            line: 1,
            message: "front matter must declare 'fwmd: 1'".to_string(),
        });
    }
    if !saw_record {
        errors.push(FwmdValidationError {
            code: "missing-record".to_string(),
            line: 1,
            message: "front matter must declare non-empty 'record'".to_string(),
        });
    }
    if !saw_guid {
        errors.push(FwmdValidationError {
            code: "missing-guid".to_string(),
            line: 1,
            message: "front matter must declare valid canonical 'guid'".to_string(),
        });
    }
}

fn validate_body(body: &str, start_line: usize, errors: &mut Vec<FwmdValidationError>) {
    let mut open_field: Option<(String, usize, usize)> = None;
    for (idx, line) in body.lines().enumerate() {
        let line_no = start_line + idx;
        if let Some((fence_len, after)) = parse_field_open(line) {
            if open_field.is_some() {
                errors.push(FwmdValidationError {
                    code: "nested-field".to_string(),
                    line: line_no,
                    message: "field blocks may not be nested".to_string(),
                });
                continue;
            }
            let Some(name) = after.strip_suffix('}') else {
                errors.push(FwmdValidationError {
                    code: "malformed-field-open".to_string(),
                    line: line_no,
                    message: "field fence must end with '}'".to_string(),
                });
                continue;
            };
            let valid_name = !name.is_empty()
                && name
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_');
            if !valid_name {
                errors.push(FwmdValidationError {
                    code: "bad-field-name".to_string(),
                    line: line_no,
                    message: format!("invalid field name '{name}'"),
                });
            }
            open_field = Some((name.to_string(), line_no, fence_len));
        } else if let Some(close_len) = colon_fence_len(line) {
            match open_field {
                Some((_, _, expected_len)) if close_len >= expected_len => {
                    open_field = None;
                }
                None => {
                    errors.push(FwmdValidationError {
                        code: "stray-field-close".to_string(),
                        line: line_no,
                        message: "closing ':::' without matching field block".to_string(),
                    });
                }
                Some(_) => {}
            }
        }
        validate_links_in_line(line, line_no, errors);
    }
    if let Some((name, opened_at, _)) = open_field {
        errors.push(FwmdValidationError {
            code: "unclosed-field".to_string(),
            line: opened_at,
            message: format!("field block '{name}' is not closed"),
        });
    }
}

fn parse_field_open(line: &str) -> Option<(usize, &str)> {
    let fence_len = line.bytes().take_while(|&b| b == b':').count();
    if fence_len < 3 {
        return None;
    }
    line[fence_len..]
        .strip_prefix(" {field=")
        .map(|rest| (fence_len, rest))
}

fn colon_fence_len(line: &str) -> Option<usize> {
    if line.len() >= 3 && line.bytes().all(|b| b == b':') {
        Some(line.len())
    } else {
        None
    }
}

fn validate_links_in_line(line: &str, line_no: usize, errors: &mut Vec<FwmdValidationError>) {
    let mut rest = line;
    while let Some(pos) = rest.find("](/objects/") {
        let after = &rest[pos + "](/objects/".len()..];
        let Some(end) = after.find(')') else {
            errors.push(FwmdValidationError {
                code: "unclosed-object-link".to_string(),
                line: line_no,
                message: "object link is missing closing ')'".to_string(),
            });
            return;
        };
        let target = &after[..end];
        if !is_safe_guid(target) {
            errors.push(FwmdValidationError {
                code: "bad-link-target".to_string(),
                line: line_no,
                message: format!("invalid object link target '{target}'"),
            });
        }
        let tail = &after[end + 1..];
        if let Some(url_tail) = tail.strip_prefix("{url=\"") {
            let Some((url, consumed)) = parse_quoted_url_attr(url_tail) else {
                errors.push(FwmdValidationError {
                    code: "unclosed-url-attr".to_string(),
                    line: line_no,
                    message: "url attribute is missing closing '\"}}'".to_string(),
                });
                return;
            };
            if url
                .as_bytes()
                .get(..8)
                .is_some_and(|b| b.eq_ignore_ascii_case(b"silfw://"))
            {
                let decoded =
                    percent_decode_simple(url.split_once('?').map(|(_, q)| q).unwrap_or(""));
                let has_guid = decoded
                    .split('&')
                    .filter_map(|p| p.split_once('='))
                    .any(|(k, v)| k.eq_ignore_ascii_case("guid") && !v.trim().is_empty());
                if !has_guid {
                    errors.push(FwmdValidationError {
                        code: "silfw-missing-guid".to_string(),
                        line: line_no,
                        message: "silfw:// link attribute is missing a guid parameter".to_string(),
                    });
                }
            }
            rest = &url_tail[consumed..];
        } else {
            rest = tail;
        }
    }
}

fn parse_quoted_url_attr(raw: &str) -> Option<(String, usize)> {
    let mut unescaped = String::new();
    let mut chars = raw.char_indices();
    while let Some((idx, ch)) = chars.next() {
        match ch {
            '\\' => {
                let (_, next_ch) = chars.next()?;
                unescaped.push(next_ch);
            }
            '"' => {
                let after_quote = idx + ch.len_utf8();
                if raw[after_quote..].starts_with('}') {
                    return Some((unescaped, after_quote + 1));
                }
                return None;
            }
            c => unescaped.push(c),
        }
    }
    None
}

pub(crate) fn percent_decode_simple(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hi = (bytes[i + 1] as char).to_digit(16);
            let lo = (bytes[i + 2] as char).to_digit(16);
            if let (Some(h), Some(l)) = (hi, lo) {
                out.push(((h << 4) | l) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_source() -> ExportSource {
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
        known_objects.insert(
            "30000000-0000-4000-8000-000000000010".to_string(),
            "RnGenericRec".to_string(),
        );
        known_objects.insert(
            "30000000-0000-4000-8000-000000000012".to_string(),
            "RnGenericRec".to_string(),
        );

        let mut data = BTreeMap::new();
        data.insert("by".to_string(), "alice".to_string());
        data.insert("labels".to_string(), "verb".to_string());

        ExportSource {
            project_name: Some("swh".to_string()),
            default_analysis_ws: "en".to_string(),
            default_vernacular_ws: Some("swh".to_string()),
            known_objects,
            guide_records: vec![
                GuideSection {
                    guid: "10000000-0000-4000-8000-000000000011".to_string(),
                    abbreviation: "GDR-2".to_string(),
                    title: "Digraphs".to_string(),
                    description: String::new(),
                    parent_guid: Some("10000000-0000-4000-8000-000000000010".to_string()),
                    position: 2,
                    discussion: vec![RichParagraph {
                        style: "Bulleted List".to_string(),
                        default_ws: None,
                        runs: vec![RichRun {
                            text: "chakula".to_string(),
                            ws: Some("swh".to_string()),
                            bold: false,
                            italic: false,
                            named_style: None,
                            silfw_link: None,
                        }],
                    }],
                },
                GuideSection {
                    guid: "10000000-0000-4000-8000-000000000010".to_string(),
                    abbreviation: "GDR-1".to_string(),
                    title: "1. Orthography".to_string(),
                    description: "Alphabet notes".to_string(),
                    parent_guid: None,
                    position: 1,
                    discussion: vec![
                        RichParagraph {
                            style: "Heading 2".to_string(),
                            default_ws: None,
                            runs: vec![RichRun {
                                text: "Links".to_string(),
                                ws: Some("en".to_string()),
                                bold: false,
                                italic: false,
                                named_style: None,
                                silfw_link: None,
                            }],
                        },
                        RichParagraph {
                            style: "Normal".to_string(),
                            default_ws: None,
                            runs: vec![
                                RichRun {
                                    text: "See ".to_string(),
                                    ws: Some("en".to_string()),
                                    bold: false,
                                    italic: false,
                                    named_style: None,
                                    silfw_link: None,
                                },
                                RichRun {
                                    text: "Verb".to_string(),
                                    ws: Some("en".to_string()),
                                    bold: false,
                                    italic: false,
                                    named_style: None,
                                    silfw_link: Some(SilfwRef {
                                        raw_url: "silfw://localhost/link?database%3dswh%26tool%3dlexiconEdit%26guid%3d00000000-0000-4000-8000-000000000003%26tag%3d".to_string(),
                                        target_guid: "00000000-0000-4000-8000-000000000003".to_string(),
                                        tool: Some("lexiconEdit".to_string()),
                                        database: Some("swh".to_string()),
                                    }),
                                },
                                RichRun {
                                    text: " and ".to_string(),
                                    ws: Some("en".to_string()),
                                    bold: false,
                                    italic: false,
                                    named_style: None,
                                    silfw_link: None,
                                },
                                RichRun {
                                    text: "Missing".to_string(),
                                    ws: Some("en".to_string()),
                                    bold: false,
                                    italic: false,
                                    named_style: None,
                                    silfw_link: Some(SilfwRef {
                                        raw_url: "silfw://localhost/link?database=swh&guid=99999999-9999-4000-8000-999999999999".to_string(),
                                        target_guid: "99999999-9999-4000-8000-999999999999".to_string(),
                                        tool: None,
                                        database: Some("swh".to_string()),
                                    }),
                                },
                            ],
                        },
                    ],
                },
            ],
            open_issues: vec![
                IssueEntry {
                    guid: "30000000-0000-4000-8000-000000000012".to_string(),
                    number: Some(3),
                    raw_number: "3".to_string(),
                    title: "Child task".to_string(),
                    status: "open".to_string(),
                    parent_guid: Some("30000000-0000-4000-8000-000000000010".to_string()),
                    raw_parent: Some("30000000000040008000000000000010".to_string()),
                    position: Some(20),
                    data: BTreeMap::new(),
                    description: Vec::new(),
                    discussion: Vec::new(),
                    further_questions: Vec::new(),
                },
                IssueEntry {
                    guid: "30000000-0000-4000-8000-000000000010".to_string(),
                    number: Some(1),
                    raw_number: "1".to_string(),
                    title: "Verb epic".to_string(),
                    status: "open".to_string(),
                    parent_guid: None,
                    raw_parent: Some("88888888-8888-4000-8000-888888888888".to_string()),
                    position: Some(10),
                    data,
                    description: vec![RichParagraph {
                        style: "Normal".to_string(),
                        default_ws: None,
                        runs: vec![RichRun {
                            text: "CV-".to_string(),
                            ws: Some("en".to_string()),
                            bold: true,
                            italic: false,
                            named_style: Some("Code".to_string()),
                            silfw_link: None,
                        }],
                    }],
                    discussion: Vec::new(),
                    further_questions: Vec::new(),
                },
            ],
        }
    }

    #[test]
    fn exports_valid_deterministic_fwmd_and_bidirectional_links() {
        let src = sample_source();
        let first = export_project(&src);

        let mut reordered = src.clone();
        reordered.guide_records.reverse();
        reordered.open_issues.reverse();
        let second = export_project(&reordered);

        assert_eq!(first, second);
        assert_eq!(first.guide.len(), 2);
        assert_eq!(first.guide[0].id, "GDR-1");
        assert!(first.guide[0].markdown.contains("1\\. Orthography"));
        assert!(first.guide[1].markdown.contains("- [chakula]{.v}"));
        assert_eq!(first.issues.len(), 2);
        assert_eq!(first.issues[0].id, "BI-1");
        assert!(first.issues[0].markdown.contains("by: alice"));
        assert!(first.issues[0].markdown.contains("**`CV-`**"));

        for doc in first.guide.iter().chain(first.issues.iter()) {
            let errs = validate_fwmd_document(&doc.markdown);
            assert!(errs.is_empty(), "{} failed validation: {errs:?}", doc.id);
        }

        // Authored links include both resolved and dangling silfw:// targets.
        let from_g1 = links_from(&first.links, "10000000-0000-4000-8000-000000000010");
        assert_eq!(from_g1.len(), 2);
        assert!(from_g1.iter().all(|l| l.origin == LinkOrigin::Authored));
        assert!(from_g1
            .iter()
            .any(|l| l.resolved && l.to == "00000000-0000-4000-8000-000000000003"));
        assert!(from_g1
            .iter()
            .any(|l| !l.resolved && l.to == "99999999-9999-4000-8000-999999999999"));

        // Derived parent links support reverse lookup.
        let to_g1 = links_to(&first.links, "10000000-0000-4000-8000-000000000010");
        assert_eq!(to_g1.len(), 1);
        assert_eq!(to_g1[0].origin, LinkOrigin::Derived);
        assert_eq!(to_g1[0].kind, "guide-parent");
        assert_eq!(to_g1[0].from, "10000000-0000-4000-8000-000000000011");

        // Dangling links are kept in links and mirrored in dangling_links.
        assert_eq!(first.dangling_links.len(), 2);
        assert!(first
            .dangling_links
            .iter()
            .any(|d| d.kind == "silfw" && d.origin == LinkOrigin::Authored));
        assert!(first
            .dangling_links
            .iter()
            .any(|d| d.kind == "issue-parent" && d.origin == LinkOrigin::Derived));
    }

    #[test]
    fn validator_reports_structural_errors() {
        let bad = "---\r\nrecord: \"/lists/GDR/GDR-1\"\nguid: BAD GUID\n---\n\n::: {field=title}\nHi\n[x](/objects/bad){url=\"silfw://localhost/link?database=swh\"}\n";
        let errs = validate_fwmd_document(bad);
        let codes: Vec<&str> = errs.iter().map(|e| e.code.as_str()).collect();
        assert!(codes.contains(&"non-lf-ending"));
        assert!(!codes.contains(&"missing-trailing-newline"));
        assert!(codes.contains(&"missing-front-matter"));

        let bad_body = "---\nfwmd: 1\nrecord: \"/lists/GDR/GDR-1\"\nguid: 10000000-0000-4000-8000-000000000010\n---\n\n::: {field=title}\n[x](/objects/00000000-0000-4000-8000-000000000001){url=\"silfw://localhost/link?database=swh\"}\n";
        let body_errs = validate_fwmd_document(bad_body);
        let body_codes: Vec<&str> = body_errs.iter().map(|e| e.code.as_str()).collect();
        assert!(body_codes.contains(&"unclosed-field"));
        assert!(body_codes.contains(&"silfw-missing-guid"));
    }

    #[test]
    fn non_issue_raw_parent_is_kept_and_reported_dangling() {
        let mut known_objects = BTreeMap::new();
        known_objects.insert(
            "00000000-0000-4000-8000-000000000003".to_string(),
            "PartOfSpeech".to_string(),
        );
        known_objects.insert(
            "30000000-0000-4000-8000-000000000010".to_string(),
            "RnGenericRec".to_string(),
        );
        let src = ExportSource {
            project_name: Some("swh".to_string()),
            default_analysis_ws: "en".to_string(),
            default_vernacular_ws: None,
            known_objects,
            guide_records: Vec::new(),
            open_issues: vec![IssueEntry {
                guid: "30000000-0000-4000-8000-000000000010".to_string(),
                number: Some(1),
                raw_number: "1".to_string(),
                title: "Bad parent class".to_string(),
                status: "open".to_string(),
                parent_guid: None,
                raw_parent: Some("00000000-0000-4000-8000-000000000003".to_string()),
                position: Some(1),
                data: BTreeMap::new(),
                description: Vec::new(),
                discussion: Vec::new(),
                further_questions: Vec::new(),
            }],
        };
        let exported = export_project(&src);
        assert!(exported.links.iter().any(|l| {
            l.kind == "issue-parent"
                && !l.resolved
                && l.to == "00000000-0000-4000-8000-000000000003"
                && l.target_class.as_deref() == Some("PartOfSpeech")
        }));
        assert!(exported.dangling_links.iter().any(|d| {
            d.kind == "issue-parent" && d.to == "00000000-0000-4000-8000-000000000003"
        }));
    }

    #[test]
    fn export_sanitizes_inputs_fences_colons_and_handles_escaped_url_quotes() {
        let mut data = BTreeMap::new();
        data.insert("k\x07ey".to_string(), "val\r\nue\x00".to_string());
        let src = ExportSource {
            project_name: Some("swh".to_string()),
            default_analysis_ws: "en".to_string(),
            default_vernacular_ws: None,
            known_objects: BTreeMap::new(),
            guide_records: vec![GuideSection {
                guid: "../bad guid!".to_string(),
                abbreviation: "GDR-1".to_string(),
                title: "Line\r\nTitle\x00".to_string(),
                description: "Desc\r\n:::\nBody\x07".to_string(),
                parent_guid: None,
                position: 1,
                discussion: vec![RichParagraph {
                    style: "Normal".to_string(),
                    default_ws: None,
                    runs: vec![
                        RichRun {
                            text: ":::\n::::\n".to_string(),
                            ws: Some("en".to_string()),
                            bold: false,
                            italic: false,
                            named_style: None,
                            silfw_link: None,
                        },
                        RichRun {
                            text: "Escaped".to_string(),
                            ws: Some("en".to_string()),
                            bold: false,
                            italic: false,
                            named_style: None,
                            silfw_link: Some(SilfwRef {
                                raw_url: "silfw://localhost/link?tag=\"}\r\n&guid=00000000-0000-4000-8000-000000000003\x07".to_string(),
                                target_guid: "00000000-0000-4000-8000-000000000003".to_string(),
                                tool: None,
                                database: None,
                            }),
                        },
                    ],
                }],
            }],
            open_issues: vec![IssueEntry {
                guid: "30000000-0000-4000-8000-000000000010".to_string(),
                number: Some(1),
                raw_number: "1".to_string(),
                title: "Issue\r\n\x08Title".to_string(),
                status: "open".to_string(),
                parent_guid: None,
                raw_parent: None,
                position: Some(1),
                data,
                description: Vec::new(),
                discussion: Vec::new(),
                further_questions: Vec::new(),
            }],
        };
        let exported = export_project(&src);
        assert!(exported.guide[0]
            .markdown
            .contains("::::: {field=discussion}"));
        assert!(exported.guide[0].markdown.contains("tag=\\\"}"));
        for doc in exported.guide.iter().chain(exported.issues.iter()) {
            let errs = validate_fwmd_document(&doc.markdown);
            assert!(errs.is_empty(), "{} failed validation: {errs:?}", doc.id);
        }

        let missing_guid_escaped = "---\nfwmd: 1\nrecord: \"/lists/GDR/GDR-1\"\nguid: 10000000-0000-4000-8000-000000000010\n---\n\n::: {field=discussion}\n[x](/objects/00000000-0000-4000-8000-000000000001){url=\"silfw://localhost/link?tag=\\\"}\"}\n:::\n";
        let errs = validate_fwmd_document(missing_guid_escaped);
        assert!(errs.iter().any(|e| e.code == "silfw-missing-guid"));
    }
}

#[cfg(test)]
#[path = "export_tests.rs"]
mod export_tests;
