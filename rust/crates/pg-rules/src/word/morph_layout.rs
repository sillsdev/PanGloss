//! Morph groups decoded from a word's flat morph records and node marks, as transient ranges and segment owners.

use std::ops::Range;

use super::*;

/// A top-level annotation and its contiguous postorder child block.
#[derive(Clone, Debug)]
pub(crate) struct MorphGroup {
    pub host: usize,
    pub children: Range<usize>,
    pub range: (u32, u32),
}

/// Transient ranges and segment owners decoded from the existing flat records.
#[derive(Clone, Debug)]
pub(crate) struct MorphLayout {
    pub groups: Vec<MorphGroup>,
    pub record_ranges: Vec<(u32, u32)>,
    pub node_owners: Vec<Option<usize>>,
}

impl MorphLayout {
    /// Infer envelopes from positioned starts, then overlay owning singletons. Unowned gaps inside
    /// those inferred envelopes (such as compound linkers) cannot be reconstructed by this decoder.
    pub(crate) fn decode(morphs: &[MorphRecord], shape_len: usize, extras: &Extras) -> Self {
        let bare_nodes = extras.bare_nodes();
        let last = shape_len.saturating_sub(3) as u32;
        let mut groups = Vec::with_capacity(morphs.len());
        let mut index = 0;
        while index < morphs.len() {
            if morphs[index].status == MorphStatus::SubsumedChild {
                let first_child = index;
                let anchor = morphs[index].order;
                while index < morphs.len()
                    && morphs[index].status == MorphStatus::SubsumedChild
                    && morphs[index].order == anchor
                {
                    index += 1;
                }
                assert!(
                    index < morphs.len() && morphs[index].order == anchor,
                    "SubsumedChild block at {anchor} must immediately precede its host"
                );
                let host = index;
                groups.push(MorphGroup {
                    host,
                    children: first_child..host,
                    range: (anchor, anchor),
                });
                index += 1;
            } else {
                let host = index;
                groups.push(MorphGroup {
                    host,
                    children: host..host,
                    range: (morphs[host].order, morphs[host].order),
                });
                index += 1;
            }
        }

        for group_index in 0..groups.len() {
            let host = groups[group_index].host;
            let morph = &morphs[host];
            if morph.status == MorphStatus::Real {
                let end = groups[group_index + 1..]
                    .iter()
                    .map(|group| &morphs[group.host])
                    .find(|next| next.status == MorphStatus::Real && next.order > morph.order)
                    .map_or(last, |next| next.order.saturating_sub(1).max(morph.order));
                // C# AllomorphEnvironment.cs:88-97 reads `morph.Range.End.Next`, and an annotation's range never holds a node inserted at its edge (AnnotationList.cs:131-138).
                let mut end = end;
                while end > morph.order && bare_nodes.contains(&end) {
                    end -= 1;
                }
                // A swap that wrapped this morph around another left its true end here, which no later morph's start implies.
                let stretched = extras.stretched_ends();
                if !stretched.is_empty() {
                    let run = morphs[..host]
                        .iter()
                        .filter(|r| {
                            r.allomorph == morph.allomorph
                                && r.observation_occurrence == morph.observation_occurrence
                        })
                        .count() as u16;
                    let key = (morph.allomorph, morph.observation_occurrence, run);
                    if let Some(&(_, stored)) = stretched.iter().find(|(k, _)| *k == key) {
                        end = stored.min(last).max(morph.order);
                    }
                }
                groups[group_index].range = (morph.order, end);
            }
        }

        let mut record_ranges = vec![(0, 0); morphs.len()];
        for group in &groups {
            for record_range in record_ranges
                .iter_mut()
                .take(group.host + 1)
                .skip(group.children.start)
            {
                *record_range = group.range;
            }
        }

        let mut node_owners = vec![None; shape_len.saturating_sub(2)];
        for (group_index, group) in groups.iter().enumerate() {
            if morphs[group.host].status == MorphStatus::Real {
                for order in group.range.0..=group.range.1 {
                    if let Some(owner) = node_owners.get_mut(order as usize) {
                        *owner = Some(group_index);
                    }
                }
            }
        }
        for &bare in bare_nodes {
            if let Some(owner) = node_owners.get_mut(bare as usize) {
                *owner = None;
            }
        }
        for (group_index, group) in groups.iter().enumerate() {
            if morphs[group.host].status == MorphStatus::SubsumedFirst {
                if let Some(owner) = node_owners.get_mut(group.range.0 as usize) {
                    *owner = Some(group_index);
                }
            }
        }

        Self {
            groups,
            record_ranges,
            node_owners,
        }
    }
}
