//! Block compounding (plan 2.4.6, W11 compounding half).
//!
//! A compounding subrule is **block** when its right-hand side is
//! `lead · block A · mid · block B · trail`, where `lead`, `mid` and `trail` are inserts (possibly
//! empty) and block A, block B are the head's parts and the non-head's parts, each copied whole,
//! once, in order and contiguously (A is the head and B the non-head, or the other way round). One
//! application then adds a non-head to a stem that is otherwise unchanged:
//!
//! - head first: `lead · stem · mid · NH · trail`: plain prefix `lead`, suffix block `mid · NH · trail`;
//! - non-head first: `lead · NH · mid · stem · trail`: prefix block `lead · NH · mid`, plain suffix `trail`.
//!
//! `NH` is any entry of the lexicon (an over-approximation of HC's own-stratum root trie: the
//! conditions on the head and non-head, parts of speech, rule features and strata, are dropped, M2)
//! tagged `nonhead(entry)`, which the read-out never pins. The rule's own tag is on the arc that
//! enters the block. Recursion is repetition inside the zone, bounded only by the word: the
//! `max_stem_count` count of plan S.2 is a bound on stack variants and belongs to the units layer;
//! an uncounted loop over-accepts and never loses a derivation.
//!
//! Anything else (a part not copied, copied twice or out of order, a `Modify`, an `InsertContext`,
//! an empty side) edits the stem and is refused by name.

use pg_grammar::model::{CompoundingSubruleDef, OutputAction, PartRef};

use super::zone::insert_tokens;

/// The shape of one block-compounding subrule, as token strings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlockShape {
    pub non_head_first: bool,
    pub lead: Vec<u32>,
    pub mid: Vec<u32>,
    pub trail: Vec<u32>,
}

/// `Ok` for a block subrule; `Err` says what edits the stem.
pub fn classify_subrule(sub: &CompoundingSubruleDef) -> Result<BlockShape, String> {
    let (head_n, nh_n) = (sub.head_lhs.len(), sub.non_head_lhs.len());
    if head_n == 0 || nh_n == 0 {
        return Err("a side of the input has no part, so the output drops a stem".into());
    }
    #[derive(Clone, Copy, PartialEq)]
    enum Side {
        Head,
        NonHead,
    }
    let mut first: Option<Side> = None;
    let (mut lead, mut mid, mut trail) = (Vec::new(), Vec::new(), Vec::new());
    // How many parts of each side were copied so far (parts must come as 0, 1, 2, ...).
    let (mut head_done, mut nh_done) = (0usize, 0usize);
    // 0 = lead, 1 = in the first block, 2 = mid, 3 = in the second block, 4 = trail
    let mut phase = 0;
    for action in &sub.rhs {
        match action {
            OutputAction::InsertSegments { shape, .. } => {
                let t = insert_tokens(shape);
                match phase {
                    0 => lead.extend(t),
                    1 | 2 => {
                        phase = 2;
                        mid.extend(t);
                    }
                    _ => {
                        phase = 4;
                        trail.extend(t);
                    }
                }
            }
            OutputAction::Copy(PartRef::Head(k)) | OutputAction::Copy(PartRef::NonHead(k)) => {
                let side = if matches!(action, OutputAction::Copy(PartRef::Head(_))) {
                    Side::Head
                } else {
                    Side::NonHead
                };
                let (done, n) = match side {
                    Side::Head => (&mut head_done, head_n),
                    Side::NonHead => (&mut nh_done, nh_n),
                };
                match (phase, first) {
                    (0, _) => {
                        first = Some(side);
                        phase = 1;
                    }
                    (1, Some(f)) if f == side => {}
                    (2, Some(f)) if f != side => phase = 3,
                    (3, Some(f)) if f != side => {}
                    _ => return Err("a part is copied outside its block".into()),
                }
                if *k as usize != *done || *done >= n {
                    return Err("parts are not copied once and in order".into());
                }
                *done += 1;
            }
            _ => return Err("the output copies a part of the wrong kind or modifies it".into()),
        }
    }
    if head_done != head_n || nh_done != nh_n {
        return Err("a part of the input is not copied".into());
    }
    let non_head_first = first == Some(Side::NonHead);
    Ok(BlockShape {
        non_head_first,
        lead,
        mid,
        trail,
    })
}

#[cfg(test)]
mod tests {
    // The structure is exercised through the grammar loader in the zone and fuzz tests.
}
