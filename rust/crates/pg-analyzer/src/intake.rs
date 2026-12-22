//! Canonical ADR 0024 pre-parser text intake, normalization, non-word prefiltering, and case-policy evaluation.
//!
//! Order is a hard invariant:
//! - Scan raw sent token for [`EncodingDefect`] items BEFORE normalization or equivalence rewrites.
//! - Apply canonical Unicode normalization (NFC/NFD, never NFKC/NFKD) and opt-in equivalences with an inverse offset map.
//! - Classify non-word tokens via [`match_non_word`], mapping evidence offsets back to caller-sent coordinates.
//! - Evaluate [`CaseEval`] (`written` first, then locale-aware `lowercase` when permitted).

use std::borrow::Cow;

use crate::non_word_rules::{match_non_word, NonWordMatch, NonWordRules};
use crate::rewrite::{
    apply_equivalences, is_title_case, lowercase_for_locale, map_sent_to_raw,
    nfc_decomposed_defect_at, normalize_nfc_with_map, normalize_nfd, EquivalenceRewrite,
    EquivalenceRule, PolicyCasePolicy, UnicodeNormalizationPolicy,
};
use crate::script::{scan_encoding_defects, EncodingDefect};
use crate::text::{CaseForm, CasePolicy};

/// Effective case-evaluation rule for checking a single token.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CaseEval<'a> {
    pub policy: CasePolicy,
    pub title_case_only: bool,
    pub locale: Option<&'a str>,
}

impl<'a> CaseEval<'a> {
    /// Exact case matching with no lowercase fallback.
    pub const fn exact() -> Self {
        Self {
            policy: CasePolicy::Exact,
            title_case_only: false,
            locale: None,
        }
    }

    /// Resolves effective case evaluation from a request policy and a text-policy default.
    ///
    /// An explicit `request_policy` always overrides `policy_case`.
    pub fn from_policy(
        request_policy: Option<CasePolicy>,
        policy_case: PolicyCasePolicy,
        locale: Option<&'a str>,
    ) -> Self {
        match request_policy {
            Some(CasePolicy::Exact) => Self::exact(),
            Some(CasePolicy::WrittenThenLower) => Self {
                policy: CasePolicy::WrittenThenLower,
                title_case_only: false,
                locale,
            },
            None => match policy_case {
                PolicyCasePolicy::Preserve | PolicyCasePolicy::CaseInsensitive => Self {
                    policy: CasePolicy::WrittenThenLower,
                    title_case_only: false,
                    locale,
                },
                PolicyCasePolicy::TitleCase => Self {
                    policy: CasePolicy::WrittenThenLower,
                    title_case_only: true,
                    locale,
                },
            },
        }
    }

    /// Resolves effective case evaluation when an explicit per-request override preserves `locale` even on `Exact`.
    pub fn from_override(
        override_policy: Option<CasePolicy>,
        policy_case: PolicyCasePolicy,
        locale: Option<&'a str>,
    ) -> Self {
        match override_policy {
            Some(policy) => Self {
                policy,
                title_case_only: false,
                locale,
            },
            None => Self::from_policy(None, policy_case, locale),
        }
    }

    /// Whether the lowercase fallback form should be tried for `word`.
    pub fn should_try_lower(self, word: &str) -> bool {
        self.policy == CasePolicy::WrittenThenLower
            && (!self.title_case_only || is_title_case(word))
    }

    /// The lowercase form to ask when `word` as written is not accepted, or `None` when the policy asks no other form.
    pub fn lower_fallback(self, word: &str) -> Option<String> {
        if !self.should_try_lower(word) {
            return None;
        }
        Some(lowercase_for_locale(word, self.locale)).filter(|lower| lower != word)
    }
}

/// Outcome classification of a single checked form used by [`judge_case_policy`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FormOutcome {
    Accepted,
    Stopped,
    Rejected,
    Unsearchable,
}

/// Combined outcome of evaluating `written` (and optionally `lowercase`) under [`CaseEval`].
pub struct CaseEvaluation<T> {
    /// The accepted form and its payload when either form succeeded.
    pub accepted: Option<(CaseForm, T)>,
    /// True when any attempted form stopped early or no form was cleanly rejected.
    pub incomplete: bool,
    /// Attempted forms in order (`Written`, optionally followed by `Lowercase`).
    pub outcomes: Vec<(CaseForm, FormOutcome, T)>,
}

/// Evaluates `word` under ADR 0024 case policy (`written` first, then locale-aware `lowercase` if allowed).
///
/// Stops early if `written` is accepted or `should_stop(&written)` returns true.
pub fn judge_case_policy<T>(
    word: &str,
    case_eval: CaseEval<'_>,
    mut check_form: impl FnMut(&str) -> T,
    classify: impl Fn(&T) -> FormOutcome,
    should_stop: impl Fn(&T) -> bool,
) -> CaseEvaluation<T> {
    let written = check_form(word);
    let written_outcome = classify(&written);
    let stop_after_written = should_stop(&written);
    let mut outcomes = vec![(CaseForm::Written, written_outcome, written)];
    if written_outcome == FormOutcome::Accepted {
        let (_, _, value) = outcomes.pop().expect("written outcome pushed");
        return CaseEvaluation {
            accepted: Some((CaseForm::Written, value)),
            incomplete: false,
            outcomes,
        };
    }
    if !stop_after_written {
        if let Some(lower) = case_eval.lower_fallback(word) {
            let lower_val = check_form(&lower);
            let lower_outcome = classify(&lower_val);
            outcomes.push((CaseForm::Lowercase, lower_outcome, lower_val));
            if lower_outcome == FormOutcome::Accepted {
                let (_, _, value) = outcomes.pop().expect("lower outcome pushed");
                return CaseEvaluation {
                    accepted: Some((CaseForm::Lowercase, value)),
                    incomplete: false,
                    outcomes,
                };
            }
        }
    }
    let any = |wanted: FormOutcome| outcomes.iter().any(|(_, o, _)| *o == wanted);
    let incomplete = any(FormOutcome::Stopped) || !any(FormOutcome::Rejected);
    CaseEvaluation {
        accepted: None,
        incomplete,
        outcomes,
    }
}

/// Reversible ADR 0024 normalization and equivalence state for one token.
#[derive(Debug, Clone)]
pub struct PreparedToken<'a> {
    pub nfc_rewrite: Option<EquivalenceRewrite>,
    pub eq_rewrite: Option<EquivalenceRewrite>,
    pub sent: Cow<'a, str>,
    pub nfd: Cow<'a, str>,
}

impl<'a> PreparedToken<'a> {
    /// Zero-allocation fast path when no normalization or equivalence policy is active.
    pub fn borrowed(raw_word: &'a str, raw_nfd: &'a str) -> Self {
        Self {
            nfc_rewrite: None,
            eq_rewrite: None,
            sent: Cow::Borrowed(raw_word),
            nfd: Cow::Borrowed(raw_nfd),
        }
    }

    /// Runs canonical normalization (NFC when enabled; never NFKC/NFKD) and opt-in equivalences,
    /// borrowing `raw_word` and `raw_nfd` whenever no rewrite changes the token.
    pub fn prepare(
        raw_word: &'a str,
        raw_nfd: Option<&'a str>,
        unicode: UnicodeNormalizationPolicy,
        equivalences: &[EquivalenceRule],
    ) -> Self {
        let nfc_rewrite = if unicode == UnicodeNormalizationPolicy::Nfc
            && !unicode_normalization::is_nfc(raw_word)
        {
            Some(normalize_nfc_with_map(raw_word))
        } else {
            None
        };
        let eq_rewrite = if !equivalences.is_empty() {
            let normalized = nfc_rewrite
                .as_ref()
                .map_or(raw_word, |rw| rw.rewritten.as_str());
            Some(apply_equivalences(normalized, equivalences))
        } else {
            None
        };
        let nfc_changed = nfc_rewrite
            .as_ref()
            .is_some_and(|r| !r.replacements.is_empty());
        let eq_changed = eq_rewrite
            .as_ref()
            .is_some_and(|r| !r.replacements.is_empty());
        let sent = if eq_changed {
            Cow::Owned(eq_rewrite.as_ref().unwrap().rewritten.clone())
        } else if nfc_changed {
            Cow::Owned(nfc_rewrite.as_ref().unwrap().rewritten.clone())
        } else {
            Cow::Borrowed(raw_word)
        };
        let nfd = if nfc_changed || eq_changed {
            normalize_nfd(&sent).into_owned().into()
        } else if let Some(precomputed) = raw_nfd {
            Cow::Borrowed(precomputed)
        } else {
            normalize_nfd(raw_word)
        };
        Self {
            nfc_rewrite,
            eq_rewrite,
            sent,
            nfd,
        }
    }

    /// Whether either NFC normalization or an equivalence rule changed the token.
    pub fn changed(&self) -> bool {
        self.nfc_rewrite
            .as_ref()
            .is_some_and(|r| !r.replacements.is_empty())
            || self
                .eq_rewrite
                .as_ref()
                .is_some_and(|r| !r.replacements.is_empty())
    }

    /// Unique equivalence rule IDs applied to this token, in left-to-right order.
    pub fn applied_equivalences(&self) -> Vec<String> {
        let mut applied = Vec::new();
        if let Some(rw) = &self.eq_rewrite {
            for rep in &rw.replacements {
                if !applied.contains(&rep.rule_id) {
                    applied.push(rep.rule_id.clone());
                }
            }
        }
        applied
    }

    /// Maps a `(char_index, offset)` coordinate in `self.sent` back to caller-sent coordinates.
    pub fn map_to_raw(&self, char_index: usize, offset: usize) -> (usize, usize) {
        map_sent_to_raw(
            char_index,
            offset,
            self.nfc_rewrite.as_ref(),
            self.eq_rewrite.as_ref(),
        )
    }

    /// Whether `sent_at` in `self.sent` arose from NFC decomposition of a raw [`EncodingDefect`].
    pub fn is_nfc_decomposed_defect(&self, sent_at: usize, raw_defects: &[EncodingDefect]) -> bool {
        self.nfc_rewrite.as_ref().is_some_and(|nfc| {
            nfc_decomposed_defect_at(sent_at, raw_defects, nfc, self.eq_rewrite.as_ref())
        })
    }

    /// Runs non-word classification on `self.sent` and remaps evidence offsets to raw caller coordinates.
    pub fn match_non_word(&self, rules: &NonWordRules) -> Option<NonWordMatch> {
        let mut hit = match_non_word(&self.sent, rules)?;
        if self.changed() {
            let (c, b) = self.map_to_raw(hit.evidence.char_index, hit.evidence.offset);
            hit.evidence.char_index = c;
            hit.evidence.offset = b;
        }
        Some(hit)
    }
}

/// Output of the shared ADR 0024 raw-defect, normalization, and non-word intake pass on one raw token.
#[derive(Debug, Clone)]
pub struct TokenIntake<'a> {
    /// Encoding defects scanned on the raw sent token before normalization or equivalences.
    pub encoding_defects: Vec<EncodingDefect>,
    /// Normalized/rewritten token with reversible offset map.
    pub prepared: PreparedToken<'a>,
    /// Non-word match evaluated on the prepared token (with offsets remapped to raw caller text).
    pub non_word: Option<NonWordMatch>,
}

/// Executes ADR 0024 raw defect scan, canonical normalization/equivalences, and non-word rules in strict order.
pub fn prepare_token_intake<'a>(
    raw_word: &'a str,
    raw_nfd: Option<&'a str>,
    unicode: UnicodeNormalizationPolicy,
    equivalences: &[EquivalenceRule],
    non_word_rules: &NonWordRules,
) -> TokenIntake<'a> {
    let encoding_defects = scan_encoding_defects(raw_word);
    let prepared = PreparedToken::prepare(raw_word, raw_nfd, unicode, equivalences);
    let non_word = if encoding_defects.is_empty() && non_word_rules.any_enabled() {
        prepared.match_non_word(non_word_rules)
    } else {
        None
    };
    TokenIntake {
        encoding_defects,
        prepared,
        non_word,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stage_order_scans_raw_defects_before_normalization_and_non_word_rules() {
        let rules = NonWordRules {
            no_letter: true,
            urls: true,
            ..NonWordRules::default()
        };
        let eqs = vec![EquivalenceRule {
            id: "fb1d-to-y".into(),
            from: "\u{FB1D}".into(),
            to: "y".into(),
            note: None,
        }];
        let intake = prepare_token_intake(
            "t\u{FB1D}y",
            None,
            UnicodeNormalizationPolicy::Nfc,
            &eqs,
            &rules,
        );
        assert_eq!(intake.encoding_defects.len(), 1);
        assert_eq!(intake.encoding_defects[0].at, 1);
        assert_eq!(intake.encoding_defects[0].character, "\u{FB1D}");
        assert!(intake.non_word.is_none());
    }

    #[test]
    fn stage_5_remaps_non_word_evidence_offsets_back_to_raw_coordinates() {
        let rules = NonWordRules {
            digit_mixed: true,
            ..NonWordRules::default()
        };
        let eqs = vec![EquivalenceRule {
            id: "a-acute-to-t".into(),
            from: "\u{00E1}".into(),
            to: "t".into(),
            note: None,
        }];
        // NFD "a\u{0301}" -> NFC "\u{00E1}" -> eq "t": digit '7' at sent (1, 1) maps back to raw (2, 3).
        let intake = prepare_token_intake(
            "a\u{0301}7",
            None,
            UnicodeNormalizationPolicy::Nfc,
            &eqs,
            &rules,
        );
        assert!(intake.encoding_defects.is_empty());
        assert_eq!(intake.prepared.sent, "t7");
        let nw = intake.non_word.expect("digit-mixed should match");
        assert_eq!(nw.evidence.char_index, 2);
        assert_eq!(nw.evidence.offset, 3);
        assert_eq!(nw.evidence.matched, "7");
    }

    #[test]
    fn case_eval_override_and_judge_case_policy_combine_outcomes() {
        let eval = CaseEval::from_policy(
            Some(CasePolicy::Exact),
            PolicyCasePolicy::TitleCase,
            Some("tr"),
        );
        assert!(!eval.should_try_lower("Kad"));

        let title = CaseEval::from_policy(None, PolicyCasePolicy::TitleCase, Some("tr"));
        assert!(title.should_try_lower("Kad"));
        assert!(!title.should_try_lower("KAD"));

        let mut seen = Vec::new();
        let res = judge_case_policy(
            "IKAZI",
            CaseEval::from_policy(None, PolicyCasePolicy::CaseInsensitive, Some("tr")),
            |form| {
                seen.push(form.to_string());
                if form == "\u{0131}kaz\u{0131}" {
                    FormOutcome::Accepted
                } else {
                    FormOutcome::Rejected
                }
            },
            |o| *o,
            |_| false,
        );
        assert_eq!(
            res.accepted,
            Some((CaseForm::Lowercase, FormOutcome::Accepted))
        );
        assert_eq!(seen, vec!["IKAZI", "\u{0131}kaz\u{0131}"]);
    }
}
