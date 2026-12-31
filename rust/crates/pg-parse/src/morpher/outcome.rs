//! What one parse returns: `ParseOutcome`, why it stopped, and the surface and signature of each reading.

use super::*;

/// Why a parse stopped before exhausting its search; each flag mirrors the `ParseOutcome` field of the same name.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct StopReasons {
    pub capped: bool,
    pub capture_capped: bool,
    pub word_mem_capped: bool,
    pub depth_capped: bool,
    pub invalid_shape: bool,
    pub timed_out: bool,
}

impl StopReasons {
    pub const fn any(self) -> bool {
        self.capped
            || self.capture_capped
            || self.word_mem_capped
            || self.depth_capped
            || self.invalid_shape
            || self.timed_out
    }

    pub const fn union(self, other: Self) -> Self {
        Self {
            capped: self.capped || other.capped,
            capture_capped: self.capture_capped || other.capture_capped,
            word_mem_capped: self.word_mem_capped || other.word_mem_capped,
            depth_capped: self.depth_capped || other.depth_capped,
            invalid_shape: self.invalid_shape || other.invalid_shape,
            timed_out: self.timed_out || other.timed_out,
        }
    }
}

impl ParseOutcome {
    pub const fn stop_reasons(&self) -> StopReasons {
        StopReasons {
            capped: self.capped,
            capture_capped: self.capture_capped,
            word_mem_capped: self.word_mem_capped,
            depth_capped: self.depth_capped,
            invalid_shape: self.invalid_shape,
            timed_out: self.timed_out,
        }
    }
}

/// The outcome of parsing one word.
pub struct ParseOutcome {
    /// Best observed rejection summaries, only for words without any analysis.
    pub partials: Vec<crate::PartialAnalysis>,
    /// The `(morpheme-id-join, surface)` pairs, one per surviving analysis, ready for
    /// `result_signature`. Empty = no analyses (signature `-`).
    pub analyses: Vec<(String, String)>,
    /// The numeric-id mirror of `analyses`: same length, same index correspondence, built from the
    /// same `Morpher::allomorphs_in_morph_order` traversal, so the two views of the morpheme
    /// sequence cannot drift. `pg-ffi` re-sorts both views together before encoding.
    pub structured: Vec<WordAnalysis>,
    /// Whether any search phase exhausted the shared work budget (partial results possible).
    pub capped: bool,
    /// Whether the capture-state ceiling (not the step cap) stopped the search; `capped` is also true then.
    pub capture_capped: bool,
    /// The per-word parser-state memory ceiling stopped the search.
    pub word_mem_capped: bool,
    /// A bounded sub-search (an affixed compound non-head) stopped at its fixed depth; `capped` is also true then.
    pub depth_capped: bool,
    /// Whether any optional per-word memo table rolled over or had a charge refused; parse results are unchanged.
    pub memo_capped: bool,
    /// Which optional memo tables overflowed and the peak optional bytes charged during this parse.
    pub memo_overflow: pg_fst::work::MemoOverflow,
    /// The surface word did not segment (C# `InvalidShapeException` → batch status `SKIPPED`).
    pub invalid_shape: bool,
    /// NFD character index where segmentation stopped; `None` unless `invalid_shape` is true.
    pub invalid_shape_position: Option<usize>,
    /// Total work steps consumed by all search phases under the one work cap.
    pub work_steps: usize,
    /// Whether the independent `--word-timeout-ms` deadline fired for this word.
    pub timed_out: bool,
    /// True iff the guesser found these analyses: false whenever there are none, even if the guess
    /// branch ran. That branch runs only on a total normal-lexicon miss, so one flag describes
    /// every returned analysis and each `structured[i].guessed` mirrors it.
    pub guessed: bool,
    /// Diagnostic only, not part of any C# contract: synthesis candidates yielded before the
    /// validity/match gate, across both the normal loop and the guess branch. `structured.len()`
    /// is the accepted counterpart; 0 on both early returns, which synthesize nothing.
    pub candidates_generated: usize,
    /// This parse's cost counts, or `None` when the host did not turn cost measurement on.
    pub cost: Option<pg_cost::Counts>,
    /// What the wildcard guess did; all zero unless the morpher carries wildcard roots and the guess branch ran.
    pub wildcard: WildcardReport,
    /// Guessed roots dropped because their NFD surface form equals a non-pattern listed stem allomorph (`ParseOptions::refuse_listed_stem_guesses`). Empty when the option is off or no guess matched.
    pub refused_listed_stem_guesses: Vec<RefusedListedStemGuess>,
}

/// Why the parser refused a candidate guessed root before synthesis.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GuessRefusalReason {
    /// The guess's NFD surface form equals a non-pattern listed stem allomorph's surface form (case-sensitive).
    MatchesListedStem,
}

/// Which listed root matched a refused guess.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MatchedListedStem {
    /// A non-pattern allomorph from the compiled grammar.
    Grammar {
        allomorph: AllomorphId,
        entry: LexEntryId,
    },
    /// A root added or overridden by the active `SuppliedRootOverlay`.
    Supplied {
        entry_id: String,
        realization_id: String,
    },
}

/// One candidate guessed root refused before synthesis under `ParseOptions::refuse_listed_stem_guesses`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RefusedListedStemGuess {
    /// Rendered stem text of the refused guess.
    pub guess: String,
    /// The listed stem whose surface form matched.
    pub matched: MatchedListedStem,
    /// Stratum of the analysis word where the guess was attempted.
    pub stratum: StratumId,
    /// Reason the guess was refused.
    pub reason: GuessRefusalReason,
}

/// What a parse's wildcard guess tried and left.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct WildcardReport {
    /// (analysis word, class) pairs synthesised.
    pub tried: usize,
    /// Pairs left untried because the overlay's synthesis cap was reached.
    pub not_tried: usize,
    /// Pairs dropped because the rendered stem does not segment in the stratum's table.
    pub unwritable: usize,
    /// Some analysis word carried segments an unapplied deletion rule may reinsert; wildcard stems leave them out, so a stem
    /// that holds such a segment is not proposed.
    pub hidden_left_out: bool,
    /// The search stopped because the requested number of choices could no longer be outranked; more may exist.
    pub settled_early: bool,
}

/// Forward surfaces produced for one stored analysis, with an explicit signal when tracing could
/// not finish every synthesis step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TracedSynthesisOutcome {
    pub surfaces: Vec<String>,
    pub incomplete_reason: Option<&'static str>,
    /// Explains when normal rendering lost spelling identity or remained ambiguous.
    pub renderer_notes: Vec<String>,
}

impl ParseOutcome {
    /// The outcome of a word the host answered without searching it: no analyses and no work.
    pub fn not_searched() -> Self {
        empty_outcome(false)
    }

    /// The batch signature (`BatchCommand.BuildSignature`): sorted, `;`-joined, `-` when empty.
    pub fn signature(&self) -> String {
        result_signature(&self.analyses)
    }
}

/// The no-analyses outcome: every counter/flag except `invalid_shape` is zero/false.
pub(super) fn empty_outcome(invalid_shape: bool) -> ParseOutcome {
    ParseOutcome {
        partials: Vec::new(),
        analyses: Vec::new(),
        structured: Vec::new(),
        capped: false,
        capture_capped: false,
        word_mem_capped: false,
        depth_capped: false,
        memo_capped: false,
        memo_overflow: pg_fst::work::MemoOverflow::default(),
        invalid_shape,
        invalid_shape_position: None,
        work_steps: 0,
        timed_out: false,
        guessed: false,
        candidates_generated: 0,
        cost: None,
        wildcard: WildcardReport::default(),
        refused_listed_stem_guesses: Vec::new(),
    }
}

impl Morpher {
    /// The signature's surface half, rendered against `w.stratum`'s table (never reassigned during synthesis).
    pub(super) fn surface_of(&self, w: &Word) -> String {
        let g = self.g.as_ref();
        let table = &g.char_tables[g.strata[w.stratum.0 as usize].table.0 as usize];
        surface::to_regex_display(table, &w.shape)
    }

    /// `Word.AllomorphsInMorphOrder`: distinct allomorphs in first-occurrence order; both the display string and the FFI ids project from this one traversal so they cannot disagree.
    pub(crate) fn allomorphs_in_morph_order(&self, w: &Word) -> Vec<MorphRecord> {
        let mut ms = w.morphs.clone();
        ms.sort_by_key(|m| m.order);
        let mut seen: Vec<(AllomorphId, Option<String>)> = Vec::new();
        ms.into_iter()
            .filter(|m| {
                let key = (
                    m.allomorph,
                    pg_rules::word::runtime_id(m.runtime_root.as_deref()).map(str::to_owned),
                );
                if seen.contains(&key) {
                    false
                } else {
                    seen.push(key);
                    true
                }
            })
            .collect()
    }

    /// The fewest morphemes any reading synthesised from the analysis word `aw` can have, the stems ranking key.
    ///
    /// It is the root, one morpheme for each distinct affix or realizational rule `aw` unapplied, and one for the compounding non-heads (every non-head root may be the same morpheme).
    ///
    /// Counting distinct rules is the same unit as the readings' morphemes (distinct allomorph ids): an allomorph has exactly one owning rule (`AllomorphOwner::Affix` holds one `MRuleId`, minted per rule at load), so two rules never contribute the same allomorph or morpheme, and every unapplication a step counts, a count-only realizational step included, leaves a morph record in the synthesised word (`morph::transfer` always adds one). A rule applied twice gives one morpheme, since a reading lists each allomorph once, so this is not `mrule_app_index`, which counts every application; if the repeats pick different allomorphs the reading has more morphemes than the floor, which is still a lower bound. A compounding rule has no morpheme of its own.
    pub(super) fn morpheme_floor(&self, aw: &Word) -> usize {
        let mut rules: Vec<MRuleId> = aw
            .trail
            .counted_rules()
            .filter(|id| {
                !matches!(
                    self.g.mrules[id.0 as usize],
                    pg_grammar_model::model::MorphRuleDef::Compounding(_)
                )
            })
            .collect();
        rules.sort_unstable();
        rules.dedup();
        1 + rules.len() + usize::from(!aw.non_heads().is_empty())
    }

    /// The signature's morpheme half, `+`-joined; `MorphemeId::GUESSED` has no `Grammar::morphemes` row, so it resolves from the runtime root's own text instead.
    pub(super) fn morpheme_join(&self, w: &Word) -> String {
        let g = self.g.as_ref();
        self.allomorphs_in_morph_order(w)
            .into_iter()
            .map(|m| {
                if m.morpheme == MorphemeId::GUESSED {
                    m.runtime_root
                        .as_deref()
                        .map(|root| match root {
                            RuntimeRoot::Guessed(gr) => gr.text.clone(),
                            RuntimeRoot::Supplied(root) => root.lexical_spelling.clone(),
                        })
                        .unwrap_or_default()
                } else {
                    g.morphemes[m.morpheme.0 as usize]
                        .morph_id
                        .clone()
                        .unwrap_or_default()
                }
            })
            .collect::<Vec<String>>()
            .join("+")
    }

    /// The FFI's numeric mirror: `Self::allomorphs_in_morph_order` projected to dense ordinals rather than the `<MorphemeId>` strings `morpheme_join` prints.
    pub(super) fn structured_analysis(&self, w: &Word, guessed: bool) -> WordAnalysis {
        let seq = self.allomorphs_in_morph_order(w);
        let mut morph_occurrences: Vec<crate::MorphOccurrence> = w
            .morphs
            .iter()
            .map(|m| crate::MorphOccurrence {
                allomorph_id: m.allomorph.0,
                morpheme_id: m.morpheme.0,
                order: m.order,
                application: (m.application != pg_rules::word::NO_APPLICATION)
                    .then_some(m.application),
                subsumed: (m.status == pg_rules::word::MorphStatus::SubsumedChild).then_some(true),
            })
            .collect();
        morph_occurrences.sort_by_key(|m| m.order);
        let morpheme_ids: Vec<u32> = seq.iter().map(|m| m.morpheme.0).collect();
        let root_morpheme_index = seq
            .iter()
            .position(|m| {
                Some(m.allomorph) == w.root_allomorph
                    && pg_rules::word::runtime_id(m.runtime_root.as_deref()) == w.root_runtime_id()
            })
            .map(|i| i as i32)
            .unwrap_or(-1);
        let pos_id = match w.syn_fs.get(self.g.syn_features.pos) {
            Some(FeatureValue::Symbolic(bits)) => bits.first(),
            _ => None,
        };
        let supplied_root = w.root_runtime().and_then(|root| match root {
            RuntimeRoot::Supplied(root) => Some(crate::SuppliedRoot::from_data(root)),
            RuntimeRoot::Guessed(_) => None,
        });
        WordAnalysis {
            morpheme_ids,
            morph_occurrences,
            root_morpheme_index,
            pos_id,
            syn_fs: w.syn_fs.clone(),
            mpr: w.mpr.clone(),
            guessed,
            guessed_string: w
                .morphs
                .iter()
                .find_map(|m| {
                    (m.morpheme == MorphemeId::GUESSED).then(|| match m.runtime_root.as_deref() {
                        Some(RuntimeRoot::Guessed(root)) => root.text.clone(),
                        _ => String::new(),
                    })
                })
                .filter(|text| !text.is_empty()),
            guessed_pattern: w
                .morphs
                .iter()
                .find_map(|m| match m.runtime_root.as_deref() {
                    Some(RuntimeRoot::Guessed(root)) if m.morpheme == MorphemeId::GUESSED => {
                        Some(crate::GuessedPattern {
                            allomorph_id: root.pattern_allo.0,
                            morpheme_id: self.g.entries[root.pattern_entry.0 as usize].morpheme.0,
                        })
                    }
                    _ => None,
                }),
            provenance: match w.root_runtime() {
                Some(RuntimeRoot::Guessed(_)) => AnalysisProvenance::Guessed,
                Some(RuntimeRoot::Supplied(_)) => supplied_root
                    .as_ref()
                    .expect("supplied root was projected from the same runtime root")
                    .provenance(),
                None => AnalysisProvenance::Grammar,
            },
            supplied_root,
            morpheme_roots: seq
                .iter()
                .map(|m| match m.runtime_root.as_deref() {
                    Some(RuntimeRoot::Supplied(root)) => Some(crate::SuppliedRoot::from_data(root)),
                    _ => None,
                })
                .collect(),
            compound_plan: self.compound_plan(w),
        }
    }

    /// Captures head and per-member affix trails when any non-head has `AffixProcess` rules and all are grammar roots (#905, #1662).
    fn compound_plan(&self, w: &Word) -> Option<crate::CompoundPlan> {
        let non_heads = w.non_heads();
        if non_heads.is_empty() {
            return None;
        }
        let mut has_affix = false;
        let mut built_non_heads = Vec::with_capacity(non_heads.len());
        for nh in non_heads {
            let root_allo = nh.root_allomorph?;
            if root_allo == AllomorphId::GUESSED {
                return None;
            }
            let mut rules = Vec::new();
            for (rule, allo) in nh.trail.rules().into_iter().zip(nh.trail.allomorphs()) {
                let rid = rule?;
                match &self.g.mrules[rid.0 as usize] {
                    MorphRuleDef::AffixProcess(_) => {
                        has_affix = true;
                        rules.push(crate::NonHeadRule {
                            rule_id: rid.0,
                            allomorph_id: allo.map(|a| a.0),
                        });
                    }
                    MorphRuleDef::Compounding(_) => {}
                    MorphRuleDef::Realizational(_) => return None,
                }
            }
            built_non_heads.push(crate::NonHeadPlan {
                root_allomorph_id: root_allo.0,
                rules,
            });
        }
        if !has_affix {
            return None;
        }
        let head_rules: Vec<Option<u32>> = w
            .trail
            .rules()
            .into_iter()
            .map(|r| r.map(|id| id.0))
            .collect();
        let compounding_slots = head_rules
            .iter()
            .filter(|slot| match slot {
                None => true,
                Some(r) => matches!(self.g.mrules[*r as usize], MorphRuleDef::Compounding(_)),
            })
            .count();
        if compounding_slots != built_non_heads.len() {
            return None;
        }
        Some(crate::CompoundPlan {
            head_rules,
            non_heads: built_non_heads,
        })
    }
}
