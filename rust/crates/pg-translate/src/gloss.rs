//! A lexicon gloss as the words that go into an English phrase.

/// The first meaning of `gloss` without its remarks: "to hit" and "hit, strike" give "hit".
/// `(be)` keeps its word, so that "(be) big" inflects as "be big". A gloss with nothing left is
/// returned as written.
pub fn clean(gloss: &str) -> String {
    let mut out = String::new();
    let mut depth = 0u32;
    let mut space = false;
    let mut rest = gloss;
    while let Some(c) = rest.chars().next() {
        let marked_be = rest
            .get(..4)
            .is_some_and(|s| s.eq_ignore_ascii_case("(be)"));
        if depth == 0 && marked_be {
            push_word(&mut out, "be");
            space = true;
            rest = &rest[4..];
            continue;
        }
        rest = &rest[c.len_utf8()..];
        match c {
            '(' | '[' => depth += 1,
            ')' | ']' => depth = depth.saturating_sub(1),
            _ if depth > 0 => {}
            ',' | ';' | '/' if !out.is_empty() => break,
            ',' | ';' | '/' => {}
            _ if c.is_whitespace() => space = true,
            _ => {
                if space && !out.is_empty() {
                    out.push(' ');
                }
                space = false;
                out.push(c);
            }
        }
    }
    if out.get(..3).is_some_and(|s| s.eq_ignore_ascii_case("to ")) {
        out.drain(..3);
    }
    if out.is_empty() {
        out.push_str(gloss.trim());
    }
    out
}

fn push_word(out: &mut String, word: &str) {
    if !out.is_empty() {
        out.push(' ');
    }
    out.push_str(word);
}

#[cfg(test)]
mod tests {
    use super::clean;

    #[test]
    fn a_gloss_keeps_its_first_meaning_without_remarks() {
        let cases = [
            ("to hit", "hit"),
            ("To hit", "hit"),
            ("hit, strike", "hit"),
            ("hit; strike", "hit"),
            ("hit/strike", "hit"),
            ("(be) big", "be big"),
            ("to (be) big", "be big"),
            ("very(Be)big", "very be big"),
            ("big (of size, not age)", "big"),
            ("piece [of a tree]  of wood", "piece of wood"),
            (" run   away ", "run away"),
            ("to", "to"),
            ("(plural)", "(plural)"),
            ("(many), much", "much"),
            ("big (of", "big"),
            ("", ""),
        ];
        for (gloss, expected) in cases {
            assert_eq!(clean(gloss), expected, "{gloss:?}");
        }
    }
}
