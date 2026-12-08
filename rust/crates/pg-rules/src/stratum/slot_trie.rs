//! The shared slot walk: the stratum's templates folded into a trie of reversed slot sequences.

use crate::battery::BatterySet;
use crate::stratum::slot_optional;
use pg_grammar_model::model::{Grammar, SlotDef, TemplateId};

/// Templates' slots in walk order (last first), sharing a node only while every walked slot is identical.
pub(super) struct SlotTrie {
    pub(super) nodes: Vec<SlotTrieNode>,
}

pub(super) struct SlotTrieNode {
    /// Slots walked from the root to reach this node.
    pub(super) depth: usize,
    /// The `(template, slot index)` of one slot this edge stands for; `None` at the root.
    pub(super) slot: Option<(TemplateId, usize)>,
    pub(super) children: Vec<usize>,
    /// Battery positions of the templates whose walk ends here (their first slot, or no slots).
    pub(super) terminal: Vec<usize>,
    /// Battery positions of every template whose walk passes through here.
    pub(super) below: Vec<usize>,
}

/// The per-call state of the shared walk: one flag per template (admitted, and dead once its look-ahead fails), and each template's outputs.
pub(super) struct TrieWalk<'i> {
    pub(super) admitted: Vec<bool>,
    pub(super) dead: Vec<bool>,
    pub(super) outs: Vec<BatterySet<'i>>,
}

impl TrieWalk<'_> {
    pub(super) fn live(&self, pos: usize) -> bool {
        self.admitted[pos] && !self.dead[pos]
    }
}

/// The slots fired for template `pos` on this path; empty outside shadow mode.
pub(super) fn fired_of(fired: &[Vec<usize>], pos: usize) -> &[usize] {
    fired.get(pos).map_or(&[], Vec::as_slice)
}

impl SlotTrie {
    pub(super) const ROOT: usize = 0;

    pub(super) fn build(g: &Grammar, templates: &[TemplateId]) -> Self {
        let mut nodes = vec![SlotTrieNode {
            depth: 0,
            slot: None,
            children: Vec::new(),
            terminal: Vec::new(),
            below: Vec::new(),
        }];
        for (pos, &tid) in templates.iter().enumerate() {
            let slots = &g.templates[tid.0 as usize].slots;
            let mut cur = Self::ROOT;
            nodes[cur].below.push(pos);
            for index in (0..slots.len()).rev() {
                let slot = &slots[index];
                let existing = nodes[cur].children.iter().copied().find(|&child| {
                    let (other_tid, other_index) =
                        nodes[child].slot.expect("only the root has no slot");
                    let other = &g.templates[other_tid.0 as usize].slots[other_index];
                    other.rules == slot.rules && slot_optional(other) == slot_optional(slot)
                });
                cur = match existing {
                    Some(child) => child,
                    None => {
                        nodes.push(SlotTrieNode {
                            depth: nodes[cur].depth + 1,
                            slot: Some((tid, index)),
                            children: Vec::new(),
                            terminal: Vec::new(),
                            below: Vec::new(),
                        });
                        let child = nodes.len() - 1;
                        nodes[cur].children.push(child);
                        child
                    }
                };
                nodes[cur].below.push(pos);
            }
            nodes[cur].terminal.push(pos);
        }
        SlotTrie { nodes }
    }

    pub(super) fn slot<'g>(&self, g: &'g Grammar, node: usize) -> &'g SlotDef {
        let (tid, index) = self.nodes[node].slot.expect("only the root has no slot");
        &g.templates[tid.0 as usize].slots[index]
    }
}
