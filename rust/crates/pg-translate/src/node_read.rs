//! Single `MeaningNode` realization path used for every translation in `readings::read`.

use pg_grammar_model::sem_op::{SemOpSource, SemWarningCode};

use crate::gloss;
#[cfg(not(target_family = "wasm"))]
use crate::ir_export::{ir_piece_from_lexicon, kind_str, IrPiece, IrWay};
use crate::label_ops::parse_label;
use crate::lexicon::{Lexicon, Sense};
use crate::matching::{Cover, Word};
use crate::meaning_node::{
    ConcordNote, GlossLookup, LexHead, NodeBuildInput, NodePieceInput, PosCat, RealizationTier,
};
use crate::node_builder::build_meaning_node;
use crate::readings::{
    added_labels, sem_source_str, senses_of, warning_to_error, DropReason, ErrorReason,
    ExplainPiece, ExplainTie, NotSaid, PieceOutcome, ReadingExplain, Source, TieKind,
    TranslateMode, Uncertain, Why,
};
use crate::realize::realize_node;
use crate::sorted::insert_new;
use crate::{Kind, Piece};

/// Cap on Cartesian expansion of ambiguous `SemOp` alternatives per analysis.
const MAX_AMBIGUOUS_COMBOS: usize = 16;

struct LexiconGlossLookup<'a> {
    lexicon: &'a Lexicon,
    head_entry: &'a str,
    head_sense: &'a Sense,
}

impl GlossLookup for LexiconGlossLookup<'_> {
    fn gloss_of(&self, head: &LexHead) -> Option<String> {
        if head.entry == self.head_entry
            && head.sense_id.as_deref() == Some(self.head_sense.id.as_str())
        {
            return Some(self.head_sense.gloss.clone());
        }
        self.lexicon
            .senses(&head.entry, head.msa.as_deref())
            .into_iter()
            .find(|s| head.sense_id.as_deref().is_none_or(|id| s.id == id))
            .map(|s| s.gloss.clone())
            .or_else(|| {
                self.lexicon
                    .senses(&head.entry, None)
                    .first()
                    .map(|s| s.gloss.clone())
            })
    }
}

/// Returns true when a piece has compiled `SemOp`s or a derivational POS transition.
pub(crate) fn has_node_ops(lexicon: &Lexicon, piece: &Piece) -> bool {
    let has_sem = lexicon
        .msa_sem_ops(&piece.msa)
        .is_some_and(|s| s.source != SemOpSource::Unmapped && !s.alternatives.is_empty());
    let has_shift =
        piece.kind == Kind::Derivational && lexicon.msa_pos_transition(&piece.msa).to.is_some();
    has_sem || has_shift
}

#[derive(Clone)]
struct PreMissing {
    place: usize,
    why: Why,
    error_reason: ErrorReason,
    sem_source: Option<SemOpSource>,
    note: Option<String>,
    marker: Option<String>,
}

pub(crate) struct NodeReadOutcome {
    pub text: String,
    pub source: Source,
    pub uncertain: Vec<Uncertain>,
    pub not_said: Vec<NotSaid>,
    pub explain: Option<ReadingExplain>,
    #[cfg(not(target_family = "wasm"))]
    pub ir: Option<IrWay>,
    /// When set, `readings::read` delegates formatting to the hyphenated literal renderer with these unsaid pieces.
    pub literal_fallback: Option<Vec<NotSaid>>,
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn read_via_node(
    lexicon: &Lexicon,
    word: &Word,
    cover: &Cover,
    head_entry: &str,
    head_msa: Option<&str>,
    head_sense: &Sense,
    head_pos: Option<PosCat>,
    base_doubts: &[Uncertain],
    mode: TranslateMode,
) -> Vec<NodeReadOutcome> {
    let repeats: Vec<usize> = word.repeats().collect();
    let secondaries = word.circumfix_secondaries();
    let stem_piece = word.pieces.iter().find(|p| p.kind == Kind::Stem);
    let effective_pos = head_pos.unwrap_or(PosCat::Other);
    let known_pos = head_pos.filter(|&p| p != PosCat::Other);

    let mut per_piece_choices: Vec<Vec<NodePieceInput>> = Vec::new();
    let mut pre_missing: Vec<PreMissing> = Vec::new();
    let mut any_ambiguous = false;
    let mut saw_non_stem = false;
    let mut saw_unaffixed_only = true;
    #[cfg(not(target_family = "wasm"))]
    let mut n_unmapped_tags = 0usize;

    for (i, piece) in word.pieces.iter().enumerate() {
        if cover.covered.contains(&i) || repeats.contains(&i) {
            continue;
        }
        if piece.kind == Kind::Stem {
            if piece.infl_type.is_some() {
                let main_sense = senses_of(lexicon, piece).first().copied();
                if let Some(labels) = added_labels(piece, main_sense) {
                    saw_non_stem = true;
                    saw_unaffixed_only = false;
                    match known_pos.and_then(|pos| parse_label(labels, Some(pos))) {
                        Some(ops) => per_piece_choices.push(vec![NodePieceInput {
                            place: piece.place,
                            entry: piece.entry.clone(),
                            msa: piece.msa.clone(),
                            kind: Kind::Inflectional,
                            position: piece.position,
                            ops,
                            sem_source: SemOpSource::StdTag,
                            ambiguous: false,
                            pos_transition: Default::default(),
                            is_circumfix_pair_secondary: false,
                        }]),
                        None => {
                            let (why, err) = if known_pos.is_none() {
                                (Why::NotComposed, ErrorReason::UnsupportedDerivation)
                            } else {
                                #[cfg(not(target_family = "wasm"))]
                                {
                                    n_unmapped_tags += 1;
                                }
                                (Why::UnknownLabel, ErrorReason::UnmappedTag)
                            };
                            pre_missing.push(PreMissing {
                                place: piece.place,
                                why,
                                error_reason: err,
                                sem_source: None,
                                note: Some(labels.to_string()),
                                marker: Some(labels.to_string()),
                            });
                        }
                    }
                }
            } else if cover.entry.is_some() {
                saw_non_stem = true;
                saw_unaffixed_only = false;
                pre_missing.push(PreMissing {
                    place: piece.place,
                    why: Why::NotComposed,
                    error_reason: ErrorReason::UnsupportedDerivation,
                    sem_source: None,
                    note: Some("unlinked compound stem".to_string()),
                    marker: None,
                });
            }
            continue;
        }

        saw_non_stem = true;
        saw_unaffixed_only = false;
        let is_secondary = secondaries.contains(&i);
        if is_secondary {
            per_piece_choices.push(vec![NodePieceInput {
                place: piece.place,
                entry: piece.entry.clone(),
                msa: piece.msa.clone(),
                kind: piece.kind,
                position: piece.position,
                ops: Vec::new(),
                sem_source: lexicon
                    .msa_sem_ops(&piece.msa)
                    .map_or(SemOpSource::Unmapped, |s| s.source),
                ambiguous: false,
                pos_transition: lexicon.msa_pos_transition(&piece.msa),
                is_circumfix_pair_secondary: true,
            }]);
            continue;
        }

        match piece.kind {
            Kind::Unclassified => {
                pre_missing.push(PreMissing {
                    place: piece.place,
                    why: Why::NotComposed,
                    error_reason: ErrorReason::UnsupportedDerivation,
                    sem_source: lexicon.msa_sem_ops(&piece.msa).map(|s| s.source),
                    note: None,
                    marker: None,
                });
            }
            Kind::Derivational => {
                let sem = lexicon.msa_sem_ops(&piece.msa);
                let pos_transition = lexicon.msa_pos_transition(&piece.msa);
                if let Some(s) = sem.filter(|s| {
                    s.source != SemOpSource::Unmapped
                        && !s.alternatives.is_empty()
                        && known_pos.is_some()
                }) {
                    let ambiguous = s.ambiguous || s.alternatives.len() > 1;
                    any_ambiguous |= ambiguous;
                    let choices = s
                        .alternatives
                        .iter()
                        .cloned()
                        .map(|ops| NodePieceInput {
                            place: piece.place,
                            entry: piece.entry.clone(),
                            msa: piece.msa.clone(),
                            kind: piece.kind,
                            position: piece.position,
                            ops,
                            sem_source: s.source,
                            ambiguous,
                            pos_transition,
                            is_circumfix_pair_secondary: false,
                        })
                        .collect();
                    per_piece_choices.push(choices);
                } else if pos_transition.to.is_some() && known_pos.is_some() {
                    per_piece_choices.push(vec![NodePieceInput {
                        place: piece.place,
                        entry: piece.entry.clone(),
                        msa: piece.msa.clone(),
                        kind: piece.kind,
                        position: piece.position,
                        ops: Vec::new(),
                        sem_source: sem.map_or(SemOpSource::Unmapped, |s| s.source),
                        ambiguous: false,
                        pos_transition,
                        is_circumfix_pair_secondary: false,
                    }]);
                } else {
                    pre_missing.push(PreMissing {
                        place: piece.place,
                        why: Why::NotComposed,
                        error_reason: ErrorReason::UnsupportedDerivation,
                        sem_source: sem.map(|s| s.source),
                        note: None,
                        marker: None,
                    });
                }
            }
            Kind::Inflectional => {
                if piece.gloss.is_none() {
                    if let Some(sem) = lexicon.msa_sem_ops(&piece.msa) {
                        if sem.source == SemOpSource::Unmapped || sem.alternatives.is_empty() {
                            let why = if sem.unmapped_reason == Some(SemWarningCode::MissingFwGloss)
                            {
                                Why::NoGloss
                            } else {
                                Why::UnknownLabel
                            };
                            #[cfg(not(target_family = "wasm"))]
                            {
                                n_unmapped_tags += 1;
                            }
                            let marker = senses_of(lexicon, piece)
                                .first()
                                .map(|s| s.gloss.clone())
                                .filter(|g| !g.is_empty());
                            pre_missing.push(PreMissing {
                                place: piece.place,
                                why,
                                error_reason: warning_to_error(sem.unmapped_reason),
                                sem_source: Some(sem.source),
                                note: None,
                                marker,
                            });
                            continue;
                        }
                        if known_pos.is_none() {
                            pre_missing.push(PreMissing {
                                place: piece.place,
                                why: Why::NotComposed,
                                error_reason: ErrorReason::UnsupportedDerivation,
                                sem_source: Some(sem.source),
                                note: None,
                                marker: None,
                            });
                            continue;
                        }
                        let ambiguous = sem.ambiguous || sem.alternatives.len() > 1;
                        any_ambiguous |= ambiguous;
                        let pos_transition = lexicon.msa_pos_transition(&piece.msa);
                        let choices = sem
                            .alternatives
                            .iter()
                            .cloned()
                            .map(|ops| NodePieceInput {
                                place: piece.place,
                                entry: piece.entry.clone(),
                                msa: piece.msa.clone(),
                                kind: piece.kind,
                                position: piece.position,
                                ops,
                                sem_source: sem.source,
                                ambiguous,
                                pos_transition,
                                is_circumfix_pair_secondary: false,
                            })
                            .collect();
                        per_piece_choices.push(choices);
                        continue;
                    }
                }
                let label = piece
                    .gloss
                    .as_deref()
                    .or_else(|| senses_of(lexicon, piece).first().map(|s| s.gloss.as_str()));
                let Some(label) = label else {
                    #[cfg(not(target_family = "wasm"))]
                    {
                        n_unmapped_tags += 1;
                    }
                    pre_missing.push(PreMissing {
                        place: piece.place,
                        why: Why::NoGloss,
                        error_reason: ErrorReason::MissingFwGloss,
                        sem_source: None,
                        note: None,
                        marker: None,
                    });
                    continue;
                };
                match known_pos.and_then(|pos| parse_label(label, Some(pos))) {
                    Some(ops) => per_piece_choices.push(vec![NodePieceInput {
                        place: piece.place,
                        entry: piece.entry.clone(),
                        msa: piece.msa.clone(),
                        kind: piece.kind,
                        position: piece.position,
                        ops,
                        sem_source: SemOpSource::StdTag,
                        ambiguous: false,
                        pos_transition: Default::default(),
                        is_circumfix_pair_secondary: false,
                    }]),
                    None => {
                        let (why, err, src) = if known_pos.is_none() {
                            (Why::NotComposed, ErrorReason::UnsupportedDerivation, None)
                        } else {
                            #[cfg(not(target_family = "wasm"))]
                            {
                                n_unmapped_tags += 1;
                            }
                            (
                                Why::UnknownLabel,
                                ErrorReason::UnmappedTag,
                                Some(SemOpSource::Unmapped),
                            )
                        };
                        pre_missing.push(PreMissing {
                            place: piece.place,
                            why,
                            error_reason: err,
                            sem_source: src,
                            note: Some(label.to_string()),
                            marker: Some(label.to_string()),
                        });
                    }
                }
            }
            Kind::Stem => unreachable!(),
        }
    }

    // Plain entry or POS-less complex-form cover: keep Entry source and list uncovered pieces without literal markers.
    if (saw_unaffixed_only || known_pos.is_none()) && effective_pos != PosCat::ProperNoun {
        let cleaned = gloss::clean(&head_sense.gloss);
        let text = if cleaned.is_empty() {
            head_sense.gloss.clone()
        } else {
            cleaned
        };
        let not_said: Vec<NotSaid> = pre_missing
            .iter()
            .map(|pm| NotSaid {
                piece: pm.place,
                why: pm.why,
            })
            .collect();
        let mut doubts = base_doubts.to_vec();
        if !not_said.is_empty() {
            insert_new(&mut doubts, Uncertain::NotSaid);
        }
        let want_explain = mode == TranslateMode::Explain;
        #[cfg(not(target_family = "wasm"))]
        let want_ir = mode == TranslateMode::Ir;
        let explain = want_explain.then(|| {
            build_explain(
                lexicon,
                word,
                cover,
                &repeats,
                &[],
                &pre_missing,
                &[],
                &[],
                &not_said,
                &[],
                &[],
            )
        });
        #[cfg(not(target_family = "wasm"))]
        let ir = want_ir.then(|| {
            let head = LexHead {
                entry: head_entry.to_string(),
                msa: head_msa.map(str::to_string),
                sense_id: Some(head_sense.id.clone()),
                complex_form_id: cover.entry.map(str::to_string),
                is_proper_name: false,
                root_key: stem_piece.and_then(|p| p.root.clone()),
            };
            let built = build_meaning_node(&NodeBuildInput {
                head,
                head_pos: effective_pos,
                pieces: Vec::new(),
            });
            let ir_pieces = word
                .pieces
                .iter()
                .map(|p| ir_piece_from_lexicon(lexicon, p))
                .collect();
            let tier = if not_said.is_empty() {
                RealizationTier::Tier1Direct
            } else {
                RealizationTier::Tier3Fallback
            };
            IrWay {
                n_unmapped_tags,
                n_slot_conflicts: 0,
                complex_form_id: cover.entry.map(str::to_string),
                pieces: ir_pieces,
                meaning_node: Some(built.node),
                realization_tier: Some(tier),
                concord_absorbed: built.concord_absorbed,
                build_conflicts: built.conflicts,
            }
        });
        return vec![NodeReadOutcome {
            text,
            source: Source::Entry,
            uncertain: doubts,
            not_said,
            explain,
            #[cfg(not(target_family = "wasm"))]
            ir,
            literal_fallback: None,
        }];
    }

    // Cartesian expansion capped at `MAX_AMBIGUOUS_COMBOS`.
    let mut combos: Vec<Vec<NodePieceInput>> = vec![Vec::new()];
    for choices in per_piece_choices {
        let mut next = Vec::new();
        for combo in combos {
            for choice in &choices {
                if next.len() >= MAX_AMBIGUOUS_COMBOS {
                    break;
                }
                let mut cloned = combo.clone();
                cloned.push(choice.clone());
                next.push(cloned);
            }
        }
        combos = next;
    }

    let lookup = LexiconGlossLookup {
        lexicon,
        head_entry,
        head_sense,
    };
    let head = LexHead {
        entry: head_entry.to_string(),
        msa: head_msa.map(str::to_string),
        sense_id: Some(head_sense.id.clone()),
        complex_form_id: cover.entry.map(str::to_string),
        is_proper_name: effective_pos == PosCat::ProperNoun,
        root_key: stem_piece.and_then(|p| p.root.clone()),
    };

    let want_explain = mode == TranslateMode::Explain;
    #[cfg(not(target_family = "wasm"))]
    let want_ir = mode == TranslateMode::Ir;

    let mut evaluated: Vec<(bool, NodeReadOutcome)> = Vec::with_capacity(combos.len());
    for node_pieces in combos {
        let built = build_meaning_node(&NodeBuildInput {
            head: head.clone(),
            head_pos: effective_pos,
            pieces: node_pieces.clone(),
        });
        let realized = realize_node(&built.node, &lookup, lexicon.exceptions());

        let mut all_concord: Vec<ConcordNote> = built.concord_absorbed.clone();
        all_concord.extend(realized.concord_absorbed.iter().cloned());

        let mut tier = realized.tier;
        if !built.conflicts.is_empty()
            || !built.unsupported_pieces.is_empty()
            || !built.deriv_depth_exceeded.is_empty()
            || !pre_missing.is_empty()
        {
            tier = RealizationTier::Tier3Fallback;
        } else if tier < RealizationTier::Tier2Transparent && !all_concord.is_empty() {
            tier = RealizationTier::Tier2Transparent;
        }

        let mut not_said: Vec<NotSaid> = Vec::new();
        for pm in &pre_missing {
            insert_new(
                &mut not_said,
                NotSaid {
                    piece: pm.place,
                    why: pm.why,
                },
            );
        }
        for &(place, _) in &built.unsupported_pieces {
            insert_new(
                &mut not_said,
                NotSaid {
                    piece: place,
                    why: Why::NotComposed,
                },
            );
        }
        for &place in &built.deriv_depth_exceeded {
            insert_new(
                &mut not_said,
                NotSaid {
                    piece: place,
                    why: Why::NotComposed,
                },
            );
        }
        let mut fallback_reasons: Vec<String> = Vec::new();
        for u in &realized.unconsumed {
            if let Some(place) = u.piece {
                insert_new(
                    &mut not_said,
                    NotSaid {
                        piece: place,
                        why: Why::NotComposed,
                    },
                );
            } else {
                fallback_reasons.push(u.reason.clone());
            }
        }
        // Preserve unattributed Tier 3 fallbacks so `notSaid` and `explain` never go silently empty.
        let mut literal_fallback: Option<Vec<NotSaid>> = None;
        if !fallback_reasons.is_empty() && not_said.is_empty() {
            let mood = match &built.node {
                crate::meaning_node::MeaningNode::Clause(c)
                    if built.conflicts.is_empty() && pre_missing.is_empty() =>
                {
                    c.tam.mood
                }
                _ => None,
            };
            let is_mood_mismatch = matches!(
                mood,
                Some(
                    crate::meaning_node::CoreMood::Imperative
                        | crate::meaning_node::CoreMood::Infinitive
                )
            );
            if is_mood_mismatch {
                let incompat: Vec<NotSaid> = node_pieces
                    .iter()
                    .filter(|np| {
                        np.ops.iter().any(|op| {
                            matches!(
                                op,
                                pg_grammar_model::sem_op::SemOp::Tense { .. }
                                    | pg_grammar_model::sem_op::SemOp::Aspect { .. }
                                    | pg_grammar_model::sem_op::SemOp::Question
                                    | pg_grammar_model::sem_op::SemOp::Mood {
                                        value: pg_grammar_model::sem_op::SemMood::Interrogative
                                    }
                            ) || matches!(
                                op,
                                pg_grammar_model::sem_op::SemOp::Person { value, .. }
                                    if !(mood == Some(crate::meaning_node::CoreMood::Imperative)
                                        && *value == pg_grammar_model::sem_op::SemPerson::Second)
                            )
                        })
                    })
                    .map(|np| NotSaid {
                        piece: np.place,
                        why: Why::NotComposed,
                    })
                    .collect();
                for &ns in &incompat {
                    insert_new(&mut not_said, ns);
                }
                if !incompat.is_empty() {
                    literal_fallback = Some(incompat);
                }
            }
            if not_said.is_empty() {
                if !node_pieces.is_empty() {
                    for np in &node_pieces {
                        insert_new(
                            &mut not_said,
                            NotSaid {
                                piece: np.place,
                                why: Why::NotComposed,
                            },
                        );
                    }
                } else if let Some(stem) = stem_piece {
                    insert_new(
                        &mut not_said,
                        NotSaid {
                            piece: stem.place,
                            why: Why::NotComposed,
                        },
                    );
                }
            }
        }

        let mut doubts = base_doubts.to_vec();
        if any_ambiguous {
            insert_new(&mut doubts, Uncertain::Ambiguous);
        }
        if !built.conflicts.is_empty() {
            insert_new(&mut doubts, Uncertain::Tie);
        }
        if tier == RealizationTier::Tier3Fallback {
            insert_new(&mut doubts, Uncertain::NotSaid);
            insert_new(&mut doubts, Uncertain::Literal);
        }

        let is_fallback = tier == RealizationTier::Tier3Fallback;
        let (text, source) = if is_fallback {
            let mut text = if realized.text.is_empty() {
                head_sense.gloss.replace(' ', ".")
            } else {
                realized.text.replace(' ', "-")
            };
            for missed in &not_said {
                let Some(p) = word.pieces.iter().find(|p| p.place == missed.piece) else {
                    continue;
                };
                let pre_marker = pre_missing
                    .iter()
                    .find(|pm| pm.place == missed.piece)
                    .and_then(|pm| pm.marker.as_deref());
                let label = pre_marker
                    .or(p.gloss.as_deref())
                    .or_else(|| {
                        lexicon
                            .senses(lexicon.entry_of(&p.entry, &p.msa), Some(&p.msa))
                            .first()
                            .map(|s| s.gloss.as_str())
                    })
                    .filter(|g| !g.is_empty());
                let marker = match label {
                    Some(g) => format!("[{}]", g.replace(' ', ".")),
                    None => "[?]".to_string(),
                };
                text.push('-');
                text.push_str(&marker);
            }
            (text, Source::Literal)
        } else if !saw_non_stem {
            (realized.text, Source::Entry)
        } else {
            (realized.text, Source::Composed)
        };

        let explain = want_explain.then(|| {
            build_explain(
                lexicon,
                word,
                cover,
                &repeats,
                &node_pieces,
                &pre_missing,
                &built.conflicts,
                &all_concord,
                &not_said,
                &fallback_reasons,
                &built.unsupported_pieces,
            )
        });

        #[cfg(not(target_family = "wasm"))]
        let ir = want_ir.then(|| {
            let ir_pieces: Vec<IrPiece> = word
                .pieces
                .iter()
                .map(|piece| {
                    if let Some(np) = node_pieces.iter().find(|np| np.place == piece.place) {
                        IrPiece {
                            piece: piece.place,
                            entry: piece.entry.clone(),
                            msa: piece.msa.clone(),
                            kind: kind_str(piece.kind),
                            sem_ops: np.ops.clone(),
                            source: sem_source_str(np.sem_source),
                            ambiguous: np.ambiguous,
                        }
                    } else {
                        ir_piece_from_lexicon(lexicon, piece)
                    }
                })
                .collect();
            IrWay {
                n_unmapped_tags: n_unmapped_tags + built.unsupported_pieces.len(),
                n_slot_conflicts: built.conflicts.len(),
                complex_form_id: cover.entry.map(str::to_string),
                pieces: ir_pieces,
                meaning_node: Some(built.node),
                realization_tier: Some(tier),
                concord_absorbed: all_concord,
                build_conflicts: built.conflicts,
            }
        });

        evaluated.push((
            !is_fallback,
            NodeReadOutcome {
                text,
                source,
                uncertain: doubts,
                not_said,
                explain,
                #[cfg(not(target_family = "wasm"))]
                ir,
                literal_fallback,
            },
        ));
    }

    // Keep only valid alternatives when at least one ambiguous SemOp alternative succeeded.
    if evaluated.iter().any(|(ok, _)| *ok) && evaluated.iter().any(|(ok, _)| !*ok) {
        evaluated
            .into_iter()
            .filter_map(|(ok, outcome)| ok.then_some(outcome))
            .collect()
    } else {
        evaluated.into_iter().map(|(_, outcome)| outcome).collect()
    }
}

#[allow(clippy::too_many_arguments)]
fn build_explain(
    lexicon: &Lexicon,
    word: &Word,
    cover: &Cover,
    repeats: &[usize],
    node_pieces: &[NodePieceInput],
    pre_missing: &[PreMissing],
    conflicts: &[crate::meaning_node::BuildConflict],
    all_concord: &[ConcordNote],
    not_said: &[NotSaid],
    fallback_reasons: &[String],
    unsupported_pieces: &[(usize, pg_grammar_model::sem_op::SemOp)],
) -> ReadingExplain {
    let fallback_note = (!fallback_reasons.is_empty()).then(|| fallback_reasons.join("; "));
    let mut pieces = Vec::with_capacity(word.pieces.len());
    let mut ties = Vec::new();
    if cover.tie && !cover.tie_entries.is_empty() {
        ties.push(ExplainTie {
            kind: TieKind::ComplexForm,
            items: cover.tie_entries.clone(),
            reason: "multiple complex-form entries cover the same pieces".to_string(),
        });
    }
    if word.order_in_doubt(cover) {
        ties.push(ExplainTie {
            kind: TieKind::AffixOrder,
            items: word
                .pieces
                .iter()
                .filter(|p| p.kind == Kind::Derivational)
                .map(|p| format!("piece:{}", p.place))
                .collect(),
            reason: "derivational affixes appear on both sides of the stem".to_string(),
        });
    }
    for conflict in conflicts {
        let mut items = vec![
            format!("piece:{}", conflict.piece_a),
            conflict.msa_a.clone(),
        ];
        if let Some(pb) = conflict.piece_b {
            items.push(format!("piece:{pb}"));
        }
        if let Some(ref mb) = conflict.msa_b {
            items.push(mb.clone());
        }
        ties.push(ExplainTie {
            kind: TieKind::SlotConflict,
            items,
            reason: conflict.detail.clone(),
        });
    }
    for np in node_pieces {
        if np.ambiguous {
            ties.push(ExplainTie {
                kind: TieKind::AmbiguousTag,
                items: vec![format!("piece:{}", np.place), np.msa.clone()],
                reason: "label has multiple candidate SemOp readings".to_string(),
            });
        }
    }

    for (i, piece) in word.pieces.iter().enumerate() {
        let src = lexicon
            .msa_sem_ops(&piece.msa)
            .map(|s| sem_source_str(s.source).to_string());
        if cover.covered.contains(&i) {
            pieces.push(ExplainPiece {
                piece: piece.place,
                entry: piece.entry.clone(),
                msa: piece.msa.clone(),
                outcome: PieceOutcome::CoveredByEntry,
                sem_op_source: src,
                drop_reason: None,
                not_said_why: None,
                error_reason: None,
                covered_by_entry: cover.entry.map(str::to_string),
                note: None,
            });
            continue;
        }
        if repeats.contains(&i) {
            pieces.push(ExplainPiece {
                piece: piece.place,
                entry: piece.entry.clone(),
                msa: piece.msa.clone(),
                outcome: PieceOutcome::Dropped,
                sem_op_source: src,
                drop_reason: Some(DropReason::Repeated),
                not_said_why: None,
                error_reason: None,
                covered_by_entry: None,
                note: None,
            });
            continue;
        }
        if let Some(pm) = pre_missing.iter().find(|pm| pm.place == piece.place) {
            pieces.push(ExplainPiece {
                piece: piece.place,
                entry: piece.entry.clone(),
                msa: piece.msa.clone(),
                outcome: PieceOutcome::NotSaid,
                sem_op_source: pm.sem_source.map(|s| sem_source_str(s).to_string()).or(src),
                drop_reason: None,
                not_said_why: Some(pm.why),
                error_reason: Some(pm.error_reason),
                covered_by_entry: None,
                note: pm.note.clone(),
            });
            continue;
        }
        let is_not_said = not_said.iter().any(|n| n.piece == piece.place);
        let is_concord = all_concord.iter().any(|c| c.piece == Some(piece.place));
        let has_conflict = conflicts
            .iter()
            .any(|c| c.piece_a == piece.place || c.piece_b == Some(piece.place));
        let is_ambiguous = node_pieces
            .iter()
            .any(|np| np.place == piece.place && np.ambiguous);
        let is_unsupported = unsupported_pieces.iter().any(|(p, _)| *p == piece.place);
        if piece.kind == Kind::Stem && !is_not_said && !has_conflict && !is_ambiguous {
            pieces.push(ExplainPiece {
                piece: piece.place,
                entry: piece.entry.clone(),
                msa: piece.msa.clone(),
                outcome: PieceOutcome::Said,
                sem_op_source: None,
                drop_reason: None,
                not_said_why: None,
                error_reason: None,
                covered_by_entry: None,
                note: Some("stem".to_string()),
            });
            continue;
        }
        let (outcome, not_said_why, error_reason) = if is_not_said {
            let err = if piece.kind == Kind::Derivational {
                ErrorReason::UnsupportedDerivation
            } else if is_unsupported {
                ErrorReason::UnmappedTag
            } else {
                ErrorReason::UnsupportedDerivation
            };
            (PieceOutcome::NotSaid, Some(Why::NotComposed), Some(err))
        } else if is_concord {
            (PieceOutcome::TransparentConcord, None, None)
        } else if has_conflict {
            (PieceOutcome::Said, None, Some(ErrorReason::SlotConflict))
        } else if is_ambiguous {
            (PieceOutcome::Said, None, Some(ErrorReason::AmbiguousTag))
        } else {
            (PieceOutcome::Said, None, None)
        };
        pieces.push(ExplainPiece {
            piece: piece.place,
            entry: piece.entry.clone(),
            msa: piece.msa.clone(),
            outcome,
            sem_op_source: src,
            drop_reason: None,
            not_said_why,
            error_reason,
            covered_by_entry: None,
            note: is_not_said.then(|| fallback_note.clone()).flatten(),
        });
    }

    ReadingExplain { pieces, ties }
}
