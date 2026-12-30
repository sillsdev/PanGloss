//! Shared base-letter filtering and optimal-string-alignment (OSA) edit-distance helpers for `suggest`.

use unicode_normalization::char::is_combining_mark;
use unicode_normalization::UnicodeNormalization;

use crate::candidates::EditOp;
use crate::cost_table::CostTable;

/// Returns whether `ch` counts as a base letter for edit distance (non-mark or Indic mark).
pub(crate) fn is_base_letter(ch: char) -> bool {
    !is_combining_mark(ch) || crate::script::is_indic_mark(ch)
}

/// Collects the base letters of a lowercase NFD string (keeping Indic marks, dropping other marks).
pub(crate) fn base_letters(lower_nfd: &str) -> Vec<char> {
    lower_nfd.chars().filter(|&c| is_base_letter(c)).collect()
}

/// Writes the base letters of `word` in lowercase NFD into `out`, reusing its allocation.
pub(crate) fn base_into(out: &mut Vec<char>, word: &str, casing: Option<&str>) {
    out.clear();
    match casing {
        Some(_) => out.extend(
            crate::candidates::lower_nfd(word, casing)
                .chars()
                .filter(|&c| is_base_letter(c)),
        ),
        None => out.extend(
            word.nfd()
                .flat_map(char::to_lowercase)
                .filter(|&c| is_base_letter(c)),
        ),
    }
}

/// Collects base letters of `lower_nfd` alongside each letter's UTF-8 byte span (including trailing non-Indic marks).
pub(crate) fn base_and_spans(lower_nfd: &str) -> (Vec<char>, Vec<(usize, usize)>) {
    let mut base = Vec::new();
    let mut spans: Vec<(usize, usize)> = Vec::new();
    for (idx, ch) in lower_nfd.char_indices() {
        let end = idx + ch.len_utf8();
        if !is_base_letter(ch) {
            if let Some(last) = spans.last_mut() {
                last.1 = end;
            }
            continue;
        }
        base.push(ch);
        spans.push((idx, end));
    }
    (base, spans)
}

/// Optimal-string-alignment distance (restricted Damerau-Levenshtein) bounded by `cap`, returning `None` if exceeded.
pub(crate) fn osa_distance_le(
    a: &[char],
    b: &[char],
    cap: usize,
    rows: &mut [Vec<usize>; 3],
) -> Option<usize> {
    if a.len().abs_diff(b.len()) > cap {
        return None;
    }
    let [prev2, prev, cur] = rows;
    prev.clear();
    prev.extend(0..=b.len());
    prev2.clear();
    for i in 1..=a.len() {
        cur.clear();
        cur.push(i);
        let mut row_min = i;
        for j in 1..=b.len() {
            let same = usize::from(a[i - 1] != b[j - 1]);
            let mut best = (prev[j] + 1).min(cur[j - 1] + 1).min(prev[j - 1] + same);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                best = best.min(prev2[j - 2] + 1);
            }
            if best < row_min {
                row_min = best;
            }
            cur.push(best);
        }
        if row_min > cap {
            return None;
        }
        std::mem::swap(prev2, prev);
        std::mem::swap(prev, cur);
    }
    let d = prev[b.len()];
    (d <= cap).then_some(d)
}

/// Unbounded optimal-string-alignment distance between two base-letter slices.
pub(crate) fn osa_distance(a: &[char], b: &[char]) -> usize {
    let mut rows: [Vec<usize>; 3] = Default::default();
    osa_distance_le(a, b, a.len().max(b.len()), &mut rows)
        .expect("max(len(a), len(b)) always bounds OSA distance")
}

/// Unbounded weighted optimal-string-alignment cost over NFD edit units, reusing `rows` as scratch space.
pub(crate) fn weighted_osa_units(
    from: &[&str],
    to: &[&str],
    table: &CostTable,
    rows: &mut [Vec<u64>; 3],
) -> u64 {
    let m = from.len();
    let n = to.len();
    let [prev2, prev, cur] = rows;
    prev2.clear();
    prev.clear();
    prev.reserve(n + 1);
    prev.push(0);
    for j in 1..=n {
        let cost = prev[j - 1].saturating_add(table.cost(EditOp::Insert { unit: to[j - 1] }));
        prev.push(cost);
    }
    for i in 1..=m {
        cur.clear();
        cur.reserve(n + 1);
        cur.push(prev[0].saturating_add(table.cost(EditOp::Delete { unit: from[i - 1] })));
        for j in 1..=n {
            let del = prev[j].saturating_add(table.cost(EditOp::Delete { unit: from[i - 1] }));
            let ins = cur[j - 1].saturating_add(table.cost(EditOp::Insert { unit: to[j - 1] }));
            let sub = if from[i - 1] == to[j - 1] {
                prev[j - 1]
            } else {
                prev[j - 1].saturating_add(table.cost(EditOp::Substitute {
                    from: from[i - 1],
                    to: to[j - 1],
                }))
            };
            let mut cell = del.min(ins).min(sub);
            if i > 1 && j > 1 && from[i - 1] == to[j - 2] && from[i - 2] == to[j - 1] {
                let trans = prev2[j - 2].saturating_add(table.cost(EditOp::Transpose {
                    first: from[i - 2],
                    second: from[i - 1],
                }));
                cell = cell.min(trans);
            }
            cur.push(cell);
        }
        std::mem::swap(prev2, prev);
        std::mem::swap(prev, cur);
    }
    prev[n]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cost_table::{self, CostTableWire, DefaultCosts, UNIT};
    use std::collections::BTreeMap;

    fn ref_osa(a: &[char], b: &[char]) -> usize {
        let mut rows = vec![vec![0usize; b.len() + 1]; a.len() + 1];
        for (i, row) in rows.iter_mut().enumerate() {
            row[0] = i;
        }
        for (j, cell) in rows[0].iter_mut().enumerate() {
            *cell = j;
        }
        for i in 1..=a.len() {
            for j in 1..=b.len() {
                let same = usize::from(a[i - 1] != b[j - 1]);
                let mut best = (rows[i - 1][j] + 1)
                    .min(rows[i][j - 1] + 1)
                    .min(rows[i - 1][j - 1] + same);
                if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                    best = best.min(rows[i - 2][j - 2] + 1);
                }
                rows[i][j] = best;
            }
        }
        rows[a.len()][b.len()]
    }

    #[test]
    fn base_letter_helpers_strip_non_indic_marks_and_keep_indic_marks() {
        let latin: String = "e\u{0301}a\u{034f}b".nfd().collect();
        assert_eq!(base_letters(&latin), ['e', 'a', 'b']);
        assert!(!is_base_letter('\u{0301}'));
        assert!(!is_base_letter('\u{034f}'));
        assert!(!is_base_letter('\u{0345}'));

        let mut buf = Vec::new();
        base_into(&mut buf, "E\u{0301}A\u{034f}B", None);
        assert_eq!(buf, ['e', 'a', 'b']);
        base_into(&mut buf, "I\u{0130}", Some("tr"));
        assert_eq!(buf, ['\u{0131}', 'i']);

        let tamil = "\u{0b95}\u{0bbf}\u{0bb2}\u{0bcd}";
        assert_eq!(
            base_letters(tamil),
            ['\u{0b95}', '\u{0bbf}', '\u{0bb2}', '\u{0bcd}']
        );
        assert!(is_base_letter('\u{0bbf}'));
        assert!(is_base_letter('\u{0bcd}'));
        assert!(is_base_letter('\u{093f}'));

        let (base, spans) = base_and_spans("\u{0301}we\u{0301}\u{0323}x");
        assert_eq!(base, ['w', 'e', 'x']);
        assert_eq!(&"\u{0301}we\u{0301}\u{0323}x"[spans[0].0..spans[0].1], "w");
        assert_eq!(
            &"\u{0301}we\u{0301}\u{0323}x"[spans[1].0..spans[1].1],
            "e\u{0301}\u{0323}"
        );
        assert_eq!(&"\u{0301}we\u{0301}\u{0323}x"[spans[2].0..spans[2].1], "x");
    }

    #[test]
    fn is_base_letter_matches_candidates_strip_on_following_marks() {
        for mark in [
            '\u{0301}', '\u{0307}', '\u{0345}', '\u{034f}', '\u{0bbf}', '\u{0bcd}', '\u{093f}',
        ] {
            let unit = format!("k{mark}");
            let expected: Vec<char> = crate::candidates::strip(&unit).chars().collect();
            assert_eq!(
                base_letters(&unit),
                expected,
                "mark U+{:04X}",
                u32::from(mark)
            );
        }
    }

    #[test]
    fn non_indic_ccc_zero_marks_are_stripped() {
        // Thai Mai Han-Akat (U+0E31) and Variation Selector-1 (U+FE00) are ccc=0 combining marks.
        assert!(!is_base_letter('\u{0e31}'));
        assert!(!is_base_letter('\u{fe00}'));
        assert_eq!(
            base_letters("\u{0e01}\u{0e31}\u{0e19}"),
            ['\u{0e01}', '\u{0e19}']
        );
        assert_eq!(base_letters("a\u{fe00}b"), ['a', 'b']);
    }

    #[test]
    fn osa_distance_and_bounded_match_reference_exhaustively() {
        let mut words: Vec<Vec<char>> = vec![Vec::new()];
        for len in 1..=4usize {
            for mut n in 0..3usize.pow(len as u32) {
                let mut w = Vec::with_capacity(len);
                for _ in 0..len {
                    w.push(['a', 'b', 'c'][n % 3]);
                    n /= 3;
                }
                words.push(w);
            }
        }
        let mut rows: [Vec<usize>; 3] = Default::default();
        for a in &words {
            for b in &words {
                let want = ref_osa(a, b);
                assert_eq!(osa_distance(a, b), want, "{a:?} vs {b:?}");
                for cap in 0..=4 {
                    assert_eq!(
                        osa_distance_le(a, b, cap, &mut rows),
                        (want <= cap).then_some(want),
                        "{a:?} vs {b:?} cap={cap}"
                    );
                }
            }
        }
    }

    #[test]
    fn osa_distance_keeps_restricted_transposition_semantics() {
        let ca: Vec<char> = "ca".chars().collect();
        let ac: Vec<char> = "ac".chars().collect();
        let abc: Vec<char> = "abc".chars().collect();
        assert_eq!(osa_distance(&ca, &ac), 1);
        // OSA does not allow editing a transposed pair twice ("ca" -> "ac" -> "abc" costs 3, not 2).
        assert_eq!(osa_distance(&ca, &abc), 3);
        let mut rows: [Vec<usize>; 3] = Default::default();
        assert_eq!(osa_distance_le(&ca, &abc, 2, &mut rows), None);
        assert_eq!(osa_distance_le(&ca, &abc, 3, &mut rows), Some(3));
    }

    #[test]
    fn weighted_osa_units_handles_weights_and_reuses_scratch_rows() {
        let mut sub: BTreeMap<String, BTreeMap<String, f64>> = BTreeMap::new();
        sub.entry("o".to_string())
            .or_default()
            .insert("a".to_string(), 0.4);
        let wire = CostTableWire {
            schema: cost_table::SCHEMA.to_string(),
            schema_version: cost_table::SCHEMA_VERSION,
            id: "test".to_string(),
            version: "1".to_string(),
            source: "user".to_string(),
            default_costs: DefaultCosts {
                sub: Some(1.5),
                ins: Some(1.0),
                del: Some(1.2),
                trans: Some(0.7),
            },
            sub,
            ins: BTreeMap::new(),
            del: BTreeMap::new(),
            trans: BTreeMap::new(),
            confusables: Vec::new(),
        };
        let table = wire.compiled().expect("valid table");
        let mut rows: [Vec<u64>; 3] = Default::default();

        assert_eq!(weighted_osa_units(&[], &[], &table, &mut rows), 0);
        assert_eq!(
            weighted_osa_units(&["a", "b"], &["a", "b"], &table, &mut rows),
            0
        );
        // Longer call before shorter checks scratch reuse; `Delete` bills `ins` (1.0) and `Insert` bills `del` (1.2).
        assert_eq!(
            weighted_osa_units(
                &["a", "b", "c", "d", "e"],
                &["o", "c", "b", "d"],
                &table,
                &mut rows
            ),
            (UNIT * 4 / 10) + (UNIT * 7 / 10) + UNIT
        );
        assert_eq!(
            weighted_osa_units(&["a", "b"], &["b", "a"], &table, &mut rows),
            UNIT * 7 / 10
        );
        assert_eq!(
            weighted_osa_units(&[], &["x", "y"], &table, &mut rows),
            UNIT * 24 / 10
        );
        assert_eq!(weighted_osa_units(&["x"], &[], &table, &mut rows), UNIT);
    }
}
