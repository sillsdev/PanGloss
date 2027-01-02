//! `CostTable`-backed `WeightedEditCost` adapter for `pg_cascade::screen::Ball::best_first_strings`.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::AtomicBool;

use pg_cascade::layer::Token;
use pg_cascade::screen::{
    BestFirstLimits, BestFirstOutcome, BestFirstStopReason, WeightedEditCost,
};
use unicode_normalization::UnicodeNormalization;

use crate::candidates::{self, Alphabet, EditOp};
use crate::cost_table::CostTable;

/// Default pop ceiling for weighted best-first extraction over a single Tier-2 `Ball` reading.
pub(crate) const MAX_BEST_FIRST_POPS: usize = 500_000;

/// Request parameters for costed best-first survivor extraction from a Tier-2 `Ball`.
#[derive(Clone, Copy)]
pub(crate) struct BestFirstBallRequest<'a> {
    pub(crate) table: &'a CostTable,
    pub(crate) max_cost: u64,
    pub(crate) max_results: usize,
    pub(crate) max_pops: usize,
    /// True iff `table` obeys exact 2-edit Damerau-Levenshtein semantics on this word and alphabet.
    pub(crate) exact_d2: bool,
    /// When `true` (and `exact_d2`), Tier-1 `SurfaceNfa` and Tier-2 balls try best-first extraction before eager enumeration.
    pub(crate) prefer_best_first: bool,
}

/// Token-level `WeightedEditCost` delegating directly to `CostTable::cost` for single-token units.
pub(crate) struct CostTableBallCost<'a> {
    table: &'a CostTable,
    /// Per-token single-char NFD string when `max_tok < 4096`.
    dense_text: Vec<Option<String>>,
    sparse_text: HashMap<Token, String>,
    dense_alpha: Vec<bool>,
    sparse_alpha: HashSet<Token>,
    dense_attested: Vec<bool>,
    sparse_attested: HashSet<Token>,
    use_dense: bool,
    min_ins_cost: Option<u64>,
}

impl<'a> CostTableBallCost<'a> {
    /// Builds an adapter for single-token `query_tokens` and `alphabet_tokens`, returning `None` if any token lacks a char.
    pub(crate) fn new(
        table: &'a CostTable,
        by_token: &HashMap<Token, char>,
        query_tokens: &[Token],
        alphabet_tokens: &[Token],
        attested: &HashSet<&str>,
    ) -> Option<Self> {
        let max_tok = query_tokens
            .iter()
            .chain(alphabet_tokens.iter())
            .copied()
            .max()
            .unwrap_or(0) as usize;
        let use_dense = max_tok < 4096;
        let mut dense_text = if use_dense {
            vec![None; max_tok + 1]
        } else {
            Vec::new()
        };
        let mut sparse_text = HashMap::new();
        let mut dense_alpha = if use_dense {
            vec![false; max_tok + 1]
        } else {
            Vec::new()
        };
        let mut sparse_alpha = HashSet::new();
        let mut dense_attested = if use_dense {
            vec![false; max_tok + 1]
        } else {
            Vec::new()
        };
        let mut sparse_attested = HashSet::new();
        for &tok in query_tokens {
            let ch = *by_token.get(&tok)?;
            let nfd: String = ch.to_string().nfd().collect();
            let is_att = attested.contains(nfd.as_str());
            if use_dense {
                dense_text[tok as usize] = Some(nfd);
                dense_attested[tok as usize] = is_att;
            } else {
                sparse_text.insert(tok, nfd);
                if is_att {
                    sparse_attested.insert(tok);
                }
            }
        }
        let mut min_ins_cost: Option<u64> = None;
        for &tok in alphabet_tokens {
            let ch = *by_token.get(&tok)?;
            let nfd: String = ch.to_string().nfd().collect();
            let ins_c = table.cost(EditOp::Insert { unit: &nfd });
            min_ins_cost = Some(min_ins_cost.map_or(ins_c, |m| m.min(ins_c)));
            let is_att = attested.contains(nfd.as_str());
            if use_dense {
                dense_text[tok as usize] = Some(nfd);
                dense_alpha[tok as usize] = true;
                dense_attested[tok as usize] = is_att;
            } else {
                sparse_text.insert(tok, nfd);
                sparse_alpha.insert(tok);
                if is_att {
                    sparse_attested.insert(tok);
                }
            }
        }
        Some(Self {
            table,
            dense_text,
            sparse_text,
            dense_alpha,
            sparse_alpha,
            dense_attested,
            sparse_attested,
            use_dense,
            min_ins_cost,
        })
    }

    #[inline]
    fn text(&self, tok: Token) -> Option<&str> {
        if self.use_dense {
            self.dense_text.get(tok as usize)?.as_deref()
        } else {
            self.sparse_text.get(&tok).map(String::as_str)
        }
    }

    #[inline]
    fn in_alphabet(&self, tok: Token) -> bool {
        if self.use_dense {
            self.dense_alpha.get(tok as usize).copied().unwrap_or(false)
        } else {
            self.sparse_alpha.contains(&tok)
        }
    }

    #[inline]
    fn is_attested(&self, tok: Token) -> bool {
        if self.use_dense {
            self.dense_attested
                .get(tok as usize)
                .copied()
                .unwrap_or(false)
        } else {
            self.sparse_attested.contains(&tok)
        }
    }
}

impl WeightedEditCost for CostTableBallCost<'_> {
    #[inline]
    fn insert(&self, tok: Token) -> Option<u64> {
        if !self.in_alphabet(tok) {
            return None;
        }
        let unit = self.text(tok)?;
        Some(self.table.cost(EditOp::Insert { unit }))
    }

    #[inline]
    fn delete(&self, q: Token) -> Option<u64> {
        let unit = self.text(q)?;
        Some(self.table.cost(EditOp::Delete { unit }))
    }

    #[inline]
    fn substitute(&self, q: Token, tok: Token) -> Option<u64> {
        if q == tok {
            return Some(0);
        }
        if !self.in_alphabet(tok) {
            return None;
        }
        let from = self.text(q)?;
        let to = self.text(tok)?;
        if !pg_grammar::letter_edit::may_replace(
            false,
            self.is_attested(tok),
            candidates::same_bare(from, to),
        ) {
            return None;
        }
        Some(self.table.cost(EditOp::Substitute { from, to }))
    }

    #[inline]
    fn transpose(&self, q0: Token, q1: Token) -> Option<u64> {
        let first = self.text(q0)?;
        let second = self.text(q1)?;
        Some(self.table.cost(EditOp::Transpose { first, second }))
    }

    #[inline]
    fn min_insert_cost(&self) -> Option<u64> {
        self.min_ins_cost
    }
}

/// True when all units in `alphabet` and `word` are single-char NFD and no 3-edit path can undercut a 2-edit path.
pub(crate) fn is_exact_d2_table(table: &CostTable, alphabet: &Alphabet, word: &str) -> bool {
    if !table.confusables().is_empty() {
        return false;
    }
    let word_units = candidates::units(word);
    let alpha_units = alphabet.unit_list();
    if alpha_units.iter().any(|u| u.chars().count() != 1)
        || word_units.iter().any(|u| u.chars().count() != 1)
    {
        return false;
    }
    if !table.obeys_triangle_inequality() {
        return false;
    }
    let mut min_op = u64::MAX;
    let mut max_op = 0u64;
    let mut observe = |c: u64| {
        min_op = min_op.min(c);
        max_op = max_op.max(c);
    };
    for u in alpha_units {
        observe(table.cost(EditOp::Insert { unit: u }));
        observe(table.cost(EditOp::Delete { unit: u }));
    }
    for &u in &word_units {
        observe(table.cost(EditOp::Delete { unit: u }));
        for v in alpha_units {
            if u != v.as_str() {
                observe(table.cost(EditOp::Substitute { from: u, to: v }));
            }
        }
    }
    let all_units: std::collections::BTreeSet<&str> = alpha_units
        .iter()
        .map(String::as_str)
        .chain(word_units.iter().copied())
        .collect();
    if all_units.len() <= 64 {
        for &a in &all_units {
            for &b in &all_units {
                if a != b {
                    observe(table.cost(EditOp::Transpose {
                        first: a,
                        second: b,
                    }));
                }
            }
        }
    } else {
        // Sound O(1) fallback for large alphabets: include the table-wide cheapest edit.
        observe(table.cheapest_edit());
    }
    if min_op == u64::MAX {
        return true;
    }
    // `3 * min_op >= 2 * max_op` ensures no 3-edit path can beat any 2-edit path over these units.
    min_op > 0 && 3u64.saturating_mul(min_op) >= 2u64.saturating_mul(max_op)
}

/// Runs `pg_cascade::screen::Ball::best_first_strings_with_stop` with `request` and cooperative stop callback.
pub(crate) fn extract_costed_survivors_with_stop<F: FnMut() -> bool>(
    ball: &pg_cascade::screen::Ball,
    query_tokens: &[Token],
    adapter: &CostTableBallCost<'_>,
    request: &BestFirstBallRequest<'_>,
    should_stop: F,
) -> BestFirstOutcome {
    ball.best_first_strings_with_stop(
        query_tokens,
        adapter,
        BestFirstLimits {
            max_cost: request.max_cost,
            max_results: request.max_results,
            max_pops: request.max_pops,
            interrupt: None,
            composed_damerau2: true,
        },
        should_stop,
    )
}

/// Runs `pg_cascade::screen::Ball::best_first_strings` with `request` and optional cancellation flag.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn extract_costed_survivors(
    ball: &pg_cascade::screen::Ball,
    query_tokens: &[Token],
    adapter: &CostTableBallCost<'_>,
    request: &BestFirstBallRequest<'_>,
    cancel_flag: Option<&AtomicBool>,
) -> BestFirstOutcome {
    ball.best_first_strings(
        query_tokens,
        adapter,
        BestFirstLimits {
            max_cost: request.max_cost,
            max_results: request.max_results,
            max_pops: request.max_pops,
            interrupt: cancel_flag,
            composed_damerau2: true,
        },
    )
}

/// Returns `true` when `stop` permits using the extracted top-K results directly.
pub(crate) fn stop_is_usable(stop: BestFirstStopReason) -> bool {
    matches!(
        stop,
        BestFirstStopReason::Complete | BestFirstStopReason::MaxResults
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cost_table::{CostTableWire, UNIT};
    use serde_json::json;

    fn compile_table(v: serde_json::Value) -> std::sync::Arc<CostTable> {
        let wire: CostTableWire = serde_json::from_value(v).expect("valid cost table wire");
        wire.compiled().expect("cost table compiles")
    }

    #[test]
    fn cost_table_ball_cost_matches_cost_table_directionality() {
        let table = compile_table(json!({
            "schema": "pangloss.costTable",
            "schemaVersion": 1,
            "id": "dir-test",
            "version": "1",
            "source": "user",
            "defaultCosts": { "sub": 1.0, "ins": 1.1, "del": 1.2, "trans": 0.8 },
            "sub": { "b": { "a": 0.25 }, "a": { "b": 0.75 }, "e": { "a": 0.0 } },
            "ins": { "a": 0.3 },
            "del": { "b": 0.4 },
            "trans": { "b": { "a": 0.5 } }
        }));
        let mut by_token = HashMap::new();
        for (i, ch) in ['a', 'b', 'c', 'e'].into_iter().enumerate() {
            by_token.insert(i as u32, ch);
        }
        // Only {a=0, b=1, e=3} are in the edit alphabet; c=2 is query-only.
        let empty_att = HashSet::new();
        let adapter = CostTableBallCost::new(&table, &by_token, &[0, 1, 2], &[0, 1, 3], &empty_att)
            .expect("adapter");

        assert_eq!(adapter.substitute(0, 0), Some(0));
        assert_eq!(
            adapter.substitute(0, 1),
            Some(table.cost(EditOp::Substitute { from: "a", to: "b" }))
        );
        assert_eq!(adapter.substitute(0, 1), Some(UNIT / 4));
        assert_eq!(adapter.substitute(1, 0), Some((UNIT * 3) / 4));
        assert_eq!(adapter.substitute(0, 3), Some(0));
        assert_eq!(adapter.substitute(0, 2), None);

        // `bare_chars` retains the first char, so distinct standalone marks have `same_bare == false`.
        let mut mark_tokens = HashMap::new();
        mark_tokens.insert(0u32, '\u{0301}');
        mark_tokens.insert(1u32, '\u{0300}');
        let unattested = HashSet::new();
        let mark_adapter = CostTableBallCost::new(&table, &mark_tokens, &[0], &[0, 1], &unattested)
            .expect("mark adapter");
        assert!(!candidates::same_bare("\u{0301}", "\u{0300}"));
        assert_eq!(
            mark_adapter.substitute(0, 1),
            Some(table.cost(EditOp::Substitute {
                from: "\u{0301}",
                to: "\u{0300}",
            }))
        );
        assert_eq!(mark_adapter.substitute(0, 0), Some(0));

        // Query delete reads `ins[typed]`; output insert reads `del[intended]`.
        assert_eq!(
            adapter.delete(0),
            Some(table.cost(EditOp::Delete { unit: "a" }))
        );
        assert_eq!(adapter.delete(0), Some((UNIT * 3) / 10));
        assert_eq!(
            adapter.insert(1),
            Some(table.cost(EditOp::Insert { unit: "b" }))
        );
        assert_eq!(adapter.insert(1), Some((UNIT * 4) / 10));
        assert_eq!(adapter.insert(2), None);

        // Transpose `(q0='a', q1='b')` emits `('b', 'a')` and reads `trans['b']['a']`.
        assert_eq!(
            adapter.transpose(0, 1),
            Some(table.cost(EditOp::Transpose {
                first: "a",
                second: "b"
            }))
        );
        assert_eq!(adapter.transpose(0, 1), Some(UNIT / 2));
        assert_eq!(adapter.transpose(1, 0), Some((UNIT * 8) / 10));
    }

    #[test]
    fn is_exact_d2_table_handles_metric_keyboard_confusable_and_multichar() {
        let alpha = Alphabet::new(["a", "b", "c"]);
        let metric = CostTable::flat([UNIT, UNIT, UNIT, (UNIT * 8) / 10]);
        assert!(is_exact_d2_table(&metric, &alpha, "abc"));

        let keyboard = compile_table(json!({
            "schema": "pangloss.costTable",
            "schemaVersion": 1,
            "id": "kb",
            "version": "1",
            "source": "user",
            "defaultCosts": { "sub": 1.0, "ins": 1.0, "del": 1.0, "trans": 0.8 },
            "sub": { "b": { "a": 0.25 } }
        }));
        assert!(!is_exact_d2_table(&keyboard, &alpha, "abc"));

        let conf = compile_table(json!({
            "schema": "pangloss.costTable",
            "schemaVersion": 1,
            "id": "conf",
            "version": "1",
            "source": "user",
            "confusables": [{ "from": "ab", "to": "c", "cost": 0.9 }]
        }));
        assert!(!is_exact_d2_table(&conf, &alpha, "abc"));

        let accented_alpha = Alphabet::new(["a", "e\u{0301}"]);
        assert!(!is_exact_d2_table(&metric, &accented_alpha, "a"));

        // Transpose formed after deleting 'x' undercuts 2 * max_op even though word_units.windows(2) misses it.
        let trans_alpha = Alphabet::new(["a", "b", "c", "x"]);
        let post_edit_trans = compile_table(json!({
            "schema": "pangloss.costTable",
            "schemaVersion": 1,
            "id": "post-edit-trans",
            "version": "1",
            "source": "user",
            "defaultCosts": { "sub": 1.0, "ins": 1.0, "del": 1.0, "trans": 1.0 },
            "del": { "x": 0.9 },
            "trans": { "b": { "a": 0.5 }, "c": { "a": 0.5 } }
        }));
        assert!(post_edit_trans.obeys_triangle_inequality());
        assert!(!is_exact_d2_table(&post_edit_trans, &trans_alpha, "axbc"));
    }

    #[test]
    fn best_first_adapter_beats_200k_truncation_cliff_on_high_fanout_ball() {
        // Edit-2 ball on len=16 over 26 letters has >350,000 distinct strings (exceeds MAX_SURVIVORS = 200,000).
        let chars: Vec<char> = ('a'..='z').collect();
        let mut by_token = HashMap::new();
        for (i, &c) in chars.iter().enumerate() {
            by_token.insert(i as u32, c);
        }
        let len = 16usize;
        let alpha_toks: Vec<Token> = (0..26u32).collect();
        let query_toks: Vec<Token> = (0..len as u32).collect();
        let mut sub_map = serde_json::Map::new();
        for i in 0..26usize {
            let mut inner = serde_json::Map::new();
            if i > 0 {
                inner.insert(chars[i - 1].to_string(), json!(0.1));
            }
            if i + 1 < 26 {
                inner.insert(chars[i + 1].to_string(), json!(0.1));
            }
            sub_map.insert(chars[i].to_string(), serde_json::Value::Object(inner));
        }
        let table = compile_table(json!({
            "schema": "pangloss.costTable",
            "schemaVersion": 1,
            "id": "kb-200k",
            "version": "1",
            "source": "user",
            "defaultCosts": { "sub": 1.0, "ins": 1.0, "del": 1.0, "trans": 0.8 },
            "sub": sub_map
        }));
        let empty_att = HashSet::new();
        let adapter =
            CostTableBallCost::new(&table, &by_token, &query_toks, &alpha_toks, &empty_att)
                .unwrap();
        let ball = pg_cascade::screen::ball_build::edit_ball(
            &query_toks.iter().map(|&t| vec![t]).collect::<Vec<_>>(),
            &alpha_toks.iter().map(|&t| vec![t]).collect::<Vec<_>>(),
            2,
            1 << 28,
            &|toks| (toks[0], true),
        )
        .expect("edit-2 ball builds");
        // Confirm unweighted `strings` genuinely truncates at MAX_SURVIVORS = 200,000.
        assert!(ball.strings(200_000, 64).is_none());

        let req = BestFirstBallRequest {
            table: &table,
            max_cost: 2 * UNIT,
            max_results: 40,
            max_pops: MAX_BEST_FIRST_POPS,
            exact_d2: true,
            prefer_best_first: true,
        };
        let out = extract_costed_survivors(&ball, &query_toks, &adapter, &req, None);
        assert_eq!(out.stop, BestFirstStopReason::MaxResults);
        assert_eq!(out.results.len(), 40);
        assert_eq!(out.results[0], (query_toks.clone(), 0));
        // 31 single-neighbor substitutions at cost 0.1 (`pos 0` has 1 neighbor, `pos 1..16` each have 2).
        assert!(out.results[1..32].iter().all(|(_, c)| *c == UNIT / 10));
        assert!(out.results[32..].iter().all(|(_, c)| *c == (UNIT * 2) / 10));
        assert!(out.pops < 5_000, "unexpected pop count: {}", out.pops);

        // Verify cooperative interrupt (both AtomicBool and closure callback) and StepCap stops.
        let flag = AtomicBool::new(true);
        let stopped = extract_costed_survivors(&ball, &query_toks, &adapter, &req, Some(&flag));
        assert_eq!(stopped.stop, BestFirstStopReason::Interrupted);

        let mut polls = 0usize;
        let stopped_cb =
            extract_costed_survivors_with_stop(&ball, &query_toks, &adapter, &req, || {
                polls += 1;
                polls >= 3
            });
        assert_eq!(stopped_cb.stop, BestFirstStopReason::Interrupted);
        assert!(polls >= 3);

        // Verify `Bounds` deadline/cancel propagation through `with_external_cancel`.
        let cancel = crate::CancelToken::new();
        let bounds = crate::bounds::Bounds::unbounded(&cancel);
        let interrupt = bounds.interrupt_within(web_time::Duration::ZERO);
        let deadline_stopped =
            extract_costed_survivors_with_stop(&ball, &query_toks, &adapter, &req, || {
                interrupt.why().is_some()
            });
        assert_eq!(deadline_stopped.stop, BestFirstStopReason::Interrupted);

        let tight = BestFirstBallRequest { max_pops: 5, ..req };
        let capped = extract_costed_survivors(&ball, &query_toks, &adapter, &tight, None);
        assert_eq!(capped.stop, BestFirstStopReason::StepCap);
    }

    #[test]
    fn suggest_costed_matches_fallback_with_metric_and_keyboard_cost_tables() {
        let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<!DOCTYPE HermitCrabInput SYSTEM "HermitCrabInput.dtd">
<HermitCrabInput><Language><Name>BF</Name>
<PartsOfSpeech><PartOfSpeech id="posN"><Name>N</Name></PartOfSpeech></PartsOfSpeech>
<CharacterDefinitionTable id="tbl"><Name>Main</Name><SegmentDefinitions>
<SegmentDefinition id="sa"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
<SegmentDefinition id="sb"><Representations><Representation>b</Representation></Representations></SegmentDefinition>
<SegmentDefinition id="sc"><Representations><Representation>c</Representation></Representations></SegmentDefinition>
<SegmentDefinition id="sd"><Representations><Representation>d</Representation></Representations></SegmentDefinition>
<SegmentDefinition id="se"><Representations><Representation>e</Representation></Representations></SegmentDefinition>
</SegmentDefinitions></CharacterDefinitionTable>
<PhonologicalRuleDefinitions />
<Strata><Stratum characterDefinitionTable="tbl" phonologicalRules="" morphologicalRuleOrder="unordered" morphologicalRules="" isActive="yes"><Name>Main</Name>
<LexicalEntries>
<LexicalEntry id="l1" partOfSpeech="posN"><Allomorphs><Allomorph id="a1"><PhoneticShape>abc</PhoneticShape></Allomorph></Allomorphs><MorphemeId>M1</MorphemeId><Gloss>g1</Gloss></LexicalEntry>
<LexicalEntry id="l2" partOfSpeech="posN"><Allomorphs><Allomorph id="a2"><PhoneticShape>abd</PhoneticShape></Allomorph></Allomorphs><MorphemeId>M2</MorphemeId><Gloss>g2</Gloss></LexicalEntry>
<LexicalEntry id="l3" partOfSpeech="posN"><Allomorphs><Allomorph id="a3"><PhoneticShape>abe</PhoneticShape></Allomorph></Allomorphs><MorphemeId>M3</MorphemeId><Gloss>g3</Gloss></LexicalEntry>
<LexicalEntry id="l4" partOfSpeech="posN"><Allomorphs><Allomorph id="a4"><PhoneticShape>aed</PhoneticShape></Allomorph></Allomorphs><MorphemeId>M4</MorphemeId><Gloss>g4</Gloss></LexicalEntry>
<LexicalEntry id="l5" partOfSpeech="posN"><Allomorphs><Allomorph id="a5"><PhoneticShape>bac</PhoneticShape></Allomorph></Allomorphs><MorphemeId>M5</MorphemeId><Gloss>g5</Gloss></LexicalEntry>
</LexicalEntries>
</Stratum></Strata></Language></HermitCrabInput>"#;
        let session = crate::session::Session::open_hc_xml(xml, pg_parse::EngineConfig::cli())
            .expect("grammar opens");
        session
            .screen_of(0, &pg_cascade::Interrupt::never())
            .expect("screen builds");
        for table in [
            json!({
                "schema": "pangloss.costTable",
                "schemaVersion": 1,
                "id": "flat-d2",
                "version": "1",
                "source": "user",
                "defaultCosts": { "sub": 1.0, "ins": 1.0, "del": 1.0, "trans": 0.8 }
            }),
            json!({
                "schema": "pangloss.costTable",
                "schemaVersion": 1,
                "id": "kb-d2",
                "version": "1",
                "source": "user",
                "defaultCosts": { "sub": 1.0, "ins": 1.0, "del": 1.0, "trans": 0.8 },
                "sub": { "b": { "c": 0.25 }, "a": { "c": 0.25 } }
            }),
        ] {
            // Default weights stop after edit-1 when "abe" is verified.
            let resp1 = crate::handle(
                &session,
                crate::Request::from_value(json!({
                    "id": "s1",
                    "op": "suggest",
                    "word": "ace",
                    "maxEdits": 2,
                    "maxSuggestions": 10,
                    "costTable": table
                }))
                .unwrap(),
                &crate::CallCtx {
                    cancel: &crate::CancelToken::new(),
                    marks: None,
                },
            );
            let val1 = serde_json::to_value(resp1).unwrap();
            let suggs1 = val1["results"][0]["suggestions"].as_array().unwrap();
            let words1: Vec<&str> = suggs1.iter().map(|s| s["word"].as_str().unwrap()).collect();
            assert_eq!(words1, vec!["abe"], "expected edit-1 abe: {val1}");

            // "cde" has no edit-1 hit, so edit-2 runs and returns "aed" before "abe".
            let resp2 = crate::handle(
                &session,
                crate::Request::from_value(json!({
                    "id": "s2",
                    "op": "suggest",
                    "word": "cde",
                    "maxEdits": 2,
                    "maxSuggestions": 10,
                    "costTable": table
                }))
                .unwrap(),
                &crate::CallCtx {
                    cancel: &crate::CancelToken::new(),
                    marks: None,
                },
            );
            let val2 = serde_json::to_value(resp2).unwrap();
            let suggs2 = val2["results"][0]["suggestions"].as_array().unwrap();
            let words2: Vec<&str> = suggs2.iter().map(|s| s["word"].as_str().unwrap()).collect();
            assert_eq!(
                words2,
                vec!["aed", "abe"],
                "expected edit-2 [aed, abe]: {val2}"
            );
        }

        // Exercise `ball_costed_with_detail_for_words` directly on edit-2 for "ace" against both tables.
        let alpha = session.alphabet_of(0).clone();
        let cancel = crate::CancelToken::new();
        let bounds = crate::bounds::Bounds::unbounded(&cancel);
        for (table_json, expected) in [
            (
                json!({
                    "schema": "pangloss.costTable",
                    "schemaVersion": 1,
                    "id": "flat-direct",
                    "version": "1",
                    "source": "user",
                    "defaultCosts": { "sub": 1.0, "ins": 1.0, "del": 1.0, "trans": 0.8 }
                }),
                vec![
                    ("abe", UNIT),
                    ("aed", (UNIT * 18) / 10),
                    ("abc", (UNIT * 18) / 10),
                ],
            ),
            (
                json!({
                    "schema": "pangloss.costTable",
                    "schemaVersion": 1,
                    "id": "kb-direct",
                    "version": "1",
                    "source": "user",
                    "defaultCosts": { "sub": 1.0, "ins": 1.0, "del": 1.0, "trans": 0.8 },
                    "sub": { "b": { "c": 0.25 } }
                }),
                vec![
                    ("abe", UNIT / 4),
                    ("abc", (UNIT * 5) / 4),
                    ("aed", (UNIT * 18) / 10),
                ],
            ),
        ] {
            let table = compile_table(table_json);
            let exact_d2 = is_exact_d2_table(&table, &alpha, "ace");
            let req = BestFirstBallRequest {
                table: &table,
                max_cost: 2 * UNIT,
                max_results: 64,
                max_pops: MAX_BEST_FIRST_POPS,
                exact_d2,
                prefer_best_first: exact_d2,
            };
            let (outcome, _) = crate::ops::suggest_screen::ball_costed_with_detail_for_words(
                &session,
                0,
                "ace",
                2,
                &alpha,
                &bounds,
                web_time::Duration::from_secs(5),
                &req,
            )
            .expect("screen ready");
            match outcome {
                crate::screen::CostedBallOutcome::BestFirst(bf) => {
                    for (word, cost) in expected {
                        assert!(
                            bf.words.iter().any(|(w, c)| w == word && *c == cost),
                            "missing ({word}, {cost}) in {:?}",
                            bf.words
                        );
                    }
                }
                crate::screen::CostedBallOutcome::Filter(filter) => {
                    for (word, _) in expected {
                        assert!(
                            filter.words().any(|w| w == word),
                            "missing {word} in filter"
                        );
                    }
                }
                other => panic!("unexpected ball_costed_with_detail outcome: {other:?}"),
            }
        }
    }

    #[test]
    fn unbounded_max_cost_best_first_matches_eager_and_times_long_words() {
        let segs: String = ('a'..='p')
            .map(|c| {
                format!(
                    "<SegmentDefinition id=\"s{c}\"><Representations><Representation>{c}</Representation></Representations></SegmentDefinition>"
                )
            })
            .collect();
        let words = [
            "abe",
            "abc",
            "aed",
            "abcdef",
            "abcdefghijklmn",
            "abcdefghijklmo",
            "abcdefghijklmp",
            "abcdefghijkmno",
            "abcdefghijklom",
            "bcdefghijklmno",
            "abcdefghijlmnop",
            "abcdefghijklmnp",
            "abcdefghijklmnop",
        ];
        let entries: String = words
            .iter()
            .enumerate()
            .map(|(i, w)| {
                format!(
                    "<LexicalEntry id=\"l{i}\" partOfSpeech=\"posN\"><Allomorphs><Allomorph id=\"a{i}\"><PhoneticShape>{w}</PhoneticShape></Allomorph></Allomorphs><MorphemeId>M{i}</MorphemeId><Gloss>g{i}</Gloss></LexicalEntry>"
                )
            })
            .collect();
        let xml = format!(
            r#"<?xml version="1.0" encoding="utf-8"?>
<!DOCTYPE HermitCrabInput SYSTEM "HermitCrabInput.dtd">
<HermitCrabInput><Language><Name>BFU</Name>
<PartsOfSpeech><PartOfSpeech id="posN"><Name>N</Name></PartOfSpeech></PartsOfSpeech>
<CharacterDefinitionTable id="tbl"><Name>Main</Name><SegmentDefinitions>{segs}</SegmentDefinitions></CharacterDefinitionTable>
<PhonologicalRuleDefinitions />
<Strata><Stratum characterDefinitionTable="tbl" phonologicalRules="" morphologicalRuleOrder="unordered" morphologicalRules="" isActive="yes"><Name>Main</Name>
<LexicalEntries>{entries}</LexicalEntries>
</Stratum></Strata></Language></HermitCrabInput>"#
        );
        let session = crate::session::Session::open_hc_xml(&xml, pg_parse::EngineConfig::cli())
            .expect("grammar opens");
        session
            .screen_of(0, &pg_cascade::Interrupt::never())
            .expect("screen builds");
        let table_json = json!({
            "schema": "pangloss.costTable",
            "schemaVersion": 1,
            "id": "kb-unbounded",
            "version": "1",
            "source": "user",
            "defaultCosts": { "sub": 1.0, "ins": 1.0, "del": 1.0, "trans": 0.8 },
            "sub": { "b": { "c": 0.7 }, "n": { "o": 0.75 } }
        });
        let table = compile_table(table_json.clone());
        let alpha = session.alphabet_of(0).clone();
        let cancel = crate::CancelToken::new();
        let bounds = crate::bounds::Bounds::unbounded(&cancel);

        for query in ["ace", "abcdefghijklmk", "abcdefghijklmnpo"] {
            let exact_d2 = is_exact_d2_table(&table, &alpha, query);
            assert!(exact_d2);
            let req_bf = BestFirstBallRequest {
                table: &table,
                max_cost: u64::MAX,
                max_results: 64,
                max_pops: MAX_BEST_FIRST_POPS,
                exact_d2,
                prefer_best_first: true,
            };
            let req_eager = BestFirstBallRequest {
                prefer_best_first: false,
                ..req_bf
            };
            let t0 = web_time::Instant::now();
            let (bf_out, _) = crate::ops::suggest_screen::ball_costed_with_detail_for_words(
                &session,
                0,
                query,
                2,
                &alpha,
                &bounds,
                web_time::Duration::from_secs(5),
                &req_bf,
            )
            .expect("screen ready");
            let bf_us = t0.elapsed().as_micros();

            let t1 = web_time::Instant::now();
            let (eager_out, _) = crate::ops::suggest_screen::ball_costed_with_detail_for_words(
                &session,
                0,
                query,
                2,
                &alpha,
                &bounds,
                web_time::Duration::from_secs(5),
                &req_eager,
            )
            .expect("screen ready");
            let eager_us = t1.elapsed().as_micros();

            let bf_words = match bf_out {
                crate::screen::CostedBallOutcome::BestFirst(bf) => bf.words,
                other => panic!("expected BestFirst for {query}, got {other:?}"),
            };
            let eager_set: std::collections::BTreeSet<String> = match eager_out {
                crate::screen::CostedBallOutcome::Filter(f) => {
                    f.words().map(str::to_string).collect()
                }
                other => panic!("expected Filter for {query}, got {other:?}"),
            };
            let bf_set: std::collections::BTreeSet<String> =
                bf_words.iter().map(|(w, _)| w.clone()).collect();
            assert_eq!(bf_set, eager_set, "survivor mismatch on {query}");
            eprintln!(
                "max_cost=None query={query} (len={}): bf={bf_us}us eager={eager_us}us survivors={}",
                query.len(),
                bf_words.len()
            );

            let resp = crate::handle(
                &session,
                crate::Request::from_value(json!({
                    "id": format!("u-{query}"),
                    "op": "suggest",
                    "word": query,
                    "maxEdits": 2,
                    "maxSuggestions": 10,
                    "costTable": table_json
                }))
                .unwrap(),
                &crate::CallCtx {
                    cancel: &crate::CancelToken::new(),
                    marks: None,
                },
            );
            let val = serde_json::to_value(resp).unwrap();
            let suggs = val["results"][0]["suggestions"].as_array().unwrap();
            assert!(!suggs.is_empty(), "expected suggestions for {query}: {val}");
        }
    }
}
