//! The transcript runner: one script replayed against any adapter (format in `transcripts/README.md`).

use serde_json::Value;

/// What a transcript needs of an adapter.
pub trait Adapter {
    /// The `ready` line the adapter started with.
    fn ready(&mut self) -> String;
    /// Sends one request line and returns the next line the adapter wrote.
    fn send(&mut self, line: &str) -> String;
    /// Whether the adapter can change the supplied lexicon; a transcript tagged `# requires: lexicon-calls` is skipped when it cannot.
    fn has_lexicon(&self) -> bool {
        false
    }
    /// Runs one lexicon call (`add`, `remove`) with a JSON request and returns the `{"ok":..}` envelope the adapter's lexicon surface answers with.
    fn lexicon(&mut self, _call: &str, _request: &str) -> String {
        unreachable!("a transcript reaches `lexicon` only when `has_lexicon` is true")
    }
}

/// The project a transcript names in its header, `# project: <path from the pg-service crate>`; `None` is the default grammar.
pub fn project_of(text: &str) -> Option<&str> {
    text.lines()
        .map_while(|line| {
            let line = line.trim();
            (line.is_empty() || line.starts_with('#')).then_some(line)
        })
        .find_map(|line| line.strip_prefix("# project:"))
        .map(str::trim)
}

/// The packs a transcript names in its header, one `# dictionary: <language>=<prefix>` per pack, the prefix relative to the `pg-service` crate (`<prefix>.aff`, `.dic` and `.pgdict.json`).
pub fn dictionaries_of(text: &str) -> Vec<(String, String)> {
    text.lines()
        .map_while(|line| {
            let line = line.trim();
            (line.is_empty() || line.starts_with('#')).then_some(line)
        })
        .filter_map(|line| line.strip_prefix("# dictionary:"))
        .filter_map(|spec| spec.trim().split_once('='))
        .map(|(language, prefix)| (language.to_string(), prefix.to_string()))
        .collect()
}

/// The marks documents a transcript names in its header, one `# marks: <language>=<path>` per document, the path relative to the `pg-service` crate. An adapter that cannot hold marks skips the transcript.
pub fn marks_of(text: &str) -> Vec<(String, String)> {
    text.lines()
        .map_while(|line| {
            let line = line.trim();
            (line.is_empty() || line.starts_with('#')).then_some(line)
        })
        .filter_map(|line| line.strip_prefix("# marks:"))
        .filter_map(|spec| spec.trim().split_once('='))
        .map(|(language, path)| (language.to_string(), path.to_string()))
        .collect()
}

/// What `# requires:` may name: the serve ops (`screen` only in a build that has it) and `lexicon-calls`. A typo would otherwise skip its block silently.
const KNOWN_TAGS: &[&str] = &[
    "parse",
    "generate",
    "inventory",
    "match",
    "effects",
    "segment",
    "check",
    "suggest",
    "stems",
    "lexicon",
    "cancel",
    "screen",
    "keyboardCostTable",
    "lexicon-calls",
    "spellingMarks",
];

/// Replays `text` against `adapter`. `Err` names the file line and both sides of the first mismatch.
pub fn run_transcript(adapter: &mut dyn Adapter, name: &str, text: &str) -> Result<(), String> {
    let ready_line = adapter.ready();
    let ready: Value = serde_json::from_str(&ready_line)
        .map_err(|e| format!("{name}: ready is not JSON ({e}): {ready_line}"))?;
    let capabilities: Vec<&str> = ready["capabilities"]
        .as_array()
        .map(|list| list.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let mut skipping = false;
    let mut sent_any = false;
    let mut last: Option<Value> = None;
    for (index, raw) in text.lines().enumerate() {
        let at = format!("{name}:{}", index + 1);
        let line = raw.trim();
        if let Some(tag) = line.strip_prefix("# requires:") {
            let tag = tag.trim();
            let (wanted, name) = match tag.strip_prefix('!') {
                Some(absent) => (false, absent.trim()),
                None => (true, tag),
            };
            if !KNOWN_TAGS.contains(&name) {
                return Err(format!(
                    "{at}: `# requires: {tag}` names no capability; one of {KNOWN_TAGS:?}"
                ));
            }
            let present = if name == "lexicon-calls" {
                adapter.has_lexicon()
            } else {
                capabilities.contains(&name)
            };
            skipping = present != wanted;
            continue;
        }
        if line == "# end" {
            skipping = false;
            continue;
        }
        if line.is_empty() || line.starts_with('#') || skipping {
            continue;
        }
        if let Some(call) = line.strip_prefix('@') {
            let (name, request) = call
                .trim()
                .split_once(' ')
                .ok_or_else(|| format!("{at}: `@<call> <json>`"))?;
            sent_any = true;
            let mut request = request.trim().to_string();
            if request.contains("$signature") {
                let signature = first_signature(adapter);
                request = request.replace("$signature", &signature);
            }
            let answer = adapter.lexicon(name, &request);
            last = Some(
                serde_json::from_str(&answer)
                    .map_err(|e| format!("{at}: answer is not JSON ({e}): {answer}"))?,
            );
        } else if let Some(request) = line.strip_prefix('>') {
            sent_any = true;
            let answer = adapter.send(&expand_repeats(request.trim()));
            last = Some(
                serde_json::from_str(&answer)
                    .map_err(|e| format!("{at}: answer is not JSON ({e}): {answer}"))?,
            );
        } else if let Some(expected) = line.strip_prefix('<') {
            let expected: Value = serde_json::from_str(expected.trim())
                .map_err(|e| format!("{at}: expected value is not JSON ({e})"))?;
            let actual = if sent_any {
                last.take()
                    .ok_or_else(|| format!("{at}: a `<` line with no request before it"))?
            } else {
                ready.clone()
            };
            if let Some(difference) = first_difference(&expected, &actual, "$") {
                return Err(format!(
                    "{at}: {difference}\n  expected: {expected}\n  actual:   {actual}"
                ));
            }
        } else {
            return Err(format!(
                "{at}: a transcript line starts with `>`, `<`, `@` or `#`"
            ));
        }
    }
    Ok(())
}

/// Replaces each `"$repeat(<text>,<n>)"` in a request with a JSON string of `<text>` written `<n>` times, so a transcript can send a word too long to keep in the file.
fn expand_repeats(request: &str) -> String {
    let mut out = String::new();
    let mut rest = request;
    while let Some(start) = rest.find("\"$repeat(") {
        out.push_str(&rest[..start]);
        let call = &rest[start + "\"$repeat(".len()..];
        let end = call.find(")\"").expect("a $repeat( closes with )\"");
        let (text, count) = call[..end]
            .rsplit_once(',')
            .expect("$repeat(<text>,<n>) has two parts");
        out.push('"');
        out.push_str(&text.repeat(count.trim().parse().expect("the $repeat count is a number")));
        out.push('"');
        rest = &call[end + 2..];
    }
    out.push_str(rest);
    out
}

fn first_difference(expected: &Value, actual: &Value, path: &str) -> Option<String> {
    if expected == "$any" {
        return None;
    }
    // A string that must be present and non-empty: an identity or hash whose value changes between runs.
    if expected == "$str" {
        return match actual {
            Value::String(text) if !text.is_empty() => None,
            _ => Some(format!("{path} is not a non-empty string")),
        };
    }
    match (expected, actual) {
        (Value::Object(e), Value::Object(a)) => {
            for (key, want) in e {
                match a.get(key) {
                    Some(got) => {
                        if let Some(d) = first_difference(want, got, &format!("{path}.{key}")) {
                            return Some(d);
                        }
                    }
                    None if want == "$any" => {}
                    None => return Some(format!("{path}.{key} is missing")),
                }
            }
            a.keys()
                .find(|key| !e.contains_key(*key))
                .map(|key| format!("{path}.{key} is not expected"))
        }
        (Value::Array(e), Value::Array(a)) if e.len() == a.len() => e
            .iter()
            .zip(a)
            .enumerate()
            .find_map(|(i, (want, got))| first_difference(want, got, &format!("{path}[{i}]"))),
        _ if expected == actual => None,
        _ => Some(format!("{path} differs")),
    }
}

/// The first class signature the adapter's lexicon offers, so a transcript need not hard-code a digest.
fn first_signature(adapter: &mut dyn Adapter) -> String {
    fn find(value: &Value) -> Option<String> {
        match value {
            Value::Object(map) => map
                .get("signatures")
                .and_then(|list| list.get(0))
                .and_then(|first| first.get("id"))
                .and_then(Value::as_str)
                .map(str::to_string)
                .or_else(|| map.values().find_map(find)),
            _ => None,
        }
    }
    let answer = adapter.lexicon("lexicon.catalog", "{}");
    let parsed: Value = serde_json::from_str(&answer).expect("the catalog answer is JSON");
    find(&parsed).unwrap_or_else(|| panic!("no signature in {answer}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fake;

    impl Adapter for Fake {
        fn ready(&mut self) -> String {
            r#"{"capabilities":["check"]}"#.to_string()
        }
        fn send(&mut self, _line: &str) -> String {
            unreachable!("these transcripts send nothing")
        }
    }

    fn replay(text: &str) -> Result<(), String> {
        run_transcript(&mut Fake, "t", text)
    }

    #[test]
    fn requires_tags_must_name_a_capability() {
        assert!(replay("# requires: check\n# end\n").is_ok());
        assert!(replay("# requires: !screen\n# end\n").is_ok());
        for bad in [
            "# requires: chek",
            "# requires: !chek",
            "# requires: !",
            "# requires:",
        ] {
            let failure = replay(&format!("{bad}\n# end\n")).expect_err(bad);
            assert!(failure.contains("names no capability"), "{bad}: {failure}");
        }
    }
}
