//! End-to-end `MeaningNode` realization path used by `readings::read`.

use pg_grammar_model::sem_op::SemOpSource;

#[cfg(not(target_family = "wasm"))]
use crate::ir_export::{ir_piece_from_lexicon, kind_str, IrPiece, IrWay};
use crate::lexicon::{Lexicon, Sense};
use crate::matching::{Cover, Word};
use crate::meaning_node::{
    ConcordNote, GlossLookup, LexHead, NodeBuildInput, NodePieceInput, PosCat, RealizationTier,
};
use crate::node_builder::build_meaning_node;
use crate::readings::{
    sem_source_str, DropReason, ErrorReason, ExplainPiece, ExplainTie, NotSaid, PieceOutcome,
    ReadingExplain, Source, TieKind, TranslateMode, Uncertain, Why,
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

/// Returns true when `word` under `cover` should flow through `build_meaning_node` -> `realize_node`.
pub(crate) fn can_use_node_pipeline(
    lexicon: &Lexicon,
    word: &Word,
    cover: &Cover,
    head_pos: Option<PosCat>,
) -> bool {
    let Some(pos) = head_pos else {
        return false;
    };
    if pos == PosCat::Other {
        return false;
    }
    let repeats: Vec<usize> = word.repeats().collect();
    let secondaries = word.circumfix_secondaries();
    let mut saw_affix = false;
    for (i, piece) in word.pieces.iter().enumerate() {
        if cover.covered.contains(&i) || repeats.contains(&i) {
            continue;
        }
        if piece.kind == Kind::Stem {
            if piece.infl_type.is_some() {
                // Irregular stem variants with added labels stay on `meaning_to_node` -> `realize_node`.
                return false;
            }
            if cover.entry.is_some() {
                return false;
            }
            continue;
        }
        if piece.gloss.is_some() {
            // Runtime-supplied gloss overrides stay on the legacy `Meaning` path.
            return false;
        }
        if secondaries.contains(&i) {
            saw_affix = true;
            continue;
        }
        match piece.kind {
            Kind::Inflectional => {
                if !lexicon.msa_sem_ops(&piece.msa).is_some_and(|s| {
                    s.source != SemOpSource::Unmapped && !s.alternatives.is_empty()
                }) {
                    return false;
                }
                saw_affix = true;
            }
            Kind::Derivational => {
                if !has_node_ops(lexicon, piece) {
                    return false;
                }
                saw_affix = true;
            }
            Kind::Unclassified => return false,
            Kind::Stem => unreachable!(),
        }
    }
    pos == PosCat::ProperNoun || saw_affix
}

pub(crate) struct NodeReadOutcome {
    pub text: String,
    pub source: Source,
    pub uncertain: Vec<Uncertain>,
    pub not_said: Vec<NotSaid>,
    pub explain: Option<ReadingExplain>,
    #[cfg(not(target_family = "wasm"))]
    pub ir: Option<IrWay>,
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn read_via_node(
    lexicon: &Lexicon,
    word: &Word,
    cover: &Cover,
    head_entry: &str,
    head_msa: Option<&str>,
    head_sense: &Sense,
    head_pos: PosCat,
    base_doubts: &[Uncertain],
    mode: TranslateMode,
) -> Vec<NodeReadOutcome> {
    let repeats: Vec<usize> = word.repeats().collect();
    let secondaries = word.circumfix_secondaries();
    let stem_piece = word.pieces.iter().find(|p| p.kind == Kind::Stem);

    let mut per_piece_choices: Vec<Vec<NodePieceInput>> = Vec::new();
    let mut any_ambiguous = false;
    let mut active_indices: Vec<usize> = Vec::new();

    for (i, piece) in word.pieces.iter().enumerate() {
        if cover.covered.contains(&i) || repeats.contains(&i) || piece.kind == Kind::Stem {
            continue;
        }
        active_indices.push(i);
        let is_secondary = secondaries.contains(&i);
        let sem = lexicon.msa_sem_ops(&piece.msa);
        let sem_source = sem.map_or(SemOpSource::Unmapped, |s| s.source);
        let pos_transition = lexicon.msa_pos_transition(&piece.msa);
        let ambiguous = sem.is_some_and(|s| s.ambiguous || s.alternatives.len() > 1);
        if ambiguous {
            any_ambiguous = true;
        }
        let alts: Vec<Vec<_>> = match sem {
            Some(s) if !s.alternatives.is_empty() && !is_secondary => s.alternatives.clone(),
            _ => vec![Vec::new()],
        };
        let choices = alts
            .into_iter()
            .map(|ops| NodePieceInput {
                place: piece.place,
                entry: piece.entry.clone(),
                msa: piece.msa.clone(),
                kind: piece.kind,
                position: piece.position,
                ops,
                sem_source,
                ambiguous,
                pos_transition,
                is_circumfix_pair_secondary: is_secondary,
            })
            .collect();
        per_piece_choices.push(choices);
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

    let has_non_stem = !active_indices.is_empty();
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
        is_proper_name: head_pos == PosCat::ProperNoun,
        root_key: stem_piece.and_then(|p| p.root.clone()),
    };

    let want_explain = mode == TranslateMode::Explain;
    #[cfg(not(target_family = "wasm"))]
    let want_ir = mode == TranslateMode::Ir;

    let mut outcomes = Vec::with_capacity(combos.len());
    for node_pieces in combos {
        let built = build_meaning_node(&NodeBuildInput {
            head: head.clone(),
            head_pos,
            pieces: node_pieces.clone(),
        });
        let realized = realize_node(&built.node, &lookup, lexicon.exceptions());

        let mut all_concord: Vec<ConcordNote> = built.concord_absorbed.clone();
        all_concord.extend(realized.concord_absorbed.iter().cloned());

        let mut tier = realized.tier;
        if !built.conflicts.is_empty()
            || !built.unsupported_pieces.is_empty()
            || !built.deriv_depth_exceeded.is_empty()
        {
            tier = RealizationTier::Tier3Fallback;
        } else if tier < RealizationTier::Tier2Transparent && !all_concord.is_empty() {
            tier = RealizationTier::Tier2Transparent;
        }

        let mut not_said: Vec<NotSaid> = Vec::new();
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
        if !fallback_reasons.is_empty() && not_said.is_empty() {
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

        let (text, source) = if tier == RealizationTier::Tier3Fallback {
            let mut text = if realized.text.is_empty() {
                head_sense.gloss.replace(' ', ".")
            } else {
                realized.text.replace(' ', "-")
            };
            for missed in &not_said {
                if let Some(p) = word.pieces.iter().find(|p| p.place == missed.piece) {
                    let label = lexicon
                        .senses(lexicon.entry_of(&p.entry, &p.msa), Some(&p.msa))
                        .first()
                        .map(|s| s.gloss.as_str())
                        .filter(|g| !g.is_empty());
                    let marker = match label {
                        Some(g) => format!("[{}]", g.replace(' ', ".")),
                        None => "[?]".to_string(),
                    };
                    text.push('-');
                    text.push_str(&marker);
                }
            }
            (text, Source::Literal)
        } else if !has_non_stem {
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
                &built,
                &all_concord,
                &not_said,
                &fallback_reasons,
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
                n_unmapped_tags: built.unsupported_pieces.len(),
                n_slot_conflicts: built.conflicts.len(),
                complex_form_id: cover.entry.map(str::to_string),
                pieces: ir_pieces,
                meaning_node: Some(built.node),
                realization_tier: Some(tier),
                concord_absorbed: all_concord,
                build_conflicts: built.conflicts,
            }
        });

        outcomes.push(NodeReadOutcome {
            text,
            source,
            uncertain: doubts,
            not_said,
            explain,
            #[cfg(not(target_family = "wasm"))]
            ir,
        });
    }
    outcomes
}

#[allow(clippy::too_many_arguments)]
fn build_explain(
    lexicon: &Lexicon,
    word: &Word,
    cover: &Cover,
    repeats: &[usize],
    node_pieces: &[NodePieceInput],
    built: &crate::meaning_node::NodeBuildOutput,
    all_concord: &[ConcordNote],
    not_said: &[NotSaid],
    fallback_reasons: &[String],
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
    for conflict in &built.conflicts {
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
        if piece.kind == Kind::Stem {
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
        let is_not_said = not_said.iter().any(|n| n.piece == piece.place);
        let is_concord = all_concord.iter().any(|c| c.piece == Some(piece.place));
        let has_conflict = built
            .conflicts
            .iter()
            .any(|c| c.piece_a == piece.place || c.piece_b == Some(piece.place));
        let is_ambiguous = node_pieces
            .iter()
            .any(|np| np.place == piece.place && np.ambiguous);
        let (outcome, not_said_why, error_reason) = if is_not_said {
            (
                PieceOutcome::NotSaid,
                Some(Why::NotComposed),
                Some(ErrorReason::UnsupportedDerivation),
            )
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
