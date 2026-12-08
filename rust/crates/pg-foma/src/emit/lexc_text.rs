//! Lexc text escaping and combining-run handling.

use super::*;

/// Escapes literal lexc text, including the quoted gloss delimiter and foma's epsilon symbol `0`.
pub(crate) fn escape_lexc_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if matches!(c, '%' | '<' | '>' | ':' | '0' | ';' | '!' | ' ' | '"') {
            out.push('%');
        }
        out.push(c);
    }
    out
}

/// Whether `c` is a Unicode combining mark, per the same ranges vendored `apply.rs::is_combining` (a literal port of foma's C `utf8iscombining`) checks.
pub(crate) fn char_is_combining(c: char) -> bool {
    let mut buf = [0u8; 4];
    is_combining(c.encode_utf8(&mut buf).as_bytes()) != 0
}

pub(crate) fn combining_runs(text: &str) -> impl Iterator<Item = &str> {
    let mut start = 0;
    text.char_indices()
        .filter_map(|(index, c)| (index != 0 && !char_is_combining(c)).then_some(index))
        .chain(std::iter::once(text.len()))
        .filter_map(move |end| {
            let run = &text[start..end];
            start = end;
            run.chars().nth(1).is_some().then_some(run)
        })
}

/// Declares every base-char-plus-trailing-combining-mark run in the surface `CharDefTable` as a lexc `Multichar_Symbols` entry, fixing a real 100%-recall bug (not a reference-grammar gap).
/// Root cause, fix, and scope: docs/research/pg-foma-emit-design-notes.md.
pub(crate) fn combining_run_symbols(table: &CharDefTable) -> BTreeSet<String> {
    table
        .iter()
        .filter(|(_, def)| def.kind() == CharDefKind::Segment)
        .flat_map(|(_, def)| def.representations_nfd())
        .flat_map(|rep| combining_runs(rep))
        .map(escape_lexc_text)
        .collect()
}

/// Every Segment char-def representation as an NFD char vector; shared by `boundary_combining_run_symbols`, which needs the set twice (once filtered to mark-initial).
pub(super) fn segment_representations(table: &CharDefTable) -> Vec<Vec<char>> {
    let mut out = Vec::new();
    for (_, cd) in table.iter() {
        if cd.kind() != CharDefKind::Segment {
            continue;
        }
        for rep in cd.representations_nfd() {
            out.push(rep.chars().collect());
        }
    }
    out
}

/// The maximal trailing base-char-plus-combining-marks run — exactly the suffix `vendor/foma`'s apply-time merge would keep absorbing into, so no separate all-marks case is needed.
pub(super) fn trailing_combining_run(rep: &[char]) -> &[char] {
    let mut i = rep.len();
    while i > 0 && char_is_combining(rep[i - 1]) {
        i -= 1;
    }
    if i == 0 {
        rep
    } else {
        &rep[i - 1..]
    }
}

/// Cross-char-def-boundary companion to `combining_run_symbols`: covers a combining run that spans two adjacent char-defs' representations, which apply's flat character-by-character retokenization also merges.
/// Dormant today (no reference grammar needs it) but real — see docs/research/pg-foma-emit-design-notes.md.
pub(super) fn boundary_combining_run_symbols(table: &CharDefTable) -> BTreeSet<String> {
    let all_reps = segment_representations(table);
    let mark_initial: Vec<&[char]> = all_reps
        .iter()
        .filter(|rep| rep.first().is_some_and(|&c| char_is_combining(c)))
        .map(|rep| rep.as_slice())
        .collect();
    let mut out = BTreeSet::new();
    if mark_initial.is_empty() {
        return out;
    }
    for p in &all_reps {
        let trailing = trailing_combining_run(p);
        for &m in &mark_initial {
            let run: String = trailing.iter().chain(m.iter()).collect();
            out.insert(escape_lexc_text(&run));
            for &m2 in &mark_initial {
                let chain: String = trailing.iter().chain(m.iter()).chain(m2.iter()).collect();
                out.insert(escape_lexc_text(&chain));
            }
        }
    }
    out
}
