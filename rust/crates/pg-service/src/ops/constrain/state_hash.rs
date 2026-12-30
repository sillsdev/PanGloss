//! Deterministic cross-platform FNV-1a 64-bit hashing for `constrain` state sets.

use pg_featstruct::{FeatureStruct, FeatureValue};
use pg_grammar::model::MRuleId;

use crate::ops::constrain::surface::PrefixState;
use crate::ops::constrain::walker::WalkState;

const FNV_OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;

struct Fnv64(u64);

impl Fnv64 {
    fn new() -> Self {
        Self(FNV_OFFSET_BASIS)
    }

    fn write_bytes(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 ^= u64::from(b);
            self.0 = self.0.wrapping_mul(FNV_PRIME);
        }
    }

    fn finish_hex(self) -> String {
        format!("{:016x}", self.0)
    }
}

fn push_u8(buf: &mut Vec<u8>, v: u8) {
    buf.push(v);
}

fn push_bool(buf: &mut Vec<u8>, v: bool) {
    buf.push(u8::from(v));
}

fn push_u16(buf: &mut Vec<u8>, v: u16) {
    buf.extend_from_slice(&v.to_le_bytes());
}

fn push_u32(buf: &mut Vec<u8>, v: u32) {
    buf.extend_from_slice(&v.to_le_bytes());
}

fn push_u64(buf: &mut Vec<u8>, v: u64) {
    buf.extend_from_slice(&v.to_le_bytes());
}

fn push_opt_u64(buf: &mut Vec<u8>, v: Option<u64>) {
    match v {
        None => push_u8(buf, 0),
        Some(val) => {
            push_u8(buf, 1);
            push_u64(buf, val);
        }
    }
}

fn push_opt_bool(buf: &mut Vec<u8>, v: Option<bool>) {
    match v {
        None => push_u8(buf, 0),
        Some(false) => push_u8(buf, 1),
        Some(true) => push_u8(buf, 2),
    }
}

fn encode_feature_struct(buf: &mut Vec<u8>, fs: &FeatureStruct) {
    let mut entries: Vec<_> = fs.entries().iter().collect();
    entries.sort_unstable_by_key(|(feat, _)| feat.0);
    push_u64(buf, entries.len() as u64);
    for (feat, val) in entries {
        push_u16(buf, feat.0);
        match val {
            FeatureValue::Symbolic(bits) => {
                push_u8(buf, 0);
                push_u64(buf, bits.0);
            }
            FeatureValue::Complex(inner) => {
                push_u8(buf, 1);
                encode_feature_struct(buf, inner);
            }
        }
    }
}

fn encode_walk_state(state: &WalkState) -> Vec<u8> {
    let mut buf = Vec::with_capacity(128);
    push_u64(&mut buf, state.stratum as u64);
    encode_feature_struct(&mut buf, &state.syn_fs);

    let mpr_ids: Vec<u32> = state.mpr.iter().map(|id| id.0).collect();
    push_u64(&mut buf, mpr_ids.len() as u64);
    for id in mpr_ids {
        push_u32(&mut buf, id);
    }

    push_opt_u64(&mut buf, state.stem_name.map(|sn| u64::from(sn.0)));
    push_bool(&mut buf, state.root_partial);
    push_bool(&mut buf, state.word_partial);
    push_bool(&mut buf, state.root_is_bound);
    push_opt_bool(&mut buf, state.is_last_applied_rule_final);

    match &state.active_template {
        None => push_u8(&mut buf, 0),
        Some(at) => {
            push_u8(&mut buf, 1);
            push_u64(&mut buf, at.template_idx as u64);
            push_u64(&mut buf, at.next_slot as u64);
        }
    }

    let mut obl: Vec<u16> = state.obligatory_features.iter().map(|f| f.0).collect();
    obl.sort_unstable();
    obl.dedup();
    push_u64(&mut buf, obl.len() as u64);
    for f in obl {
        push_u16(&mut buf, f);
    }

    let mut req_fs: Vec<u32> = state.required_allomorph_fs.iter().map(|f| f.0).collect();
    req_fs.sort_unstable();
    req_fs.dedup();
    push_u64(&mut buf, req_fs.len() as u64);
    for f in req_fs {
        push_u32(&mut buf, f);
    }

    push_u64(&mut buf, state.applied_morphemes.len() as u64);
    for &(m, is_prefix) in &state.applied_morphemes {
        push_u32(&mut buf, m.0);
        push_bool(&mut buf, is_prefix);
    }

    let mut counts = state.rule_counts.clone();
    counts.sort_unstable_by_key(|&(id, _)| id);
    push_u64(&mut buf, counts.len() as u64);
    for (id, c) in counts {
        push_u32(&mut buf, id);
        push_u16(&mut buf, c);
    }

    push_opt_u64(&mut buf, state.stratum_linear_cursor.map(|c| c as u64));
    push_bool(&mut buf, state.has_compounded);
    push_bool(&mut buf, state.has_root);
    buf
}

fn hash_sorted_encoded(domain_tag: u8, mut encoded: Vec<Vec<u8>>) -> String {
    encoded.sort_unstable();
    encoded.dedup();
    let mut hasher = Fnv64::new();
    hasher.write_bytes(&[domain_tag]);
    hasher.write_bytes(&(encoded.len() as u64).to_le_bytes());
    for item in encoded {
        hasher.write_bytes(&(item.len() as u64).to_le_bytes());
        hasher.write_bytes(&item);
    }
    hasher.finish_hex()
}

/// Deterministic 16-char lowercase hex FNV-1a 64-bit hash over canonicalized deduplicated walk states.
pub(super) fn hash_walk_states(states: &[WalkState]) -> String {
    let encoded = states.iter().map(encode_walk_state).collect();
    hash_sorted_encoded(b'W', encoded)
}

/// Deterministic 16-char lowercase hex FNV-1a 64-bit hash over walk states plus pending outer prefixes awaiting suffix derivation.
pub(super) fn hash_walk_states_with_pending(
    states: &[WalkState],
    pending_prefixes_rev: &[MRuleId],
    has_direct_acceptance: bool,
) -> String {
    let mut encoded: Vec<Vec<u8>> = states.iter().map(encode_walk_state).collect();
    encoded.sort_unstable();
    encoded.dedup();
    let mut hasher = Fnv64::new();
    let tag = if has_direct_acceptance { b"H" } else { b"D" };
    hasher.write_bytes(tag);
    hasher.write_bytes(&(encoded.len() as u64).to_le_bytes());
    for item in encoded {
        hasher.write_bytes(&(item.len() as u64).to_le_bytes());
        hasher.write_bytes(&item);
    }
    hasher.write_bytes(&(pending_prefixes_rev.len() as u64).to_le_bytes());
    for mrid in pending_prefixes_rev {
        hasher.write_bytes(&mrid.0.to_le_bytes());
    }
    hasher.finish_hex()
}

fn encode_prefix_state(state: &PrefixState) -> Vec<u8> {
    let mut buf = Vec::with_capacity(64);
    match state.active_template {
        None => push_u8(&mut buf, 0),
        Some((t_idx, pos)) => {
            push_u8(&mut buf, 1);
            push_u64(&mut buf, t_idx as u64);
            push_u64(&mut buf, pos as u64);
        }
    }
    let mut counts = state.used_counts.clone();
    counts.sort_unstable_by_key(|&(id, _)| id);
    push_u64(&mut buf, counts.len() as u64);
    for (id, c) in counts {
        push_u32(&mut buf, id);
        push_u16(&mut buf, c);
    }
    push_u64(&mut buf, state.applied_morphemes.len() as u64);
    for m in &state.applied_morphemes {
        push_u32(&mut buf, m.0);
    }
    buf
}

/// Deterministic 16-char lowercase hex FNV-1a 64-bit hash over canonicalized deduplicated prefix states.
pub(super) fn hash_prefix_states(states: &[PrefixState]) -> String {
    let encoded = states.iter().map(encode_prefix_state).collect();
    hash_sorted_encoded(b'P', encoded)
}
