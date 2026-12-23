//! The output the external `pg-conformance-adapter` program writes for Machine's harness.

use crate::MorpherSettings;

/// Machine's five-column adapter TSV under `morpher_json`; an unsupported setting is refused, not ignored.
pub fn render_adapter_tsv(
    grammar_xml: &str,
    words_text: &str,
    morpher_json: &str,
) -> Result<String, String> {
    let settings = MorpherSettings::from_json_str(morpher_json)?;
    let mut grammar = pg_grammar::load(grammar_xml).map_err(|e| format!("grammar: {e}"))?;
    settings.apply_to(&mut grammar);
    let morpher = pg_parse::Morpher::new(std::sync::Arc::new(grammar), usize::MAX);
    let options =
        pg_parse::ParseOptions::default().with_guess_root(settings.guess_roots.unwrap_or(false));

    let mut output = String::new();
    for (index, word) in words_text
        .lines()
        .filter(|line| !line.trim().is_empty())
        .enumerate()
    {
        if word.contains('\t') {
            return Err(format!(
                "word at adapter row {index} contains a tab and cannot be represented in TSV"
            ));
        }
        let started = std::time::Instant::now();
        let outcome = morpher.parse_word_opts(word, &options);
        let elapsed_ms = started.elapsed().as_millis();
        if outcome.capped || outcome.timed_out {
            return Err(format!(
                "incomplete parse at adapter row {index} ({word:?}): capped={}, timed_out={}",
                outcome.capped, outcome.timed_out
            ));
        }
        let (status, signature) = if outcome.invalid_shape {
            ("SKIPPED", "-".to_string())
        } else {
            ("ok", outcome.signature())
        };
        output.push_str(&format!(
            "{index}\t{word}\t{elapsed_ms}\t{status}\t{signature}\n"
        ));
    }
    Ok(output)
}
