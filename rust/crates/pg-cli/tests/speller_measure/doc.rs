use std::path::Path;

use serde::Deserialize;
use serde_json::{json, Value};
use unicode_normalization::UnicodeNormalization;

/// Max raw UTF-8 text per `documentStats` request so serialized lines stay well under `serve`'s 1 MiB line cap.
pub(super) const DOC_CHUNK_BYTES: usize = 512 * 1024;
/// Longest `documentId` accepted by `documentStats`.
pub(super) const MAX_DOC_ID_BYTES: usize = 256;

/// One document context and its held-out target words from `SPELLER_MEASURE_DOC_JSONL`.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct DocEntry {
    pub(super) doc_id: String,
    pub(super) text: String,
    pub(super) targets: Vec<String>,
    #[serde(default)]
    pub(super) slice: Option<String>,
}

/// Parses a `SPELLER_MEASURE_DOC_JSONL` payload, skipping blank lines and entries whose `targets` list is empty.
pub(super) fn parse_doc_jsonl(content: &str) -> Result<Vec<DocEntry>, String> {
    let mut out = Vec::new();
    for (idx, line) in content.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut entry: DocEntry = serde_json::from_str(trimmed)
            .map_err(|e| format!("doc JSONL line {}: {e}", idx + 1))?;
        if entry.doc_id.is_empty() {
            return Err(format!(
                "doc JSONL line {}: \"docId\" must not be empty",
                idx + 1
            ));
        }
        if entry.doc_id.len() > MAX_DOC_ID_BYTES {
            return Err(format!(
                "doc JSONL line {}: \"docId\" is {} bytes; max is {MAX_DOC_ID_BYTES}",
                idx + 1,
                entry.doc_id.len()
            ));
        }
        entry.slice = entry
            .slice
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        entry.targets = entry
            .targets
            .into_iter()
            .map(|t| t.nfc().collect::<String>())
            .filter(|t| !t.is_empty())
            .collect();
        if entry.targets.is_empty() {
            continue;
        }
        out.push(entry);
    }
    Ok(out)
}

/// Reads and parses a `SPELLER_MEASURE_DOC_JSONL` file from disk.
pub(super) fn read_doc_jsonl(path: &Path) -> Result<Vec<DocEntry>, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("read doc JSONL {}: {e}", path.display()))?;
    parse_doc_jsonl(&text).map_err(|e| format!("{}: {e}", path.display()))
}

/// Splits `text` on whitespace boundaries into chunks of at most `max_bytes` UTF-8 bytes so words are never cut in half.
pub(super) fn split_doc_chunks(text: &str, max_bytes: usize) -> Vec<&str> {
    assert!(max_bytes > 0, "max_bytes must be positive");
    if text.len() <= max_bytes {
        return vec![text];
    }
    let mut chunks = Vec::new();
    let mut start = 0;
    while start < text.len() {
        let remaining = text.len() - start;
        if remaining <= max_bytes {
            chunks.push(&text[start..]);
            break;
        }
        let mut limit = start + max_bytes;
        while !text.is_char_boundary(limit) {
            limit -= 1;
        }
        let window = &text[start..limit];
        let split_at = window
            .char_indices()
            .rev()
            .find(|(_, c)| c.is_whitespace())
            .map(|(pos, c)| start + pos + c.len_utf8())
            .filter(|&end| end > start)
            .unwrap_or(limit);
        let split_at = if split_at == start {
            start + text[start..].chars().next().map_or(0, char::len_utf8)
        } else {
            split_at
        };
        chunks.push(&text[start..split_at]);
        start = split_at;
    }
    chunks
}

/// Builds the `documentStats` `replace` (plus `edits` chunks when over `DOC_CHUNK_BYTES`) requests to open `doc_id`.
pub(super) fn doc_open_requests(doc_id: &str, text: &str) -> Vec<Value> {
    let chunks = split_doc_chunks(text, DOC_CHUNK_BYTES);
    let last = chunks.len() - 1;
    chunks
        .into_iter()
        .enumerate()
        .map(|(idx, chunk)| {
            let mut req = if idx == 0 {
                json!({
                    "op": "documentStats",
                    "documentId": doc_id,
                    "replace": chunk,
                })
            } else {
                json!({
                    "op": "documentStats",
                    "documentId": doc_id,
                    "edits": [{"removed": "", "added": chunk}],
                })
            };
            if idx < last {
                req["maxChecks"] = json!(0);
            }
            req
        })
        .collect()
}

/// Builds one `documentStats` step request (`edits: []`) to advance pending word checks.
pub(super) fn doc_step_request(doc_id: &str) -> Value {
    json!({
        "op": "documentStats",
        "documentId": doc_id,
        "edits": [],
    })
}

/// Builds the `documentStats` close request (`close: true`) freeing `doc_id`.
pub(super) fn doc_close_request(doc_id: &str) -> Value {
    json!({
        "op": "documentStats",
        "documentId": doc_id,
        "close": true,
    })
}

fn check_doc_reply(doc_id: &str, phase: &str, resp: &Value) -> Result<(), String> {
    if resp["type"] == "error" {
        return Err(format!(
            "documentStats {phase} for {doc_id:?} failed (code={}, reason={}, message={})",
            resp["code"], resp["reason"], resp["message"]
        ));
    }
    Ok(())
}

/// Opens `doc_id` with `text` and steps `edits: []` until `coverage.state == "complete"`, failing on any error, cap, or stall.
pub(super) fn drive_document_stats<F>(doc_id: &str, text: &str, mut send: F) -> Result<(), String>
where
    F: FnMut(Value) -> Value,
{
    let mut last_resp = Value::Null;
    for req in doc_open_requests(doc_id, text) {
        let resp = send(req);
        check_doc_reply(doc_id, "open", &resp)?;
        if resp["open"] != true {
            return Err(format!(
                "documentStats open for {doc_id:?} returned open={} (expected true)",
                resp["open"]
            ));
        }
        last_resp = resp;
    }
    while last_resp["coverage"]["state"] != "complete" {
        let cov = &last_resp["coverage"];
        if cov["state"] != "partial" {
            return Err(format!(
                "documentStats for {doc_id:?} returned unexpected coverage: {cov}"
            ));
        }
        if cov["reason"] == "cap" {
            return Err(format!(
                "documentStats for {doc_id:?} hit byte cap ({}/{} bytes); raise --document-stats-max-bytes",
                last_resp["usedBytes"], last_resp["limits"]["maxBytes"]
            ));
        }
        let prev_rem =
            cov["pendingTypes"].as_u64().unwrap_or(0) + cov["uncountedTypes"].as_u64().unwrap_or(0);
        let prev_checked = cov["checkedTypes"].as_u64().unwrap_or(0);
        let resp = send(doc_step_request(doc_id));
        check_doc_reply(doc_id, "step", &resp)?;
        if resp["open"] != true {
            return Err(format!(
                "documentStats step for {doc_id:?} returned open={} (expected true)",
                resp["open"]
            ));
        }
        let next_cov = &resp["coverage"];
        if next_cov["state"] != "complete" {
            let next_rem = next_cov["pendingTypes"].as_u64().unwrap_or(0)
                + next_cov["uncountedTypes"].as_u64().unwrap_or(0);
            let next_checked = next_cov["checkedTypes"].as_u64().unwrap_or(0);
            if next_rem >= prev_rem && next_checked <= prev_checked {
                return Err(format!(
                    "documentStats step for {doc_id:?} made no progress: {next_cov}"
                ));
            }
        }
        last_resp = resp;
    }
    Ok(())
}

/// Closes `doc_id` and verifies the server freed it (`open == false`).
pub(super) fn close_document_stats<F>(doc_id: &str, mut send: F) -> Result<(), String>
where
    F: FnMut(Value) -> Value,
{
    let resp = send(doc_close_request(doc_id));
    check_doc_reply(doc_id, "close", &resp)?;
    if resp["open"] != false {
        return Err(format!(
            "documentStats close for {doc_id:?} returned open={} (expected false)",
            resp["open"]
        ));
    }
    Ok(())
}
