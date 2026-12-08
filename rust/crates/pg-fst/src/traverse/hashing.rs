//! Result hashing and de-duplication.

use super::*;

/// Hash a `FstResult` consistently with `FstResult::result_eq`: the `id`, the register count, and each register in **canonicalized** form, excluding `priority`/`is_lazy`/`next_ann`/`order` exactly as `result_eq` does.
/// See `docs/research/pg-fst-traverse-design-notes.md` for why canonicalizing removes a reliance on `Register::unset()` being the only `has == false` constructor.
pub(super) fn result_hash<H: std::hash::Hasher>(r: &FstResult, hasher: &mut H) {
    use std::hash::Hash;
    r.id.hash(hasher);
    r.registers.len().hash(hasher);
    for reg in &r.registers {
        reg.has.hash(hasher);
        if reg.has {
            reg.offset.hash(hasher);
            reg.start.hash(hasher);
        }
    }
}

/// C# `Enumerable.Distinct` over `FstResult.Equals`, order-preserving (first occurrence wins), hash-backed rather than the original's linear pairwise scan (`O(n × kept)`, which reached 59-81% of wall-clock on pathological Amharic words).
/// See `docs/research/pg-fst-traverse-design-notes.md` for why which duplicate survives matters and how equality semantics stay bit-for-bit identical.
pub(super) fn distinct(results: Vec<FstResult>) -> Vec<FstResult> {
    use std::collections::HashMap;
    use std::hash::{BuildHasher, BuildHasherDefault};

    // Keyed by the already-computed `result_hash`, so the map's own hasher is the identity.
    let mut buckets: HashMap<u64, Vec<usize>, BuildHasherDefault<PassThroughHasher>> =
        HashMap::with_capacity_and_hasher(results.len(), BuildHasherDefault::default());
    let mut out: Vec<FstResult> = Vec::new();
    for r in results {
        if !crate::work::consume() {
            return Vec::new();
        }
        let mut hasher = FxBuildHasher.build_hasher();
        result_hash(&r, &mut hasher);
        let bucket = buckets
            .entry(std::hash::Hasher::finish(&hasher))
            .or_default();
        if bucket.iter().all(|&i| !out[i].result_eq(&r)) {
            bucket.push(out.len());
            out.push(r);
        }
    }
    out
}

/// A `Hasher` for keys that are already well-mixed `u64` hashes: `finish` returns the last `u64` written.
#[derive(Default)]
pub(super) struct PassThroughHasher(u64);

impl std::hash::Hasher for PassThroughHasher {
    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 = self.0.rotate_left(8) ^ u64::from(b);
        }
    }

    #[inline]
    fn write_u64(&mut self, n: u64) {
        self.0 = n;
    }

    #[inline]
    fn finish(&self) -> u64 {
        self.0
    }
}
