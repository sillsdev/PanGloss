//! Tier-0 `misspelled -> intended` override and wrong-script rewrite helpers for `suggest`.

use std::collections::HashSet;

use pg_analyzer::intake::CaseEval;
use unicode_normalization::UnicodeNormalization;

use super::super::check::Verdicts;
use super::super::suggest_dictionary;
use super::{Search, Suggestion, SuggestionKind};
use crate::candidates::{Candidate, Kind};
use crate::verdict::{judge_marked_with_case_eval, judge_with_case_eval_bounded, Status};
use crate::{Source, StopReason};

impl Search<'_> {
    /// Applies a Tier-0 `misspelled -> intended` override for the raw or script-swapped word, returning `false` when the search is over.
    pub(super) fn try_override_tier(
        &mut self,
        (nfd_word, word, swapped): (&str, &str, bool),
        case_eval: CaseEval<'_>,
        seen: &mut HashSet<String>,
        has_later_tiers: impl FnOnce() -> bool,
    ) -> bool {
        let Some(intended_nfd) = self
            .bounds
            .lists()
            .override_of(self.language.as_deref(), nfd_word, case_eval.locale)
            .or_else(|| {
                swapped
                    .then(|| {
                        self.bounds.lists().override_of(
                            self.language.as_deref(),
                            word,
                            case_eval.locale,
                        )
                    })
                    .flatten()
            })
            .map(str::to_string)
        else {
            return true;
        };
        self.override_tier(&intended_nfd, case_eval, seen, has_later_tiers)
    }

    /// Checks a Tier-0 `misspelled -> intended` override: skips self-maps and `never_offered` forms, accepts vouched or `check`-valid forms, and records at cost 0.
    fn override_tier(
        &mut self,
        intended_nfd: &str,
        case_eval: CaseEval<'_>,
        seen: &mut HashSet<String>,
        has_later_tiers: impl FnOnce() -> bool,
    ) -> bool {
        if self.stop_now() {
            return false;
        }
        let intended_nfc: String = intended_nfd.nfc().collect();
        let typed_nfc: String = self.typed.nfc().collect();
        if intended_nfc == typed_nfc
            || super::super::check::never_offered(
                self.bounds,
                self.language.as_deref(),
                intended_nfd,
            )
        {
            return true;
        }
        let decided = judge_marked_with_case_eval(
            self.bounds.marks(),
            self.bounds.lists(),
            self.language.as_deref(),
            &mut HashSet::new(),
            intended_nfd,
            case_eval,
        );
        let source = if let Some(judged) = decided {
            if judged.status != Status::Accepted {
                return true;
            }
            judged.by.unwrap_or(Source::Wordlist)
        } else {
            let bounds = self.bounds.within(self.remaining());
            let mut verdicts = Verdicts::new(self.session, &bounds);
            let judged = judge_with_case_eval_bounded(
                &mut verdicts,
                self.slot_idx,
                intended_nfd,
                case_eval,
                &bounds,
            );
            let checked = verdicts
                .seen
                .values()
                .map(std::collections::HashMap::len)
                .sum::<usize>() as u64;
            self.verified += checked.max(1);
            if verdicts.cancelled {
                self.stop = Some(StopReason::Cancelled);
                return false;
            }
            if judged.status != Status::Accepted {
                if judged.limits.iter().any(|l| l == "timed_out") && self.remaining().is_zero() {
                    self.stop = Some(StopReason::Deadline);
                    return false;
                }
                for limit in judged.limits {
                    if limit != "invalid_shape" {
                        self.note(limit);
                    }
                }
                return true;
            }
            Source::Wordlist
        };
        let (kind, edits) =
            suggest_dictionary::classify(&typed_nfc, &intended_nfc, case_eval.locale);
        let edits = edits.min(usize::from(u8::MAX)) as u8;
        seen.insert(intended_nfd.to_string());
        if !self.charge_parse() {
            return self.stop.is_none();
        }
        self.found.push(Suggestion {
            word: intended_nfc,
            kind,
            edits,
            changes: Vec::new(),
            source: Some(source),
            cost_units: 0,
            base_cost_units: 0,
            penalty_units: 0,
            search_index: 0,
            from_grammar: false,
            from_override: true,
            log_prob: None,
            analyses: None,
            has_verdict: false,
        });
        self.publish();
        if self.may_stop(0) {
            self.more_after_full = has_later_tiers();
            return false;
        }
        true
    }

    /// The script tier: the word with its wrong-script letters swapped, first when the grammar accepts it. `false` means the search is over.
    pub(super) fn script_tier(&mut self, mapped: &str) -> bool {
        let mapped_nfc: String = mapped.nfc().collect();
        if self
            .found
            .iter()
            .any(|s| s.from_override && s.word == mapped_nfc)
        {
            return true;
        }
        let candidate = Candidate {
            word: mapped.to_string(),
            kind: Kind::Edit,
            edits: 0,
            cost: 0,
        };
        let Some(accepted) = self.verify(&candidate, SuggestionKind::Script, 0) else {
            return false;
        };
        if !self.charge_parse() {
            return self.stop.is_none();
        }
        if let Some((word_nfc, score)) = accepted {
            self.found.push(Suggestion {
                word: word_nfc,
                kind: SuggestionKind::Script,
                edits: 0,
                changes: self.swaps.clone(),
                source: None,
                cost_units: score.cost_units,
                base_cost_units: score.base_cost_units,
                penalty_units: score.penalty_units,
                search_index: 0,
                from_grammar: true,
                from_override: false,
                log_prob: score.log_prob,
                analyses: None,
                has_verdict: true,
            });
            if self.may_stop(0) {
                self.more_after_full = true;
                return false;
            }
        }
        true
    }
}
