//! A parse's readings as the wire writes them: `batch --analyses` rows and the service's `analyses` share this code.

use pg_analyzer::rewrite::lowercase_for_locale;
use pg_grammar::model::Grammar;
use pg_parse::morpher::options::ReadingReports;
use pg_parse::morpher::{ParseSpans, SegmentSpan, SpanReason, StepRule};
use pg_parse::{
    project_parse_analysis, project_parse_analysis_with_occurrences, ParseAnalysis,
    ParseMorphOccurrence, ParseOutcome,
};
use serde::Serialize;
use serde_json::{json, Value};
use unicode_normalization::char::canonical_combining_class;
use unicode_normalization::UnicodeNormalization;

/// One reading; optional reports are present only when asked for, and the flattened `morphs` keep their own key order.
#[derive(Serialize)]
pub struct ReadingRow {
    #[serde(flatten)]
    pub analysis: ParseAnalysis,
    #[serde(rename = "morphSpans", skip_serializing_if = "Option::is_none")]
    pub morph_spans: Option<Value>,
    #[serde(rename = "rulesFired", skip_serializing_if = "Option::is_none")]
    pub rules_fired: Option<Value>,
    #[serde(rename = "morphOccurrences", skip_serializing_if = "Option::is_none")]
    pub morph_occurrences: Option<Vec<ParseMorphOccurrence>>,
    /// The listed entry this compound reading only splits into parts ([`pg_parse::listed_entry_splits`]).
    #[serde(rename = "splitOfListedEntry", skip_serializing_if = "Option::is_none")]
    pub split_of_listed_entry: Option<String>,
}

/// The readings of a finished parse and the reasons the rest could not be projected. `morph_spans` adds each reading's
/// spans from `reports`, which the parse must have been asked for.
pub fn project_readings(
    word: &str,
    outcome: &ParseOutcome,
    grammar: &Grammar,
    reports: &ReadingReports,
    morph_spans: bool,
) -> (Vec<ReadingRow>, Vec<String>) {
    project_readings_with_occurrences(word, outcome, grammar, reports, morph_spans, false)
}

/// Same as [`project_readings`], optionally attaching surface-ordered `morphOccurrences` to each reading.
pub fn project_readings_with_occurrences(
    word: &str,
    outcome: &ParseOutcome,
    grammar: &Grammar,
    reports: &ReadingReports,
    morph_spans: bool,
    morph_occurrences: bool,
) -> (Vec<ReadingRow>, Vec<String>) {
    project_structured_readings(
        word,
        outcome.invalid_shape,
        &outcome.structured,
        grammar,
        reports,
        morph_spans,
        morph_occurrences,
    )
}

/// Projects readings from already-extracted analysis fields (used for both fresh parses and cached verdicts).
pub(crate) fn project_structured_readings(
    word: &str,
    invalid_shape: bool,
    structured: &[pg_parse::WordAnalysis],
    grammar: &Grammar,
    reports: &ReadingReports,
    morph_spans: bool,
    morph_occurrences: bool,
) -> (Vec<ReadingRow>, Vec<String>) {
    let (analyses, unavailable, _) = project_structured_readings_indexed(
        word,
        invalid_shape,
        structured,
        grammar,
        reports,
        morph_spans,
        morph_occurrences,
    );
    (analyses, unavailable)
}

/// Same as [`project_structured_readings`], also returning each kept row's source index in `structured`.
pub(crate) fn project_structured_readings_indexed(
    word: &str,
    invalid_shape: bool,
    structured: &[pg_parse::WordAnalysis],
    grammar: &Grammar,
    reports: &ReadingReports,
    morph_spans: bool,
    morph_occurrences: bool,
) -> (Vec<ReadingRow>, Vec<String>, Vec<usize>) {
    if invalid_shape {
        return (Vec::new(), Vec::new(), Vec::new());
    }
    let mut analyses = Vec::with_capacity(structured.len());
    let mut unavailable = Vec::new();
    let mut kept_indices = Vec::with_capacity(structured.len());
    let mut splits = pg_parse::listed_entry_splits(structured, grammar);
    for (index, analysis) in structured.iter().enumerate() {
        let spans = morph_spans
            .then(|| render_morph_spans(word, reports.spans.get(index).and_then(Option::as_ref)));
        let (projected, occurrences) = if morph_occurrences {
            match project_parse_analysis_with_occurrences(analysis, grammar) {
                Ok((projected, occurrences)) => (projected, Some(occurrences)),
                Err(error) => {
                    unavailable.push(error.to_string());
                    continue;
                }
            }
        } else {
            match project_parse_analysis(analysis, grammar) {
                Ok(projected) => (projected, None),
                Err(error) => {
                    unavailable.push(error.to_string());
                    continue;
                }
            }
        };
        kept_indices.push(index);
        let mut row = reading_with_occurrences(projected, spans, None, occurrences);
        row.split_of_listed_entry = splits[index].take();
        analyses.push(row);
    }
    (analyses, unavailable, kept_indices)
}

/// One projected reading with the optional reports a row asked for.
pub fn reading(
    analysis: ParseAnalysis,
    morph_spans: Option<Value>,
    rules_fired: Option<Value>,
) -> ReadingRow {
    reading_with_occurrences(analysis, morph_spans, rules_fired, None)
}

/// One projected reading with optional reports and optional surface-ordered `morphOccurrences`.
pub fn reading_with_occurrences(
    analysis: ParseAnalysis,
    morph_spans: Option<Value>,
    rules_fired: Option<Value>,
    morph_occurrences: Option<Vec<ParseMorphOccurrence>>,
) -> ReadingRow {
    ReadingRow {
        analysis,
        morph_spans,
        rules_fired,
        morph_occurrences,
        split_of_listed_entry: None,
    }
}

/// The `morphSpans` object for one reading, or `null` when no sound span answer exists for it. Each span also carries
/// `wordRange`, UTF-16 `[start, end)` into the request's `word`, or `null` when the surface is not that word's NFD lowercase.
pub fn render_morph_spans(word: &str, spans: Option<&ParseSpans>) -> Value {
    let Some(parsed) = spans else {
        return Value::Null;
    };
    let mut value = render_surface_spans(&parsed.spans);
    value["surface"] = json!(parsed.surface);
    let map = WordMap::new(word, &parsed.surface);
    let text = |span: &mut Value| {
        let offsets = span["offsets"]
            .as_array()
            .and_then(|o| Some((o.first()?.as_u64()? as usize, o.get(1)?.as_u64()? as usize)));
        span["text"] = json!(offsets.and_then(|(start, end)| parsed.surface.get(start..end)));
        span["wordRange"] = json!(offsets.and_then(|(start, end)| map.as_ref()?.range(start, end)));
    };
    for morpheme in value["morphemes"].as_array_mut().into_iter().flatten() {
        for span in morpheme["spans"].as_array_mut().into_iter().flatten() {
            text(span);
        }
    }
    for span in value["unattributed"].as_array_mut().into_iter().flatten() {
        text(span);
    }
    value
}

/// Where each char of the host's word starts in the NFD lowercase surface and in UTF-16.
struct WordMap(Vec<(usize, usize)>, (usize, usize));

impl WordMap {
    /// `None` unless the surface is the word's NFD lowercase, char by char, by the general casing or the Turkic.
    fn new(word: &str, surface: &str) -> Option<Self> {
        Self::cased(word, surface, None).or_else(|| Self::cased(word, surface, Some("tr")))
    }

    fn cased(word: &str, surface: &str, locale: Option<&str>) -> Option<Self> {
        let mut starts = Vec::with_capacity(word.len());
        let mut built = String::with_capacity(surface.len());
        let mut units = 0;
        let mut chars = word.chars().peekable();
        // The dot of a Turkic `İ` written apart is no char of the lowercase word.
        let mut drop_dot = false;
        while let Some(c) = chars.next() {
            starts.push((built.len(), units));
            units += c.len_utf16();
            if drop_dot && c == '\u{307}' {
                drop_dot = false;
                continue;
            }
            if locale.is_some() && c == 'I' {
                // The marks after it decide which letter a Turkic `I` is.
                let mut cluster = String::from(c);
                let mut ahead = chars.clone();
                cluster.extend(std::iter::from_fn(|| {
                    ahead.next_if(|&m| canonical_combining_class(m) != 0)
                }));
                let lowered = lowercase_for_locale(&cluster, locale);
                let dots = |s: &str| s.nfd().filter(|&m| m == '\u{307}').count();
                drop_dot = dots(&cluster) > dots(&lowered);
                built.extend(lowered.chars().next());
                continue;
            }
            built.extend(lowercase_for_locale(&c.to_string(), locale).nfd());
        }
        (built == surface).then_some(Self(starts, (built.len(), units)))
    }

    /// The UTF-16 range of the chars a surface byte range touches.
    fn range(&self, start: usize, end: usize) -> Option<[usize; 2]> {
        let first = self.0.iter().rev().find(|(b, _)| *b <= start)?.1;
        let last = self
            .0
            .iter()
            .find(|(b, _)| *b >= end)
            .map_or(self.1 .1, |(_, u)| *u);
        Some([first, last])
    }
}

/// One rule as the wire names it.
pub fn render_rule(rule: &StepRule) -> Value {
    json!({"kind": rule.kind, "id": rule.id, "name": rule.name, "guid": rule.guid})
}

/// One surface's spans as the wire object, without `derivations`.
pub fn render_surface_spans(spans: &pg_parse::morpher::SurfaceSpans) -> Value {
    json!({
        "segmentCount": spans.segment_count,
        "morphemes": spans.morphemes.iter().map(|m| json!({
            "item": m.item,
            "spans": m.spans.as_ref().map(|list| list.iter().map(render_span).collect::<Vec<_>>()),
            "reason": m.reason.as_ref().map(|r| r.code),
            "rule": m.reason.as_ref().and_then(|r| r.rule.as_ref()).map(render_rule),
        })).collect::<Vec<_>>(),
        "unattributed": spans.unattributed.iter().map(|u| {
            let mut value = render_span(&u.span);
            let SpanReason { code, rule } = &u.reason;
            value["reason"] = json!(code);
            value["rule"] = json!(rule.as_ref().map(render_rule));
            value
        }).collect::<Vec<_>>(),
    })
}

/// One span's segment indexes and surface offsets.
pub fn render_span(span: &SegmentSpan) -> Value {
    json!({
        "segments": [span.segments.0, span.segments.1],
        "offsets": span.offsets.map(|(start, end)| [start, end]),
    })
}

#[cfg(test)]
mod tests {
    use super::WordMap;

    fn range(word: &str, surface: &str, start: usize, end: usize) -> Option<[usize; 2]> {
        WordMap::new(word, surface)?.range(start, end)
    }

    #[test]
    fn word_ranges_count_utf16_units_of_the_word_as_sent() {
        assert_eq!(range("Ab", "ab", 1, 2), Some([1, 2]));
        assert_eq!(range("\u{e9}t", "e\u{301}t", 0, 3), Some([0, 1]));
        assert_eq!(range("\u{1d11e}x", "\u{1d11e}x", 4, 5), Some([2, 3]));
        assert_eq!(range("ab", "ba", 0, 1), None);
        assert_eq!(range("\u{130}t", "it", 0, 2), Some([0, 2]));
        assert_eq!(range("It", "\u{131}t", 2, 3), Some([1, 2]));
        assert_eq!(range("I\u{302}t", "i\u{302}t", 3, 4), Some([2, 3]));
        assert_eq!(range("I\u{323}\u{307}t", "i\u{323}t", 3, 4), Some([3, 4]));
    }
}
