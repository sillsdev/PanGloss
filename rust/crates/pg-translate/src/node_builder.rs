//! Gloss-independent builder converting compiled `SemOp` pieces into a `MeaningNode`.

use pg_grammar_model::sem_op::{
    SemAspect, SemCase, SemClauseLink, SemClusivity, SemDefiniteness, SemDegree, SemDerivOp,
    SemGender, SemMood, SemNumber, SemOp, SemPerson, SemRole, SemTense, SemVoiceFocus,
};

use crate::derive_realize::{MAX_DERIV_DEPTH, MAX_VALENCY_PLUS_DERIV};
use crate::meaning_node::{
    ArgSlot, Arguments, BuildConflict, ClauseNode, ConcordNote, ConflictKind, CoreMood,
    DerivationOp, EvidOp, LexHead, MeaningNode, ModHead, ModalOp, ModifierNode, NodeBuildInput,
    NodeBuildOutput, NodePieceInput, NomHead, NominalNode, PersonSpec, Pivot, PosCat, Predicate,
    TamPol, ValencyOp, WrapOp,
};
use crate::{Kind, Position};

#[derive(Clone)]
struct SlotMark<T> {
    value: T,
    piece: usize,
    msa: String,
}

#[derive(Default)]
struct PersonMarks {
    person: Option<SlotMark<SemPerson>>,
    number: Option<SlotMark<SemNumber>>,
    gender: Option<SlotMark<SemGender>>,
    clusivity: Option<SlotMark<SemClusivity>>,
    /// True when the person was supplied with `SemRole::Unspecified`.
    bare_piece: Option<(usize, String)>,
}

impl PersonMarks {
    fn is_empty(&self) -> bool {
        self.person.is_none()
            && self.number.is_none()
            && self.gender.is_none()
            && self.clusivity.is_none()
    }

    fn first_origin(&self) -> Option<(usize, &str)> {
        self.person
            .as_ref()
            .map(|m| (m.piece, m.msa.as_str()))
            .or_else(|| self.number.as_ref().map(|m| (m.piece, m.msa.as_str())))
            .or_else(|| self.gender.as_ref().map(|m| (m.piece, m.msa.as_str())))
            .or_else(|| self.clusivity.as_ref().map(|m| (m.piece, m.msa.as_str())))
    }

    fn to_spec(&self) -> PersonSpec {
        let mut number = self.number.as_ref().map(|m| m.value);
        let clusivity = self.clusivity.as_ref().map(|m| m.value);
        if clusivity.is_some() && number.is_none() {
            number = Some(SemNumber::Plural);
        }
        PersonSpec {
            person: self.person.as_ref().map(|m| m.value),
            number,
            gender: self.gender.as_ref().map(|m| m.value),
            clusivity,
        }
    }
}

#[derive(Default)]
struct LayerMarks {
    tense: Option<SlotMark<SemTense>>,
    pivot: Option<SlotMark<Pivot>>,
    mood: Option<SlotMark<CoreMood>>,
    definiteness: Option<SlotMark<SemDefiniteness>>,
    degree: Option<SlotMark<SemDegree>>,
    nom_number: Option<SlotMark<SemNumber>>,
    loose_number: Option<SlotMark<SemNumber>>,
    loose_clusivity: Option<SlotMark<SemClusivity>>,
    actor: PersonMarks,
    patient: PersonMarks,
    recipient: PersonMarks,
    owner: PersonMarks,
    negated: Option<(usize, String)>,
    question: Option<(usize, String)>,
    inverse: Option<(usize, String)>,
    possessive_mark: Option<(usize, String)>,
    cases: Vec<(SemCase, usize, String)>,
    aspects: Vec<(SemAspect, usize, String)>,
}

struct BuildState {
    conflicts: Vec<BuildConflict>,
    concord: Vec<ConcordNote>,
    unsupported: Vec<(usize, SemOp)>,
    deriv_depth_exceeded: Vec<usize>,
    cat_deriv_depth: usize,
}

impl BuildState {
    fn new() -> Self {
        Self {
            conflicts: Vec::new(),
            concord: Vec::new(),
            unsupported: Vec::new(),
            deriv_depth_exceeded: Vec::new(),
            cat_deriv_depth: 0,
        }
    }

    fn note_concord(&mut self, piece: Option<usize>, reason: impl Into<String>) {
        self.concord.push(ConcordNote {
            piece,
            reason: reason.into(),
        });
    }

    fn note_extended_exponent(&mut self, piece: usize) {
        self.note_concord(Some(piece), "extended exponent");
    }

    fn set_slot<T: PartialEq + std::fmt::Debug>(
        &mut self,
        slot: &mut Option<SlotMark<T>>,
        value: T,
        piece: usize,
        msa: &str,
        label: &str,
    ) {
        match slot {
            None => {
                *slot = Some(SlotMark {
                    value,
                    piece,
                    msa: msa.to_string(),
                });
            }
            Some(existing) if existing.value == value => {
                if existing.piece != piece {
                    self.note_extended_exponent(piece);
                }
            }
            Some(existing) => {
                self.conflicts.push(BuildConflict {
                    kind: ConflictKind::SlotValueMismatch,
                    layer_path: "root".to_string(),
                    piece_a: existing.piece,
                    msa_a: existing.msa.clone(),
                    piece_b: Some(piece),
                    msa_b: Some(msa.to_string()),
                    detail: format!(
                        "conflicting {label} values: {:?} vs {:?}",
                        existing.value, value
                    ),
                });
            }
        }
    }

    fn push_conflict(
        &mut self,
        kind: ConflictKind,
        piece_a: usize,
        msa_a: &str,
        piece_b: Option<(usize, &str)>,
        detail: impl Into<String>,
    ) {
        self.conflicts.push(BuildConflict {
            kind,
            layer_path: "root".to_string(),
            piece_a,
            msa_a: msa_a.to_string(),
            piece_b: piece_b.map(|(p, _)| p),
            msa_b: piece_b.map(|(_, m)| m.to_string()),
            detail: detail.into(),
        });
    }

    fn prefix_conflict_paths(&mut self, prefix: &str) {
        for conflict in &mut self.conflicts {
            if conflict.layer_path == "root" {
                conflict.layer_path = prefix.to_string();
            } else {
                conflict.layer_path = format!("{prefix}.{}", conflict.layer_path);
            }
        }
    }
}

fn is_inner_deriv(piece: &NodePieceInput) -> bool {
    if piece.is_circumfix_pair_secondary {
        return false;
    }
    if piece.kind == Kind::Derivational {
        return true;
    }
    piece.ops.iter().any(|&op| match op {
        SemOp::Deriv { value } => !(value == SemDerivOp::Inf && piece.kind == Kind::Inflectional),
        SemOp::ClauseLink {
            value: SemClauseLink::Rel,
        } => true,
        _ => false,
    })
}

/// Orders prefixes right-to-left and suffixes/unpositioned left-to-right, keeping same-side non-derivation runs contiguous.
fn order_inside_out(pieces: &[NodePieceInput]) -> Vec<&NodePieceInput> {
    let mut prefixes: Vec<&NodePieceInput> = pieces
        .iter()
        .filter(|p| p.position == Some(Position::Prefix))
        .collect();
    prefixes.sort_by_key(|a| std::cmp::Reverse(a.place));

    let mut rest: Vec<&NodePieceInput> = pieces
        .iter()
        .filter(|p| p.position != Some(Position::Prefix))
        .collect();
    rest.sort_by_key(|a| a.place);

    let mut out = Vec::with_capacity(pieces.len());
    let (mut pi, mut ri) = (0, 0);
    while pi < prefixes.len() && ri < rest.len() {
        let p_next = prefixes[pi..].iter().position(|p| is_inner_deriv(p));
        let r_next = rest[ri..].iter().position(|p| is_inner_deriv(p));
        match (p_next, r_next) {
            (Some(pd), None) => {
                out.extend_from_slice(&prefixes[pi..=pi + pd]);
                pi += pd + 1;
            }
            (None, Some(rd)) => {
                out.extend_from_slice(&rest[ri..=ri + rd]);
                ri += rd + 1;
            }
            (Some(pd), Some(rd)) => {
                if pd > 0 || rd == 0 {
                    out.extend_from_slice(&prefixes[pi..=pi + pd]);
                    pi += pd + 1;
                } else {
                    out.extend_from_slice(&rest[ri..=ri + rd]);
                    ri += rd + 1;
                }
            }
            (None, None) => {
                out.extend_from_slice(&prefixes[pi..]);
                out.extend_from_slice(&rest[ri..]);
                return out;
            }
        }
    }
    out.extend_from_slice(&prefixes[pi..]);
    out.extend_from_slice(&rest[ri..]);
    out
}

pub(super) fn initial_node(head: LexHead, head_pos: PosCat) -> MeaningNode {
    let mut head = head;
    if head_pos == PosCat::ProperNoun {
        head.is_proper_name = true;
    }
    match head_pos {
        PosCat::Verb => MeaningNode::Clause(ClauseNode {
            pred: Box::new(Predicate::Lex { head }),
            pivot: Pivot::Actor,
            args: Arguments::default(),
            tam: TamPol::default(),
            loose_number: None,
            loose_clusivity: None,
        }),
        PosCat::Noun | PosCat::ProperNoun | PosCat::Numeral | PosCat::Other => {
            MeaningNode::Nominal(NominalNode {
                head: Box::new(NomHead::Lex { head }),
                definiteness: None,
                number: None,
                owner: None,
                cases: Vec::new(),
                possessive_mark: false,
                loose_clusivity: None,
            })
        }
        PosCat::Adjective | PosCat::Adverb => MeaningNode::Modifier(ModifierNode {
            head: Box::new(ModHead::Lex { head }),
            degree: None,
            adverbial: head_pos == PosCat::Adverb,
        }),
    }
}

fn node_pos_cat(node: &MeaningNode) -> PosCat {
    match node {
        MeaningNode::Clause(_) => PosCat::Verb,
        MeaningNode::Nominal(n) => match n.head.as_ref() {
            NomHead::Lex { head } if head.is_proper_name => PosCat::ProperNoun,
            _ => PosCat::Noun,
        },
        MeaningNode::Modifier(m) => {
            if m.adverbial {
                PosCat::Adverb
            } else {
                PosCat::Adjective
            }
        }
        MeaningNode::Wrap { inner, .. } => node_pos_cat(inner),
    }
}

fn is_valency_deriv(op: SemDerivOp) -> Option<ValencyOp> {
    match op {
        SemDerivOp::Caus => Some(ValencyOp::Causative),
        SemDerivOp::Appl => Some(ValencyOp::Applicative),
        SemDerivOp::Recp => Some(ValencyOp::Reciprocal),
        SemDerivOp::Refl => Some(ValencyOp::Reflexive),
        SemDerivOp::Pass => Some(ValencyOp::Passive),
        _ => None,
    }
}

fn is_wrap_deriv(op: SemDerivOp) -> Option<WrapOp> {
    match op {
        SemDerivOp::Redup => Some(WrapOp::Redup),
        SemDerivOp::Pluractional => Some(WrapOp::Pluractional),
        SemDerivOp::Deic => Some(WrapOp::Deictic),
        SemDerivOp::Hon => Some(WrapOp::Honorific),
        _ => None,
    }
}

fn is_boundary_op(op: SemOp, piece: &NodePieceInput, current_cat: PosCat) -> bool {
    match op {
        SemOp::Deriv { value } => {
            if is_valency_deriv(value).is_some() || is_wrap_deriv(value).is_some() {
                false
            } else {
                !(value == SemDerivOp::Inf && piece.kind == Kind::Inflectional)
            }
        }
        SemOp::ClauseLink {
            value: SemClauseLink::Rel,
        } => matches!(
            current_cat,
            PosCat::Noun | PosCat::ProperNoun | PosCat::Numeral
        ),
        _ => false,
    }
}

fn has_pos_shift(piece: &NodePieceInput) -> bool {
    piece.kind == Kind::Derivational
        && piece.pos_transition.to.is_some()
        && !piece.ops.iter().any(|op| {
            matches!(
                op,
                SemOp::Deriv { .. }
                    | SemOp::ClauseLink {
                        value: SemClauseLink::Rel
                    }
            )
        })
}

/// One queued operator entry with its originating piece metadata.
struct QueuedOp<'a> {
    op: SemOp,
    piece: usize,
    msa: &'a str,
    kind: Kind,
    transition: crate::meaning_node::MsaPosTransition,
}

/// Builds a gloss-independent `MeaningNode` tree from ordered piece metadata and `SemOp`s.
pub(crate) fn build_meaning_node(input: &NodeBuildInput) -> NodeBuildOutput {
    let mut state = BuildState::new();
    let ordered = order_inside_out(&input.pieces);
    let mut node = initial_node(input.head.clone(), input.head_pos);
    let mut current_ops: Vec<QueuedOp<'_>> = Vec::new();
    let mut pending_wraps: Vec<(WrapOp, Option<usize>)> = Vec::new();

    for piece in ordered {
        if piece.is_circumfix_pair_secondary {
            state.note_extended_exponent(piece.place);
            continue;
        }
        let current_cat = node_pos_cat(&node);
        let boundary_deriv = piece
            .ops
            .iter()
            .copied()
            .find(|&op| is_boundary_op(op, piece, current_cat));

        if let Some(boundary_op) = boundary_deriv {
            // Apply all inner inflectional/valence ops strictly closer to the stem first.
            node = apply_segment(node, &current_ops, &mut pending_wraps, &mut state);
            current_ops.clear();
            node = apply_wraps(node, &mut pending_wraps, &mut state);

            // Transition to the new outer node via the category-changing op.
            node = apply_boundary_op(
                node,
                boundary_op,
                piece.place,
                &piece.msa,
                piece.pos_transition,
                &mut state,
            );

            // Any remaining non-boundary ops in this same portmanteau piece attach to the NEW outer node.
            for &op in &piece.ops {
                if op == boundary_op {
                    continue;
                }
                if is_boundary_op(op, piece, node_pos_cat(&node)) {
                    node = apply_boundary_op(
                        node,
                        op,
                        piece.place,
                        &piece.msa,
                        piece.pos_transition,
                        &mut state,
                    );
                } else {
                    current_ops.push(QueuedOp {
                        op,
                        piece: piece.place,
                        msa: &piece.msa,
                        kind: piece.kind,
                        transition: piece.pos_transition,
                    });
                }
            }
            continue;
        }

        if has_pos_shift(piece) {
            if let Some(to) = piece.pos_transition.to {
                node = apply_segment(node, &current_ops, &mut pending_wraps, &mut state);
                current_ops.clear();
                node = apply_wraps(node, &mut pending_wraps, &mut state);
                let from = piece.pos_transition.from.unwrap_or(current_cat);
                node = apply_deriv_wrap(
                    node,
                    DerivationOp::PosShift { from, to },
                    Some(to),
                    piece.place,
                    &piece.msa,
                    &mut state,
                );
            }
            for &op in &piece.ops {
                current_ops.push(QueuedOp {
                    op,
                    piece: piece.place,
                    msa: &piece.msa,
                    kind: piece.kind,
                    transition: piece.pos_transition,
                });
            }
            continue;
        }

        for &op in &piece.ops {
            current_ops.push(QueuedOp {
                op,
                piece: piece.place,
                msa: &piece.msa,
                kind: piece.kind,
                transition: piece.pos_transition,
            });
        }
    }

    node = apply_segment(node, &current_ops, &mut pending_wraps, &mut state);
    node = apply_wraps(node, &mut pending_wraps, &mut state);

    NodeBuildOutput {
        node,
        conflicts: state.conflicts,
        concord_absorbed: state.concord,
        unsupported_pieces: state.unsupported,
        deriv_depth_exceeded: state.deriv_depth_exceeded,
    }
}

fn apply_boundary_op(
    node: MeaningNode,
    op: SemOp,
    place: usize,
    msa: &str,
    transition: crate::meaning_node::MsaPosTransition,
    state: &mut BuildState,
) -> MeaningNode {
    match op {
        SemOp::Deriv {
            value: SemDerivOp::Cop,
        } => {
            state.prefix_conflict_paths("inner");
            MeaningNode::Clause(ClauseNode {
                pred: Box::new(Predicate::Copula {
                    inner: Box::new(node),
                }),
                pivot: Pivot::Actor,
                args: Arguments::default(),
                tam: TamPol::default(),
                loose_number: None,
                loose_clusivity: None,
            })
        }
        SemOp::ClauseLink {
            value: SemClauseLink::Rel,
        } => apply_deriv_wrap(
            node,
            DerivationOp::Relativizer,
            Some(PosCat::Noun),
            place,
            msa,
            state,
        ),
        SemOp::Deriv { value } => {
            let (deriv_op, default_target) = match value {
                SemDerivOp::Nmlz => (DerivationOp::Nmlz, PosCat::Noun),
                SemDerivOp::AgentNmlz => (DerivationOp::AgentNmlz, PosCat::Noun),
                SemDerivOp::InstrumentNmlz => (DerivationOp::InstrumentNmlz, PosCat::Noun),
                SemDerivOp::ActionNmlz => (DerivationOp::ActionNmlz, PosCat::Noun),
                SemDerivOp::PlaceNmlz => (DerivationOp::PlaceNmlz, PosCat::Noun),
                SemDerivOp::Vblz => (DerivationOp::Vblz, PosCat::Verb),
                SemDerivOp::Adjz => (DerivationOp::Adjz, PosCat::Adjective),
                SemDerivOp::Advz => (DerivationOp::Advz, PosCat::Adverb),
                SemDerivOp::Ptcp => (DerivationOp::Ptcp, PosCat::Adjective),
                SemDerivOp::PrsPtcp => (DerivationOp::PrsPtcp, PosCat::Adjective),
                SemDerivOp::PstPtcp => (DerivationOp::PstPtcp, PosCat::Adjective),
                SemDerivOp::Inf => (DerivationOp::Inf, PosCat::Verb),
                SemDerivOp::Dim => (DerivationOp::Dim, node_pos_cat(&node)),
                SemDerivOp::Aug => (DerivationOp::Aug, node_pos_cat(&node)),
                SemDerivOp::Ord => (DerivationOp::Ord, PosCat::Adjective),
                SemDerivOp::Priv => (DerivationOp::Priv, PosCat::Adjective),
                SemDerivOp::Assoc => (DerivationOp::Assoc, PosCat::Adjective),
                _ => {
                    state.unsupported.push((place, op));
                    return node;
                }
            };
            let target = transition.to.or(Some(default_target));
            apply_deriv_wrap(node, deriv_op, target, place, msa, state)
        }
        _ => {
            state.unsupported.push((place, op));
            node
        }
    }
}

fn apply_deriv_wrap(
    node: MeaningNode,
    op: DerivationOp,
    target: Option<PosCat>,
    place: usize,
    msa: &str,
    state: &mut BuildState,
) -> MeaningNode {
    if matches!(
        target,
        Some(
            PosCat::Verb
                | PosCat::Noun
                | PosCat::ProperNoun
                | PosCat::Numeral
                | PosCat::Adjective
                | PosCat::Adverb
        )
    ) {
        state.cat_deriv_depth += 1;
        if state.cat_deriv_depth > MAX_DERIV_DEPTH {
            state.deriv_depth_exceeded.push(place);
        }
    }
    state.prefix_conflict_paths("inner");
    match target {
        Some(PosCat::Verb) => MeaningNode::Clause(ClauseNode {
            pred: Box::new(Predicate::Derived {
                op,
                inner: Box::new(node),
                piece: place,
            }),
            pivot: Pivot::Actor,
            args: Arguments::default(),
            tam: TamPol::default(),
            loose_number: None,
            loose_clusivity: None,
        }),
        Some(PosCat::Noun | PosCat::ProperNoun | PosCat::Numeral) => {
            MeaningNode::Nominal(NominalNode {
                head: Box::new(NomHead::Derived {
                    op,
                    inner: Box::new(node),
                    piece: place,
                }),
                definiteness: None,
                number: None,
                owner: None,
                cases: Vec::new(),
                possessive_mark: false,
                loose_clusivity: None,
            })
        }
        Some(PosCat::Adjective | PosCat::Adverb) => MeaningNode::Modifier(ModifierNode {
            head: Box::new(ModHead::Derived {
                op,
                inner: Box::new(node),
                piece: place,
            }),
            degree: None,
            adverbial: target == Some(PosCat::Adverb),
        }),
        Some(PosCat::Other) | None => {
            state.push_conflict(
                ConflictKind::CategoryMismatch,
                place,
                msa,
                None,
                format!("unsupported target category for derivation {op:?}"),
            );
            node
        }
    }
}

fn apply_wraps(
    mut node: MeaningNode,
    wraps: &mut Vec<(WrapOp, Option<usize>)>,
    state: &mut BuildState,
) -> MeaningNode {
    for (op, piece) in wraps.drain(..) {
        state.prefix_conflict_paths("wrap[0].inner");
        node = MeaningNode::Wrap {
            op,
            inner: Box::new(node),
            piece,
        };
    }
    node
}

fn modal_of(mood: SemMood) -> Option<ModalOp> {
    match mood {
        SemMood::Ability => Some(ModalOp::Ability),
        SemMood::Potential => Some(ModalOp::Potential),
        SemMood::Possibility => Some(ModalOp::Possibility),
        SemMood::Obligation => Some(ModalOp::Obligation),
        SemMood::Necessity => Some(ModalOp::Necessity),
        SemMood::Permission => Some(ModalOp::Permission),
        SemMood::Prohibitive => Some(ModalOp::Prohibitive),
        SemMood::Volitive => Some(ModalOp::Volitive),
        SemMood::Dubitative => Some(ModalOp::Dubitative),
        SemMood::Speculative => Some(ModalOp::Speculative),
        _ => None,
    }
}

fn evid_of(mood: SemMood) -> Option<EvidOp> {
    match mood {
        SemMood::Evidential => Some(EvidOp::Evidential),
        SemMood::Quotative => Some(EvidOp::Quotative),
        SemMood::Reportative => Some(EvidOp::Reportative),
        SemMood::Inferential => Some(EvidOp::Inferential),
        SemMood::Deductive => Some(EvidOp::Deductive),
        SemMood::Assumptive => Some(EvidOp::Assumptive),
        SemMood::Visual => Some(EvidOp::Visual),
        SemMood::NonVisual => Some(EvidOp::NonVisual),
        SemMood::Auditory => Some(EvidOp::Auditory),
        SemMood::Sensory => Some(EvidOp::Sensory),
        SemMood::Mirative => Some(EvidOp::Mirative),
        _ => None,
    }
}

fn core_mood_of(mood: SemMood) -> Option<CoreMood> {
    match mood {
        SemMood::Indicative | SemMood::Declarative | SemMood::Realis => Some(CoreMood::Indicative),
        SemMood::Imperative => Some(CoreMood::Imperative),
        SemMood::Subjunctive => Some(CoreMood::Subjunctive),
        SemMood::Conditional => Some(CoreMood::Conditional),
        SemMood::Optative => Some(CoreMood::Optative),
        SemMood::Jussive => Some(CoreMood::Jussive),
        SemMood::Irrealis => Some(CoreMood::Irrealis),
        _ => None,
    }
}

fn pivot_of(voice: SemVoiceFocus) -> Pivot {
    match voice {
        SemVoiceFocus::Actor => Pivot::Actor,
        SemVoiceFocus::Patient => Pivot::Patient,
        SemVoiceFocus::Passive => Pivot::Passive,
        SemVoiceFocus::ImpersonalPassive => Pivot::ImpersonalPassive,
        SemVoiceFocus::Reflexive => Pivot::Reflexive,
        SemVoiceFocus::Reciprocal => Pivot::Reciprocal,
        SemVoiceFocus::Antipassive => Pivot::Antipassive,
        SemVoiceFocus::Middle => Pivot::Middle,
        SemVoiceFocus::Locative => Pivot::Locative,
        SemVoiceFocus::Instrumental => Pivot::Instrumental,
        SemVoiceFocus::Benefactive => Pivot::Benefactive,
        SemVoiceFocus::Goal => Pivot::Goal,
        SemVoiceFocus::Circumstantial => Pivot::Circumstantial,
        SemVoiceFocus::Stative => Pivot::Stative,
    }
}

fn is_transparent_case(case: SemCase) -> bool {
    matches!(
        case,
        SemCase::Nominative
            | SemCase::Accusative
            | SemCase::Ergative
            | SemCase::Absolutive
            | SemCase::Vocative
    )
}

fn record_person_op(
    target: &mut PersonMarks,
    op: SemOp,
    piece: usize,
    msa: &str,
    bare: bool,
    state: &mut BuildState,
) {
    match op {
        SemOp::Person { value, .. } => {
            if bare {
                if let Some((prev_piece, ref prev_msa)) = target.bare_piece {
                    if prev_piece != piece {
                        if let Some(existing) = &target.person {
                            if existing.value == value {
                                state.note_extended_exponent(piece);
                                return;
                            }
                        }
                        state.push_conflict(
                            ConflictKind::AmbiguousRole,
                            prev_piece,
                            prev_msa,
                            Some((piece, msa)),
                            "multiple unspecified-role persons in the same layer",
                        );
                        return;
                    }
                    state.push_conflict(
                        ConflictKind::AmbiguousRole,
                        prev_piece,
                        prev_msa,
                        Some((piece, msa)),
                        "multiple unspecified-role persons in the same piece",
                    );
                    return;
                }
                target.bare_piece = Some((piece, msa.to_string()));
            }
            state.set_slot(&mut target.person, value, piece, msa, "person");
        }
        SemOp::Number { value, .. } => {
            state.set_slot(&mut target.number, value, piece, msa, "number");
        }
        SemOp::Gender { value, .. } => {
            state.set_slot(&mut target.gender, value, piece, msa, "gender");
        }
        SemOp::Clusivity { value, .. } => {
            state.set_slot(&mut target.clusivity, value, piece, msa, "clusivity");
        }
        _ => {}
    }
}

fn apply_segment(
    mut node: MeaningNode,
    ops: &[QueuedOp<'_>],
    wraps: &mut Vec<(WrapOp, Option<usize>)>,
    state: &mut BuildState,
) -> MeaningNode {
    if ops.is_empty() {
        return node;
    }
    let mut marks = LayerMarks::default();
    let is_clause = matches!(node, MeaningNode::Clause(_));
    let is_nominal = matches!(node, MeaningNode::Nominal(_));
    let is_proper = matches!(
        &node,
        MeaningNode::Nominal(n) if matches!(n.head.as_ref(), NomHead::Lex { head } if head.is_proper_name)
    );

    // Track modals co-occurring with negation in one piece (negated ability).
    let mut modal_pieces: Vec<usize> = Vec::new();
    let mut piece_has_neg: Vec<usize> = Vec::new();
    for q in ops {
        if let SemOp::Mood { value } = q.op {
            if modal_of(value).is_some() && !modal_pieces.contains(&q.piece) {
                modal_pieces.push(q.piece);
            }
        }
        if q.op == SemOp::Negation && !piece_has_neg.contains(&q.piece) {
            piece_has_neg.push(q.piece);
        }
    }

    // Track bare persons appearing within the same piece so gender/number/clusivity attach cleanly.
    let mut bare_person_pieces: Vec<usize> = Vec::new();
    for q in ops {
        if matches!(
            q.op,
            SemOp::Person {
                role: SemRole::Unspecified,
                ..
            }
        ) && !bare_person_pieces.contains(&q.piece)
        {
            bare_person_pieces.push(q.piece);
        }
    }

    let mut local_modals: Vec<(ModalOp, bool, usize)> = Vec::new();
    let mut local_evids: Vec<(EvidOp, usize)> = Vec::new();
    let mut local_links: Vec<(WrapOp, usize)> = Vec::new();

    // Pass 1: Valence wrappers on Clause (Layer 2)
    for q in ops {
        if let SemOp::Deriv { value } = q.op {
            if let Some(vop) = is_valency_deriv(value) {
                if let MeaningNode::Clause(ref mut clause) = node {
                    if !MAX_VALENCY_PLUS_DERIV {
                        state.cat_deriv_depth += 1;
                        if state.cat_deriv_depth > MAX_DERIV_DEPTH {
                            state.deriv_depth_exceeded.push(q.piece);
                        }
                    }
                    let inner = std::mem::replace(
                        clause.pred.as_mut(),
                        Predicate::Lex {
                            head: LexHead {
                                entry: String::new(),
                                msa: None,
                                sense_id: None,
                                complex_form_id: None,
                                is_proper_name: false,
                                root_key: None,
                            },
                        },
                    );
                    *clause.pred = Predicate::Valency {
                        op: vop,
                        inner: Box::new(inner),
                        piece: q.piece,
                    };
                } else if q.transition.to == Some(PosCat::Verb) {
                    node = apply_deriv_wrap(
                        node,
                        DerivationOp::Vblz,
                        Some(PosCat::Verb),
                        q.piece,
                        q.msa,
                        state,
                    );
                } else {
                    state.push_conflict(
                        ConflictKind::CategoryMismatch,
                        q.piece,
                        q.msa,
                        None,
                        format!("valence derivation {vop:?} on non-clause node"),
                    );
                }
            }
        }
    }

    // Pass 2: Remaining Bybee layers inside the current node.
    for q in ops {
        match q.op {
            SemOp::Deriv { value } => {
                if is_valency_deriv(value).is_some() {
                    continue;
                }
                if let Some(wop) = is_wrap_deriv(value) {
                    local_links.push((wop, q.piece));
                } else if value == SemDerivOp::Inf && q.kind == Kind::Inflectional {
                    if is_clause {
                        state.set_slot(
                            &mut marks.mood,
                            CoreMood::Infinitive,
                            q.piece,
                            q.msa,
                            "mood",
                        );
                    } else {
                        state.push_conflict(
                            ConflictKind::CategoryMismatch,
                            q.piece,
                            q.msa,
                            None,
                            "infinitive on non-clause node",
                        );
                    }
                } else {
                    state.unsupported.push((q.piece, q.op));
                }
            }
            SemOp::Voice { value } => {
                let p = pivot_of(value);
                if p == Pivot::Actor {
                    state.note_concord(Some(q.piece), "actor voice unmarked in English");
                }
                if is_clause {
                    state.set_slot(&mut marks.pivot, p, q.piece, q.msa, "pivot");
                } else {
                    state.push_conflict(
                        ConflictKind::CategoryMismatch,
                        q.piece,
                        q.msa,
                        None,
                        format!("voice {value:?} on non-clause node"),
                    );
                }
            }
            SemOp::Inverse => {
                if is_clause {
                    if marks.inverse.is_some() {
                        state.note_extended_exponent(q.piece);
                    } else {
                        marks.inverse = Some((q.piece, q.msa.to_string()));
                    }
                } else {
                    state.unsupported.push((q.piece, q.op));
                }
            }
            SemOp::Definiteness { value } => {
                if is_nominal {
                    if is_proper {
                        state.note_concord(Some(q.piece), "definiteness absorbed on proper noun");
                    }
                    state.set_slot(
                        &mut marks.definiteness,
                        value,
                        q.piece,
                        q.msa,
                        "definiteness",
                    );
                } else {
                    state.push_conflict(
                        ConflictKind::CategoryMismatch,
                        q.piece,
                        q.msa,
                        None,
                        "definiteness on non-nominal node",
                    );
                }
            }
            SemOp::Case { value } => {
                if is_nominal {
                    if value == SemCase::Possessive {
                        if marks.possessive_mark.is_some() {
                            state.note_extended_exponent(q.piece);
                        } else {
                            marks.possessive_mark = Some((q.piece, q.msa.to_string()));
                        }
                    } else {
                        if is_transparent_case(value) {
                            state.note_concord(
                                Some(q.piece),
                                format!("case {value:?} unmarked in English"),
                            );
                        }
                        if marks.cases.iter().any(|(c, _, _)| *c == value) {
                            state.note_extended_exponent(q.piece);
                        } else {
                            marks.cases.push((value, q.piece, q.msa.to_string()));
                        }
                    }
                } else {
                    state.push_conflict(
                        ConflictKind::CategoryMismatch,
                        q.piece,
                        q.msa,
                        None,
                        format!("case {value:?} on non-nominal node"),
                    );
                }
            }
            SemOp::Degree { value } => {
                if value == SemDegree::Positive {
                    state.note_concord(Some(q.piece), "positive degree unmarked in English");
                } else if matches!(node, MeaningNode::Modifier(_)) {
                    state.set_slot(&mut marks.degree, value, q.piece, q.msa, "degree");
                } else {
                    state.push_conflict(
                        ConflictKind::CategoryMismatch,
                        q.piece,
                        q.msa,
                        None,
                        format!("degree {value:?} on non-modifier node"),
                    );
                }
            }
            SemOp::Person { role, value } => {
                if matches!(
                    value,
                    SemPerson::ThirdProx | SemPerson::ThirdObv | SemPerson::Impersonal
                ) {
                    state.unsupported.push((q.piece, q.op));
                    continue;
                }
                match role {
                    SemRole::Erg | SemRole::Abs => state.unsupported.push((q.piece, q.op)),
                    SemRole::Who => {
                        record_person_op(&mut marks.actor, q.op, q.piece, q.msa, false, state);
                    }
                    SemRole::Whom => {
                        record_person_op(&mut marks.patient, q.op, q.piece, q.msa, false, state);
                    }
                    SemRole::Owner => {
                        record_person_op(&mut marks.owner, q.op, q.piece, q.msa, false, state);
                    }
                    SemRole::Unspecified => {
                        if is_clause {
                            record_person_op(&mut marks.actor, q.op, q.piece, q.msa, true, state);
                        } else if is_nominal {
                            record_person_op(&mut marks.owner, q.op, q.piece, q.msa, true, state);
                        } else {
                            state.push_conflict(
                                ConflictKind::CategoryMismatch,
                                q.piece,
                                q.msa,
                                None,
                                "unspecified person on modifier without copula",
                            );
                        }
                    }
                }
            }
            SemOp::Number { role, value } => {
                if matches!(value, SemNumber::Trial | SemNumber::Paucal) {
                    state.unsupported.push((q.piece, q.op));
                    continue;
                }
                match role {
                    SemRole::Erg | SemRole::Abs => state.unsupported.push((q.piece, q.op)),
                    SemRole::Who => {
                        record_person_op(&mut marks.actor, q.op, q.piece, q.msa, false, state);
                    }
                    SemRole::Whom => {
                        record_person_op(&mut marks.patient, q.op, q.piece, q.msa, false, state);
                    }
                    SemRole::Owner => {
                        record_person_op(&mut marks.owner, q.op, q.piece, q.msa, false, state);
                    }
                    SemRole::Unspecified => {
                        if bare_person_pieces.contains(&q.piece) {
                            let target = if is_clause {
                                &mut marks.actor
                            } else {
                                &mut marks.owner
                            };
                            record_person_op(target, q.op, q.piece, q.msa, false, state);
                        } else if is_nominal {
                            state.set_slot(&mut marks.nom_number, value, q.piece, q.msa, "number");
                        } else {
                            state.set_slot(
                                &mut marks.loose_number,
                                value,
                                q.piece,
                                q.msa,
                                "number",
                            );
                        }
                    }
                }
            }
            SemOp::LooseNumber { value } => {
                if matches!(value, SemNumber::Trial | SemNumber::Paucal) {
                    state.unsupported.push((q.piece, q.op));
                    continue;
                }
                if is_nominal {
                    state.set_slot(&mut marks.nom_number, value, q.piece, q.msa, "number");
                } else {
                    state.set_slot(&mut marks.loose_number, value, q.piece, q.msa, "number");
                }
            }
            SemOp::Gender { role, value } => {
                let animacy = matches!(
                    value,
                    SemGender::Animate | SemGender::Inanimate | SemGender::Human
                );
                match role {
                    SemRole::Erg | SemRole::Abs => state.unsupported.push((q.piece, q.op)),
                    SemRole::Who => {
                        record_person_op(&mut marks.actor, q.op, q.piece, q.msa, false, state);
                    }
                    SemRole::Whom => {
                        record_person_op(&mut marks.patient, q.op, q.piece, q.msa, false, state);
                    }
                    SemRole::Owner => {
                        record_person_op(&mut marks.owner, q.op, q.piece, q.msa, false, state);
                    }
                    SemRole::Unspecified => {
                        if bare_person_pieces.contains(&q.piece) {
                            let target = if is_clause {
                                &mut marks.actor
                            } else {
                                &mut marks.owner
                            };
                            record_person_op(target, q.op, q.piece, q.msa, false, state);
                        } else if is_nominal || animacy {
                            state.note_concord(
                                Some(q.piece),
                                format!("noun class / gender {value:?} absorbed"),
                            );
                        } else {
                            state.unsupported.push((q.piece, q.op));
                        }
                    }
                }
            }
            SemOp::Clusivity { role, value } => match role {
                SemRole::Erg | SemRole::Abs => state.unsupported.push((q.piece, q.op)),
                SemRole::Who => {
                    record_person_op(&mut marks.actor, q.op, q.piece, q.msa, false, state);
                }
                SemRole::Whom => {
                    record_person_op(&mut marks.patient, q.op, q.piece, q.msa, false, state);
                }
                SemRole::Owner => {
                    record_person_op(&mut marks.owner, q.op, q.piece, q.msa, false, state);
                }
                SemRole::Unspecified => {
                    if bare_person_pieces.contains(&q.piece) {
                        let target = if is_clause {
                            &mut marks.actor
                        } else {
                            &mut marks.owner
                        };
                        record_person_op(target, q.op, q.piece, q.msa, false, state);
                    } else {
                        state.set_slot(
                            &mut marks.loose_clusivity,
                            value,
                            q.piece,
                            q.msa,
                            "clusivity",
                        );
                    }
                }
            },
            SemOp::LooseClusivity { value } => {
                state.set_slot(
                    &mut marks.loose_clusivity,
                    value,
                    q.piece,
                    q.msa,
                    "clusivity",
                );
            }
            SemOp::Aspect { value } => {
                if is_clause {
                    if marks.aspects.iter().any(|(a, _, _)| *a == value) {
                        state.note_extended_exponent(q.piece);
                    } else {
                        marks.aspects.push((value, q.piece, q.msa.to_string()));
                    }
                } else {
                    state.push_conflict(
                        ConflictKind::CategoryMismatch,
                        q.piece,
                        q.msa,
                        None,
                        format!("aspect {value:?} on non-clause node"),
                    );
                }
            }
            SemOp::Tense { value } => {
                if is_clause {
                    state.set_slot(&mut marks.tense, value, q.piece, q.msa, "tense");
                } else {
                    state.push_conflict(
                        ConflictKind::CategoryMismatch,
                        q.piece,
                        q.msa,
                        None,
                        format!("tense {value:?} on non-clause node"),
                    );
                }
            }
            SemOp::Negation => {
                if modal_pieces.contains(&q.piece) {
                    // Handled directly on the modal wrapper from the same piece.
                    continue;
                }
                if is_clause {
                    if marks.negated.is_some() {
                        state.note_extended_exponent(q.piece);
                    } else {
                        marks.negated = Some((q.piece, q.msa.to_string()));
                    }
                } else {
                    local_links.push((WrapOp::NegOuter, q.piece));
                }
            }
            SemOp::Affirmative => {
                state.note_concord(Some(q.piece), "affirmative unmarked in English");
            }
            SemOp::Question => {
                if marks.question.is_some() {
                    state.note_extended_exponent(q.piece);
                } else {
                    marks.question = Some((q.piece, q.msa.to_string()));
                }
            }
            SemOp::Mood { value } => {
                if value == SemMood::Interrogative {
                    if marks.question.is_some() {
                        state.note_extended_exponent(q.piece);
                    } else {
                        marks.question = Some((q.piece, q.msa.to_string()));
                    }
                } else if value == SemMood::Connegative {
                    local_links.push((WrapOp::Connegative, q.piece));
                } else if let Some(mop) = modal_of(value) {
                    let negated = piece_has_neg.contains(&q.piece);
                    local_modals.push((mop, negated, q.piece));
                } else if let Some(eop) = evid_of(value) {
                    local_evids.push((eop, q.piece));
                } else if let Some(cm) = core_mood_of(value) {
                    if cm == CoreMood::Indicative {
                        state.note_concord(Some(q.piece), "indicative mood unmarked in English");
                    }
                    if is_clause {
                        state.set_slot(&mut marks.mood, cm, q.piece, q.msa, "mood");
                    } else {
                        state.push_conflict(
                            ConflictKind::CategoryMismatch,
                            q.piece,
                            q.msa,
                            None,
                            format!("mood {value:?} on non-clause node"),
                        );
                    }
                } else {
                    state.unsupported.push((q.piece, q.op));
                }
            }
            SemOp::ClauseLink { value } => {
                local_links.push((WrapOp::ClauseLink { link: value }, q.piece));
            }
            SemOp::Concord { kind } => {
                state.note_concord(Some(q.piece), format!("concord {kind:?}"));
            }
        }
    }

    // Write marks into the current node.
    match &mut node {
        MeaningNode::Clause(clause) => {
            if let Some(p) = marks.pivot {
                clause.pivot = p.value;
            }
            if marks.inverse.is_some() {
                clause.args.inverse = true;
            }
            if !marks.actor.is_empty() {
                clause.args.actor = Some(ArgSlot::Pron(marks.actor.to_spec()));
            }
            if !marks.patient.is_empty() {
                clause.args.patient = Some(ArgSlot::Pron(marks.patient.to_spec()));
            }
            if !marks.recipient.is_empty() {
                clause.args.recipient = Some(ArgSlot::Pron(marks.recipient.to_spec()));
            }
            // Merge loose number / clusivity into actor when actor is present.
            if let Some(ln) = marks.loose_number {
                if let Some(ArgSlot::Pron(ref mut spec)) = clause.args.actor {
                    match spec.number {
                        None => spec.number = Some(ln.value),
                        Some(existing) if existing == ln.value => {
                            state.note_extended_exponent(ln.piece);
                        }
                        Some(existing) => state.push_conflict(
                            ConflictKind::SlotValueMismatch,
                            ln.piece,
                            &ln.msa,
                            marks
                                .actor
                                .number
                                .as_ref()
                                .map(|m| (m.piece, m.msa.as_str())),
                            format!("conflicting number: {existing:?} vs {:?}", ln.value),
                        ),
                    }
                } else {
                    clause.loose_number = Some(ln.value);
                }
            }
            if let Some(lc) = marks.loose_clusivity {
                if let Some(ArgSlot::Pron(ref mut spec)) = clause.args.actor {
                    match spec.clusivity {
                        None => {
                            spec.clusivity = Some(lc.value);
                            if spec.number.is_none() {
                                spec.number = Some(SemNumber::Plural);
                            }
                        }
                        Some(existing) if existing == lc.value => {
                            state.note_extended_exponent(lc.piece);
                        }
                        Some(existing) => state.push_conflict(
                            ConflictKind::SlotValueMismatch,
                            lc.piece,
                            &lc.msa,
                            marks
                                .actor
                                .clusivity
                                .as_ref()
                                .map(|m| (m.piece, m.msa.as_str())),
                            format!("conflicting clusivity: {existing:?} vs {:?}", lc.value),
                        ),
                    }
                } else {
                    clause.loose_clusivity = Some(lc.value);
                }
            }
            for (aspect, _, _) in marks.aspects {
                clause.tam.aspects.push(aspect);
            }
            if let Some(t) = marks.tense {
                clause.tam.tense = Some(t.value);
            }
            if let Some(cm) = marks.mood {
                if cm.value != CoreMood::Indicative {
                    clause.tam.mood = Some(cm.value);
                }
            }
            clause.tam.negated = marks.negated.is_some();
            clause.tam.question = marks.question.is_some();
            if let Some((piece, msa)) = marks.owner.first_origin() {
                state.push_conflict(
                    ConflictKind::CategoryMismatch,
                    piece,
                    msa,
                    None,
                    "possessor/owner on clause node",
                );
            }
        }
        MeaningNode::Nominal(nom) => {
            if let Some(def) = marks.definiteness {
                nom.definiteness = Some(def.value);
            }
            if let Some(num) = marks.nom_number.or(marks.loose_number) {
                nom.number = Some(num.value);
            }
            if !marks.owner.is_empty() {
                nom.owner = Some(ArgSlot::Pron(marks.owner.to_spec()));
            }
            if marks.possessive_mark.is_some() {
                nom.possessive_mark = true;
            }
            if let Some(lc) = marks.loose_clusivity {
                nom.loose_clusivity = Some(lc.value);
            }
            for (case, _, _) in marks.cases {
                nom.cases.push(case);
            }
            if let Some((piece, msa)) = marks.question {
                state.push_conflict(
                    ConflictKind::CategoryMismatch,
                    piece,
                    &msa,
                    None,
                    "question on nominal node",
                );
            }
            if let Some((piece, msa)) = marks.actor.first_origin() {
                state.push_conflict(
                    ConflictKind::CategoryMismatch,
                    piece,
                    msa,
                    None,
                    "actor agreement on nominal node",
                );
            }
            if let Some((piece, msa)) = marks.patient.first_origin() {
                state.push_conflict(
                    ConflictKind::CategoryMismatch,
                    piece,
                    msa,
                    None,
                    "patient agreement on nominal node",
                );
            }
        }
        MeaningNode::Modifier(modifier) => {
            if let Some(deg) = marks.degree {
                modifier.degree = Some(deg.value);
            }
            if let Some((piece, msa)) = marks.question {
                state.push_conflict(
                    ConflictKind::CategoryMismatch,
                    piece,
                    &msa,
                    None,
                    "question on modifier node",
                );
            }
            if let Some((piece, msa)) = marks.actor.first_origin() {
                state.push_conflict(
                    ConflictKind::CategoryMismatch,
                    piece,
                    msa,
                    None,
                    "actor agreement on modifier node",
                );
            }
            if let Some((piece, msa)) = marks.patient.first_origin() {
                state.push_conflict(
                    ConflictKind::CategoryMismatch,
                    piece,
                    msa,
                    None,
                    "patient agreement on modifier node",
                );
            }
            if let Some((piece, msa)) = marks.owner.first_origin() {
                state.push_conflict(
                    ConflictKind::CategoryMismatch,
                    piece,
                    msa,
                    None,
                    "possessor/owner on modifier node",
                );
            }
            if let Some(ref num) = marks.loose_number {
                state.push_conflict(
                    ConflictKind::CategoryMismatch,
                    num.piece,
                    &num.msa,
                    None,
                    "number on modifier node",
                );
            }
            if let Some(ref lc) = marks.loose_clusivity {
                state.push_conflict(
                    ConflictKind::CategoryMismatch,
                    lc.piece,
                    &lc.msa,
                    None,
                    "clusivity on modifier node",
                );
            }
        }
        MeaningNode::Wrap { .. } => {}
    }

    // Queue outer wraps in Bybee order: Modals (9) -> Evidentials (10) -> ClauseLink/Pragmatic (11).
    for (op, negated, piece) in local_modals {
        wraps.push((WrapOp::Modal { op, negated }, Some(piece)));
    }
    for (op, piece) in local_evids {
        wraps.push((WrapOp::Evidential { op }, Some(piece)));
    }
    for (op, piece) in local_links {
        wraps.push((op, Some(piece)));
    }

    node
}
